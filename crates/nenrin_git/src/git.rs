//! Runs the Git executable.

use std::{
    env,
    ffi::{OsStr, OsString},
    fmt,
    fs::{self, File},
    io::{self, Write as _},
    ops::ControlFlow,
    os::{
        fd::OwnedFd,
        unix::{ffi::OsStrExt as _, process::CommandExt as _},
    },
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    io::retry_on_intr,
};

use crate::Error;

/// The first version of Git that works. An older `git merge-tree` cannot compare
/// complete branches.
const MIN_VERSION: (u32, u32) = (2, 38);
/// The program that macOS contains in place of Git. Without the developer tools, it
/// opens a dialog that asks for their installation.
const SYSTEM_GIT: &str = "/usr/bin/git";
/// The search path if the login shell reports none.
const DEFAULT_SEARCH_PATH: &str = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";
const DEFAULT_SHELL: &str = "/bin/zsh";
/// Encloses the search path in the output of the login shell. The configuration
/// files of the shell can print other texts.
const MARKER: &str = "__NENRIN_PATH__";
/// The time that the configuration files of the login shell can take.
const SHELL_TIMEOUT: Duration = Duration::from_secs(5);
/// The time that the helpers of Git have to end after a cancellation.
const HELPER_TIMEOUT: Duration = Duration::from_secs(2);
/// The time that the reading waits for more output after the end of Git. A hook can
/// start a process in the background, and this process keeps the output open.
const OUTPUT_TIMEOUT: Duration = Duration::from_secs(1);
/// The time between two checks of a running command.
const POLL_INTERVAL: Duration = Duration::from_millis(15);
/// The first pause of a command that closed its output. Most commands end now.
const FIRST_PAUSE: Duration = Duration::from_micros(100);
/// The message of the shell if the settings name Git LFS, but the Mac does not have it.
const MISSING_LFS: &str = "git-lfs: command not found";
const LFS_SOLUTION: &str = "The repository needs Git LFS. Run `brew install git-lfs` in a \
                            terminal to install it.";
/// The number of bytes that one reading accepts. A pipe of macOS contains no more.
const PART_LENGTH: usize = 64 * 1024;
/// The exit code of Git for "not found" or "different".
const NEGATIVE_ANSWER: i32 = 1;
/// Settings that make the output of Git independent of the configuration of the
/// user.
const FIXED_SETTINGS: [&str; 7] = [
    "color.ui=false",
    "core.quotePath=false",
    "diff.mnemonicPrefix=false",
    "diff.noprefix=false",
    "log.showSignature=false",
    "core.pager=cat",
    "advice.detachedHead=false",
];

/// The Git executable and the environment that it needs.
///
/// Two values are equal if they have the same executable and the same environment.
#[derive(Clone, Debug)]
pub struct Git {
    program: PathBuf,
    /// The folders with hooks, credential helpers, and extensions such as Git LFS.
    search_path: OsString,
    /// More environment variables for Git.
    environment: Vec<(OsString, OsString)>,
    /// Whether a reading ignores the setting `core.fsmonitor`.
    disables_monitor: bool,
}

impl PartialEq for Git {
    fn eq(&self, other: &Self) -> bool {
        // The other field depends on a setting that the user can change.
        (&self.program, &self.search_path, &self.environment)
            == (&other.program, &other.search_path, &other.environment)
    }
}

impl Eq for Git {}

impl Git {
    /// Finds Git in the search path of the login shell. macOS starts an app with
    /// a shorter search path.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::with_search_path`].
    pub fn find() -> Result<Self, Error> {
        let shell = env::var_os("SHELL").unwrap_or_else(|| DEFAULT_SHELL.into());
        let search_path =
            login_search_path(&shell, SHELL_TIMEOUT).unwrap_or_else(|| DEFAULT_SEARCH_PATH.into());
        Self::with_search_path(search_path)
    }

    /// Finds Git in the given search path.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NoGit`] if no folder contains Git, [`Error::OldGit`] if its
    /// version is too old, and [`Error::BrokenGit`] if it does not start.
    pub fn with_search_path(search_path: impl Into<OsString>) -> Result<Self, Error> {
        let search_path = search_path.into();
        let git = Self {
            program: find_program(&search_path, has_developer_tools).ok_or(Error::NoGit)?,
            search_path,
            environment: Vec::new(),
            disables_monitor: false,
        };
        git.check_version()?;
        Ok(git)
    }

    fn check_version(&self) -> Result<(), Error> {
        let broken = |message: &str| Error::BrokenGit {
            program: self.program.clone(),
            message: message.trim_end_matches('.').to_owned(),
        };
        let output = self
            .call(Path::new("/"), ["--version"])
            .text()
            .map_err(|error| broken(&error.to_string()))?;
        let version = output.lines().next().unwrap_or_default();
        let (version, numbers) = version
            .strip_prefix("git version ")
            .and_then(|version| Some((version, parse_version(version)?)))
            .ok_or_else(|| broken("`git --version` prints an unknown text"))?;
        if numbers < MIN_VERSION {
            return Err(Error::OldGit {
                program: self.program.clone(),
                version: version.to_owned(),
                needed: format!("{}.{}", MIN_VERSION.0, MIN_VERSION.1),
            });
        }
        Ok(())
    }

    /// Sets an environment variable for every run of Git.
    #[must_use]
    pub fn with_env(mut self, name: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.environment.push((name.into(), value.into()));
        self
    }

    /// Sets the program that asks the user for a password. Git and SSH start it
    /// with the question as the only argument.
    #[must_use]
    pub fn with_askpass(self, program: &Path) -> Self {
        self.with_env("GIT_ASKPASS", program)
            .with_env("SSH_ASKPASS", program)
            .with_env("SSH_ASKPASS_REQUIRE", "force")
    }

    /// Selects whether a reading ignores the setting `core.fsmonitor`. The setting can
    /// name a program that Git starts to find the changed files.
    #[must_use]
    pub(crate) fn without_monitor(mut self, disables_monitor: bool) -> Self {
        self.disables_monitor = disables_monitor;
        self
    }

    /// Returns the path of the executable.
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// Returns the search path of the login shell.
    pub fn search_path(&self) -> &OsStr {
        &self.search_path
    }

    /// Starts to describe a run of Git in `directory`.
    pub(crate) fn call<'a, I>(&'a self, directory: &'a Path, arguments: I) -> Call<'a>
    where
        I: IntoIterator,
        I::Item: Into<OsString>,
    {
        Call {
            git: self,
            directory,
            arguments: arguments.into_iter().map(Into::into).collect(),
            input: Vec::new(),
            environment: Vec::new(),
            settings: Vec::new(),
            process_file: None,
            output_timeout: OUTPUT_TIMEOUT,
        }
    }
}

/// Reports the progress of an operation, and cancels it.
#[derive(Clone, Default)]
pub struct Control {
    is_canceled: Arc<AtomicBool>,
    on_progress: Option<Arc<dyn Fn(Progress) + Send + Sync>>,
}

/// The progress of a part of an operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    /// The part, such as "Receiving objects".
    pub phase: String,
    /// The finished share of the part.
    pub percent: Option<u8>,
}

impl Control {
    /// Creates a control that calls `on_progress` from the thread of the operation.
    pub fn new(on_progress: impl Fn(Progress) + Send + Sync + 'static) -> Self {
        Self {
            is_canceled: Arc::default(),
            on_progress: Some(Arc::new(on_progress)),
        }
    }

    /// Ends the operation as soon as possible.
    pub fn cancel(&self) {
        self.is_canceled.store(true, Ordering::Relaxed);
    }

    /// Returns whether [`Self::cancel`] was called.
    pub fn is_canceled(&self) -> bool {
        self.is_canceled.load(Ordering::Relaxed)
    }

    fn report(&self, line: &str) {
        if let (Some(on_progress), Some(progress)) = (&self.on_progress, parse_progress(line)) {
            on_progress(progress);
        }
    }
}

impl fmt::Debug for Control {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Control")
            .field("is_canceled", &self.is_canceled())
            .finish_non_exhaustive()
    }
}

/// One run of Git.
#[derive(Debug)]
pub(crate) struct Call<'a> {
    git: &'a Git,
    directory: &'a Path,
    arguments: Vec<OsString>,
    input: Vec<u8>,
    environment: Vec<(&'static str, OsString)>,
    /// More settings in addition to [`FIXED_SETTINGS`].
    settings: Vec<&'static str>,
    /// The file that receives the number of the process.
    process_file: Option<PathBuf>,
    /// See [`OUTPUT_TIMEOUT`].
    output_timeout: Duration,
}

impl Call<'_> {
    pub fn args<I>(mut self, arguments: I) -> Self
    where
        I: IntoIterator,
        I::Item: Into<OsString>,
    {
        self.arguments.extend(arguments.into_iter().map(Into::into));
        self
    }

    /// Sets the text that Git reads from its standard input.
    pub fn input(mut self, input: impl Into<Vec<u8>>) -> Self {
        self.input = input.into();
        self
    }

    pub fn env(mut self, name: &'static str, value: impl Into<OsString>) -> Self {
        self.environment.push((name, value.into()));
        self
    }

    /// Writes the number of the process to a file. The process can run longer than the
    /// app.
    pub fn process_file(mut self, file: PathBuf) -> Self {
        self.process_file = Some(file);
        self
    }

    /// Prepares a run that only reads. The run does not write the index, so it cannot
    /// disturb another Git command.
    fn reading(mut self) -> Self {
        if self.git.disables_monitor {
            self.settings.push("core.fsmonitor=false");
        }
        self.env("GIT_OPTIONAL_LOCKS", "0")
    }

    /// Reads information.
    pub fn output(self) -> Result<Vec<u8>, Error> {
        self.reading().finish(&Control::default())?.success()
    }

    /// Reads information, and ends the run if the output is longer than `limit` bytes.
    /// The result then contains a few more bytes than `limit`.
    ///
    /// The limit protects the memory, because a file can have any length.
    pub fn output_up_to(self, limit: usize) -> Result<Vec<u8>, Error> {
        let mut output = Vec::new();
        let finished = self.reading().read(&Control::default(), |part| {
            output.extend_from_slice(part);
            if output.len() > limit {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })?;
        if output.len() > limit {
            return Ok(output);
        }
        Finished { output, ..finished }.success()
    }

    /// Reads information as text without the line break at the end.
    pub fn text(self) -> Result<String, Error> {
        let output = self.output()?;
        Ok(String::from_utf8_lossy(&output).trim_end().to_owned())
    }

    /// Reads information that can be missing. Git reports this case with the
    /// exit code 1.
    pub fn text_if_found(self) -> Result<Option<String>, Error> {
        let finished = self.reading().finish(&Control::default())?;
        if finished.status.code() == Some(NEGATIVE_ANSWER) {
            return Ok(None);
        }
        let output = finished.success()?;
        Ok(Some(String::from_utf8_lossy(&output).trim_end().to_owned()))
    }

    /// Reads information in parts that end with `separator`. The run ends early if
    /// `on_record` breaks. A cancellation also ends a run that prints nothing.
    pub fn for_each_record(
        self,
        separator: u8,
        control: &Control,
        mut on_record: impl FnMut(&[u8]) -> ControlFlow<()>,
    ) -> Result<(), Error> {
        let mut record = Vec::new();
        let mut flow = ControlFlow::Continue(());
        let finished = self.reading().read(control, |part| {
            for piece in part.split_inclusive(|byte| *byte == separator) {
                record.extend_from_slice(piece);
                if record.last() == Some(&separator) {
                    record.pop();
                    flow = on_record(&record);
                    if flow.is_break() {
                        break;
                    }
                    record.clear();
                }
            }
            flow
        })?;
        if flow.is_break() {
            return Ok(());
        }
        if control.is_canceled() {
            return Err(Error::Canceled);
        }
        // The last part can end without a separator.
        if !record.is_empty() && on_record(&record).is_break() {
            return Ok(());
        }
        finished.success().map(drop)
    }

    /// Changes the repository. Returns everything that Git printed.
    pub fn run(self, control: &Control) -> Result<String, Error> {
        if control.is_canceled() {
            return Err(Error::Canceled);
        }
        log::info!("{}", self.display());
        let finished = self.finish(control)?;
        let mut text = String::from_utf8_lossy(&finished.output).into_owned();
        text.push_str(&String::from_utf8_lossy(&finished.errors));
        finished.success()?;
        Ok(text.trim_end().to_owned())
    }

    /// Returns the command as the user would write it in a terminal.
    pub fn display(&self) -> String {
        display_command(&self.arguments)
    }

    /// Runs Git, and collects its output.
    fn finish(self, control: &Control) -> Result<Finished, Error> {
        let mut output = Vec::new();
        let finished = self.read(control, |part| {
            output.extend_from_slice(part);
            ControlFlow::Continue(())
        })?;
        Ok(Finished { output, ..finished })
    }

    /// Runs Git, and passes its output to `on_part`. The run and its helpers end early if
    /// `on_part` breaks. The result does not contain the output.
    ///
    /// A cancellation ends Git. After the end of Git, it only ends the reading.
    fn read(
        self,
        control: &Control,
        mut on_part: impl FnMut(&[u8]) -> ControlFlow<()>,
    ) -> Result<Finished, Error> {
        if control.is_canceled() {
            return Err(Error::Canceled);
        }
        let command = self.display();
        let mut patience = self.output_timeout;
        let mut child = self.spawn()?;
        let mut outputs = Outputs::new([
            Source::new(child.stdout.take().expect("piped"), Part::Output),
            Source::new(child.stderr.take().expect("piped"), Part::Errors),
        ]);
        let mut messages = Messages::new(control);
        'reading: while outputs.are_open() {
            // The check comes before the reading. After the end of Git, one reading
            // therefore returns the complete rest, even if the time is over.
            let has_ended = child.try_wait()?.is_some();
            if control.is_canceled() {
                if !has_ended {
                    drop(outputs);
                    end_group(&mut child)?;
                    return Err(Error::Canceled);
                }
                patience = Duration::ZERO;
            }
            let start = Instant::now();
            let parts = outputs.read(if has_ended {
                POLL_INTERVAL.min(patience)
            } else {
                POLL_INTERVAL
            })?;
            if has_ended {
                // The time of a slow receiver does not count.
                patience = patience.saturating_sub(start.elapsed());
            }
            for part in parts {
                match part {
                    Part::Output(part) => {
                        if on_part(&part).is_break() {
                            if !has_ended {
                                // The helpers of Git can have an output without an end.
                                drop(outputs);
                                end_group(&mut child)?;
                            }
                            break 'reading;
                        }
                    }
                    Part::Errors(part) => messages.add(&part),
                }
            }
            if has_ended && patience.is_zero() && outputs.are_open() {
                log::info!("A process in the background keeps the output of Git open");
                break;
            }
        }
        Ok(Finished {
            command,
            status: wait(&mut child, control)?,
            output: Vec::new(),
            errors: messages.finish(),
        })
    }

    fn spawn(self) -> Result<Child, Error> {
        let mut command = Command::new(&self.git.program);
        command
            .current_dir(self.directory)
            .args(
                FIXED_SETTINGS
                    .iter()
                    .chain(&self.settings)
                    .flat_map(|setting| ["-c", setting]),
            )
            .args(&self.arguments)
            .env("PATH", &self.git.search_path)
            // Git translates its messages. This crate reads some of them.
            .env("LANG", "en_US.UTF-8")
            .env("LC_ALL", "en_US.UTF-8")
            .env("GIT_TERMINAL_PROMPT", "0")
            // Every message comes from the app, so no editor must appear.
            .env("GIT_EDITOR", "true")
            // The app selects the repository, not the environment of a terminal.
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .stdin(if self.input.is_empty() {
                Stdio::null()
            } else {
                Stdio::piped()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // A canceled command must end together with its helpers.
            .process_group(0)
            .envs(
                self.git
                    .environment
                    .iter()
                    .map(|(name, value)| (name, value)),
            )
            .envs(self.environment);
        let mut child = command.spawn()?;
        if let Some(file) = &self.process_file
            && let Err(error) = fs::write(file, child.id().to_string())
        {
            log::warn!("Cannot write {}: {error}", file.display());
        }
        if let Some(mut input) = child.stdin.take() {
            // Git can print its output before it has read all of its input.
            thread::spawn(move || {
                // Git reports the reason if it stops to read.
                let _ = input.write_all(&self.input);
            });
        }
        Ok(child)
    }
}

/// A part of the output of Git.
enum Part {
    Output(Vec<u8>),
    Errors(Vec<u8>),
}

/// An output of a process.
struct Source<T> {
    pipe: OwnedFd,
    /// Distinguishes the parts of the output from the parts of another output.
    label: fn(Vec<u8>) -> T,
}

impl<T> Source<T> {
    fn new(pipe: impl Into<OwnedFd>, label: fn(Vec<u8>) -> T) -> Self {
        Self {
            pipe: pipe.into(),
            label,
        }
    }
}

/// The outputs of a process that have no end yet. A process in the background can keep
/// them open for any time.
struct Outputs<T> {
    sources: Vec<Source<T>>,
    buffer: Vec<u8>,
}

impl<T> Outputs<T> {
    fn new(sources: impl Into<Vec<Source<T>>>) -> Self {
        Self {
            sources: sources.into(),
            buffer: vec![0; PART_LENGTH],
        }
    }

    fn are_open(&self) -> bool {
        !self.sources.is_empty()
    }

    /// Waits for a part or for the end of an output, and returns everything that the
    /// outputs contain. Returns nothing if the outputs stay empty for the whole time.
    fn read(&mut self, timeout: Duration) -> io::Result<Vec<T>> {
        let timeout = Timespec::try_from(timeout).map_err(io::Error::other)?;
        let sources = self.sources.iter();
        let mut states: Vec<_> = sources
            .map(|source| PollFd::new(&source.pipe, PollFlags::IN))
            .collect();
        retry_on_intr(|| poll(&mut states, Some(&timeout)))?;
        let states: Vec<_> = states.iter().map(PollFd::revents).collect();
        let mut parts = Vec::new();
        // The loop goes backward, because a removal moves the outputs behind it.
        for index in (0..states.len()).rev() {
            if states[index].is_empty() {
                continue;
            }
            let Source { pipe, label } = &self.sources[index];
            match retry_on_intr(|| rustix::io::read(pipe, &mut self.buffer[..]))? {
                0 => drop(self.sources.remove(index)),
                length => parts.push(label(self.buffer[..length].to_vec())),
            }
        }
        Ok(parts)
    }
}

impl<T> Drop for Outputs<T> {
    /// Reads the rest in the background, although nobody needs it. A process would end with
    /// an error if it writes to a closed pipe, and it would wait if the pipe is full.
    fn drop(&mut self) {
        for source in self.sources.drain(..) {
            thread::spawn(move || io::copy(&mut File::from(source.pipe), &mut io::sink()));
        }
    }
}

/// The messages of a run. The lines with a progress go to the control.
struct Messages<'a> {
    control: &'a Control,
    text: Vec<u8>,
    /// The start of a line whose end did not arrive yet.
    line: Vec<u8>,
}

impl<'a> Messages<'a> {
    fn new(control: &'a Control) -> Self {
        Self {
            control,
            text: Vec::new(),
            line: Vec::new(),
        }
    }

    fn add(&mut self, part: &[u8]) {
        // Git replaces a line on the terminal with a carriage return.
        let is_end = |byte: &u8| matches!(byte, b'\n' | b'\r');
        for piece in part.split_inclusive(is_end) {
            self.line.extend_from_slice(piece);
            if piece.last().is_some_and(is_end) {
                self.end_line();
            }
        }
    }

    fn end_line(&mut self) {
        let line = String::from_utf8_lossy(&self.line);
        if parse_progress(&line).is_some() {
            self.control.report(&line);
        } else {
            self.text.extend_from_slice(&self.line);
        }
        self.line.clear();
    }

    fn finish(mut self) -> Vec<u8> {
        self.end_line();
        self.text
    }
}

/// A run of Git that ended.
struct Finished {
    command: String,
    status: ExitStatus,
    output: Vec<u8>,
    errors: Vec<u8>,
}

impl Finished {
    fn success(self) -> Result<Vec<u8>, Error> {
        if self.status.success() {
            return Ok(self.output);
        }
        let errors = String::from_utf8_lossy(&self.errors);
        let output = String::from_utf8_lossy(&self.output);
        let mut message = explain(&errors)
            .or_else(|| explain(&output))
            .unwrap_or_else(|| format!("`{}` ended with {}", self.command, self.status));
        if errors.contains(MISSING_LFS) {
            message = format!("{LFS_SOLUTION}\n{message}");
        }
        Err(Error::Command {
            command: self.command,
            message,
            remains: None,
        })
    }
}

/// Returns a command with quotes around the arguments that need them.
pub(crate) fn display_command(arguments: &[OsString]) -> String {
    let quoted = arguments.iter().map(|argument| {
        let text = argument.to_string_lossy();
        // An option is easier to read with quotes only around its value.
        match text.split_once('=') {
            Some((name, value)) if name.starts_with("--") && is_plain(name) => {
                format!("{name}={}", quote(value))
            }
            _ => quote(&text),
        }
    });
    std::iter::once("git".to_owned())
        .chain(quoted)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Returns a text with quotes if a shell needs them.
fn quote(text: &str) -> String {
    if is_plain(text) {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

/// Returns whether a shell reads a text as one word without quotes.
fn is_plain(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|character| character.is_alphanumeric() || "-_=./:@{}^~+,%".contains(character))
}

/// Finds the first Git executable that a terminal would start.
fn find_program(search_path: &OsStr, has_developer_tools: impl Fn() -> bool) -> Option<PathBuf> {
    env::split_paths(search_path)
        .map(|folder| folder.join("git"))
        .filter(|program| program.is_file())
        .find(|program| program != Path::new(SYSTEM_GIT) || has_developer_tools())
}

/// Returns whether macOS knows the folder of the developer tools. In contrast to
/// [`SYSTEM_GIT`], this program opens no dialog.
fn has_developer_tools() -> bool {
    let output = Command::new("/usr/bin/xcode-select").arg("-p").output();
    output.is_ok_and(|output| output.status.success())
}

/// Reads the first two numbers of a version such as `2.54.0 (Apple Git-156)`.
fn parse_version(version: &str) -> Option<(u32, u32)> {
    let mut numbers = version.split('.').map(|number| number.parse().ok());
    Some((numbers.next()??, numbers.next()??))
}

/// Returns the search path that the login shell sets for a terminal.
///
/// The configuration files can start processes in the background, and the shell can
/// have more work after the answer. The function waits for neither of them.
fn login_search_path(shell: &OsStr, timeout: Duration) -> Option<OsString> {
    let mut child = Command::new(shell)
        .args(["-l", "-i", "-c"])
        // The syntax also works in fish.
        .arg(format!("printf '%s%s%s' {MARKER} \"$PATH\" {MARKER}"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()?;
    let mut outputs = Outputs::new([Source::new(child.stdout.take()?, |part| part)]);
    let deadline = Instant::now() + timeout;
    let mut output = Vec::new();
    let search_path = loop {
        let text = String::from_utf8_lossy(&output);
        if let [_, search_path, _, ..] = text.split(MARKER).collect::<Vec<_>>()[..] {
            break Some(OsString::from(search_path));
        }
        if !outputs.are_open() {
            break None;
        }
        let rest = deadline.saturating_duration_since(Instant::now());
        match outputs.read(rest) {
            Ok(parts) if !rest.is_zero() => output.extend(parts.concat()),
            _ => {
                log::warn!("The login shell does not report its search path");
                // An interactive shell ignores the signal that asks for the end.
                if let Err(error) = signal_group(&child, "-KILL") {
                    log::warn!("Nenrin cannot end the login shell: {error}");
                }
                break None;
            }
        }
    };
    // The system keeps the entry of a process until another one waits for it.
    thread::spawn(move || child.wait());
    search_path.filter(|search_path| !search_path.is_empty())
}

/// Waits for the end of a process. A cancellation ends the process.
fn wait(child: &mut Child, control: &Control) -> Result<ExitStatus, Error> {
    let mut pause = FIRST_PAUSE;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if control.is_canceled() {
            end_group(child)?;
            return Err(Error::Canceled);
        }
        thread::sleep(pause);
        pause = POLL_INTERVAL.min(pause * 2);
    }
}

/// Ends a process and the helpers that it started.
///
/// The function waits for the helpers, because they could still change files. It
/// does not wait for a helper that ignores the signal.
///
/// The processes can print until their end, and a full pipe would stop them. The caller
/// therefore drops the [`Outputs`] first.
fn end_group(child: &mut Child) -> io::Result<()> {
    signal_group(child, "-TERM")?;
    child.wait()?;
    let deadline = Instant::now() + HELPER_TIMEOUT;
    // The signal 0 only checks whether the group has a process.
    while signal_group(child, "-0")?.success() && Instant::now() < deadline {
        thread::sleep(POLL_INTERVAL);
    }
    Ok(())
}

/// Sends a signal to a process and to the helpers that it started.
fn signal_group(child: &Child, name: &str) -> io::Result<ExitStatus> {
    // The standard library reaches only the process itself.
    Command::new("/bin/kill")
        .args([name, "--", &format!("-{}", child.id())])
        .stderr(Stdio::null())
        .status()
}

/// Reads a line such as `Receiving objects:  45% (9/20), 1.20 MiB`.
fn parse_progress(line: &str) -> Option<Progress> {
    let line = line.trim();
    let line = line.strip_prefix("remote: ").unwrap_or(line);
    let (phase, rest) = line.split_once(':')?;
    let percent = rest.trim_start().split_once('%')?.0.parse().ok()?;
    Some(Progress {
        phase: phase.to_owned(),
        percent: Some(percent),
    })
}

/// Returns the messages of Git without the prefixes and the hints for users of a
/// terminal.
fn explain(messages: &str) -> Option<String> {
    let lines: Vec<&str> = messages
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty() && !line.starts_with("hint:"))
        .map(|line| {
            ["fatal: ", "error: ", "remote: "]
                .iter()
                .fold(line, |line, prefix| {
                    line.strip_prefix(prefix).unwrap_or(line)
                })
        })
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// Returns the path that Git printed. A path can contain any byte except NUL.
pub(crate) fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    PathBuf::from(OsStr::from_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use std::{
        net::Shutdown,
        os::unix::{fs::PermissionsExt as _, net::UnixStream},
        sync::{Mutex, mpsc},
    };

    use super::*;

    /// The time that the helpers of these tests run.
    const HELPER_TIME: Duration = Duration::from_secs(20);

    #[test]
    fn the_command_has_quotes_only_where_necessary() {
        let command = |arguments: &[&str]| {
            display_command(&arguments.iter().map(OsString::from).collect::<Vec<_>>())
        };
        assert_eq!(command(&["push", "origin"]), "git push origin");
        assert_eq!(
            command(&["commit", "-m", "It's done", ""]),
            r"git commit -m 'It'\''s done' ''"
        );
        assert_eq!(
            command(&["commit", "--message=feat: add a test", "--cleanup=strip"]),
            "git commit --message='feat: add a test' --cleanup=strip"
        );
        assert_eq!(command(&["log", "a b=c"]), "git log 'a b=c'");
    }

    #[test]
    fn reads_the_progress() {
        assert_eq!(
            parse_progress("Receiving objects:  45% (9/20), 1.20 MiB | 2 MiB/s\r"),
            Some(Progress {
                phase: "Receiving objects".to_owned(),
                percent: Some(45),
            })
        );
        assert_eq!(
            parse_progress("remote: Counting objects: 100% (5/5), done.\n")
                .unwrap()
                .phase,
            "Counting objects"
        );
        assert_eq!(parse_progress("fatal: not a repository"), None);
        assert_eq!(parse_progress("50% of nothing"), None);
    }

    #[test]
    fn an_explanation_has_no_prefixes_and_no_hints() {
        let messages = "error: failed to push some refs\nhint: Updates were rejected\n\n";
        assert_eq!(
            explain(messages).as_deref(),
            Some("failed to push some refs")
        );
        assert_eq!(explain("hint: only a hint\n"), None);
    }

    #[test]
    fn a_missing_executable_is_an_error() {
        let folder = tempfile::tempdir().unwrap();
        assert!(matches!(
            Git::with_search_path(folder.path()),
            Err(Error::NoGit)
        ));
    }

    /// Finds a Git executable that consists of these commands.
    fn find_script(folder: &Path, commands: &str) -> Result<Git, Error> {
        fs::rename(shell(folder, commands), folder.join("git")).unwrap();
        Git::with_search_path(folder)
    }

    #[test]
    fn the_git_of_macos_needs_the_developer_tools() {
        let folder = tempfile::tempdir().unwrap();
        let own = find_script(folder.path(), "echo 'git version 2.38.0'").unwrap();
        let system = env::join_paths(["/missing", "/usr/bin"]).unwrap();
        let both = env::join_paths([Path::new("/usr/bin"), folder.path()]).unwrap();
        assert_eq!(
            find_program(&system, || true).unwrap(),
            Path::new(SYSTEM_GIT)
        );
        assert_eq!(find_program(&system, || false), None);
        assert_eq!(find_program(&both, || true).unwrap(), Path::new(SYSTEM_GIT));
        assert_eq!(find_program(&both, || false).unwrap(), own.program());
        // Another Git needs no developer tools.
        let ask = || panic!("macOS does not have to answer");
        assert_eq!(
            find_program(folder.path().as_os_str(), ask).unwrap(),
            own.program()
        );
    }

    #[test]
    fn git_must_have_a_version_that_works() {
        let folder = tempfile::tempdir().unwrap();
        for version in ["2.38.0", "2.54.0 (Apple Git-156)", "3.0.GIT", "10.1"] {
            let git = find_script(folder.path(), &format!("echo 'git version {version}'"));
            assert_eq!(git.unwrap().program(), folder.path().join("git"));
        }
        for version in ["2.37.9", "1.99", "2.9.5"] {
            let git = find_script(folder.path(), &format!("echo 'git version {version}'"));
            let message = git.unwrap_err().to_string();
            assert!(
                message.starts_with("Nenrin needs Git 2.38 or later"),
                "{message}"
            );
            assert!(message.ends_with(version), "{message}");
        }
    }

    #[test]
    fn git_must_start() {
        let folder = tempfile::tempdir().unwrap();
        for (commands, reason) in [
            (
                "echo 'You have not agreed to the license.' >&2; exit 69",
                "You have not agreed to the license",
            ),
            ("echo help", "`git --version` prints an unknown text"),
        ] {
            let error = find_script(folder.path(), commands).unwrap_err();
            assert!(matches!(&error, Error::BrokenGit { .. }), "{error:?}");
            assert!(error.to_string().ends_with(reason), "{error}");
        }
        let program = folder.path().join("git");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o644)).unwrap();
        let error = Git::with_search_path(folder.path()).unwrap_err();
        assert!(matches!(&error, Error::BrokenGit { .. }), "{error:?}");
    }

    #[test]
    fn a_shell_reports_its_search_path() {
        let search_path = login_search_path(OsStr::new("/bin/sh"), SHELL_TIMEOUT).unwrap();
        assert!(env::split_paths(&search_path).any(|folder| folder == Path::new("/usr/bin")));
        assert_eq!(
            login_search_path(OsStr::new("/usr/bin/true"), SHELL_TIMEOUT),
            None
        );
    }

    /// Creates a program that starts like the login shell of a user.
    fn shell(folder: &Path, script: &str) -> OsString {
        let program = folder.join("shell");
        fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        program.into()
    }

    #[test]
    fn a_shell_can_start_a_process_in_the_background() {
        let folder = tempfile::tempdir().unwrap();
        let start = Instant::now();
        // The configuration files of the shell come before the command, and the files
        // for the end of the session come after it.
        for script in [
            "sleep 20 &\nexec /bin/sh \"$@\"",
            "/bin/sh \"$@\"\nsleep 20",
        ] {
            let shell = shell(folder.path(), script);
            assert!(
                login_search_path(&shell, SHELL_TIMEOUT).is_some(),
                "{script}"
            );
        }
        assert!(start.elapsed() < HELPER_TIME / 2);
    }

    #[test]
    fn a_shell_can_ignore_the_signal_to_end() {
        let folder = tempfile::tempdir().unwrap();
        let shell = shell(folder.path(), "trap '' TERM\nsleep 20\nsleep 20");
        let start = Instant::now();
        let timeout = Duration::from_millis(100);
        assert_eq!(login_search_path(&shell, timeout), None);
        assert!(start.elapsed() < HELPER_TIME);
    }

    #[test]
    fn a_helper_in_the_background_does_not_delay_a_command() {
        let git = Git::with_search_path(DEFAULT_SEARCH_PATH).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let start = Instant::now();
        let call = || {
            let alias = "alias.start=!sleep 20 & echo started";
            git.call(folder.path(), ["-c", alias, "start"])
        };
        // This helper prints without a pause.
        let alias =
            "alias.start=!(for i in $(seq 3000); do echo; sleep 0.002; done) & echo started";
        let text = git.call(folder.path(), ["-c", alias, "start"]).text();
        assert_eq!(text.unwrap(), "started");
        assert_eq!(call().run(&Control::default()).unwrap(), "started");
        assert_eq!(call().text().unwrap(), "started");
        let mut records = Vec::new();
        call()
            .for_each_record(b'\n', &Control::default(), |record| {
                records.push(record.to_owned());
                ControlFlow::Continue(())
            })
            .unwrap();
        assert_eq!(records, [b"started"]);
        assert!(start.elapsed() < HELPER_TIME / 2);
    }

    #[test]
    fn one_reading_returns_the_parts_of_all_outputs() {
        // A command of another test can inherit a writer and keep it open. The shutdown of a
        // socket ends the output for all processes, and the end of a pipe would arrive later.
        let (output, mut output_writer) = UnixStream::pair().unwrap();
        let (errors, mut errors_writer) = UnixStream::pair().unwrap();
        let mut outputs = Outputs::new([
            Source::new(output, |part| ("output", part)),
            Source::new(errors, |part| ("errors", part)),
        ]);
        assert!(outputs.read(Duration::ZERO).unwrap().is_empty());
        output_writer.write_all(b"text").unwrap();
        errors_writer.write_all(b"reason").unwrap();
        let mut parts = outputs.read(Duration::ZERO).unwrap();
        parts.sort();
        assert_eq!(
            parts,
            [("errors", b"reason".into()), ("output", b"text".into())]
        );
        // The end of an output is no part.
        output_writer.shutdown(Shutdown::Write).unwrap();
        assert!(outputs.read(Duration::ZERO).unwrap().is_empty());
        assert!(outputs.are_open());
        errors_writer.write_all(b"more").unwrap();
        errors_writer.shutdown(Shutdown::Write).unwrap();
        assert_eq!(
            outputs.read(Duration::ZERO).unwrap(),
            [("errors", b"more".into())]
        );
        assert!(outputs.read(Duration::ZERO).unwrap().is_empty());
        assert!(!outputs.are_open());
    }

    /// A busy Mac can have no time for the app until Git ends. Both pipes then contain as much
    /// as possible, and a helper hides the end of the outputs.
    #[test]
    fn the_output_is_complete_after_the_end_of_git() {
        let git = Git::with_search_path(DEFAULT_SEARCH_PATH).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let [received, ended] = ["received", "ended"].map(|name| folder.path().join(name));
        let alias = format!(
            "alias.print=!sleep 20 & printf a; \
             for i in $(seq 300); do test -e received && break; sleep 0.01; done; \
             head -c {PART_LENGTH} /dev/zero; head -c {PART_LENGTH} /dev/zero >&2; \
             touch ended; exit 3"
        );
        let mut call = git.call(folder.path(), ["-c", &alias, "print"]);
        call.output_timeout = Duration::ZERO;
        let mut length = 0;
        let finished = call.read(&Control::default(), |part| {
            if length == 0 {
                fs::write(&received, "").unwrap();
                let deadline = Instant::now() + HELPER_TIME / 4;
                while !ended.exists() && Instant::now() < deadline {
                    thread::sleep(POLL_INTERVAL);
                }
                // Git ends shortly after the file appears.
                thread::sleep(Duration::from_secs(1));
            }
            length += part.len();
            ControlFlow::Continue(())
        });
        let finished = finished.unwrap();
        assert_eq!(length, 1 + PART_LENGTH);
        assert_eq!(finished.errors.len(), PART_LENGTH);
        assert_eq!(finished.status.code(), Some(3));
    }

    /// Runs an action in another thread, and fails if the action does not end.
    fn in_time<T: Send + 'static>(action: impl FnOnce() -> T + Send + 'static) -> T {
        let (sender, result) = mpsc::channel();
        thread::spawn(move || sender.send(action()));
        result.recv_timeout(HELPER_TIME / 2).expect("a result")
    }

    #[test]
    fn a_command_can_print_until_its_end() {
        let git = Git::with_search_path(DEFAULT_SEARCH_PATH).unwrap();
        // The command prints more than a pipe contains after the signal to end.
        let length = 3 * PART_LENGTH;
        let trap = format!("trap 'head -c {length} /dev/zero; touch cleaned; exit' TERM");
        let alias = format!("alias.print=!{trap}; echo started; touch started; sleep 20 & wait");
        for is_canceled in [true, false] {
            let folder = tempfile::tempdir().unwrap();
            let [started, cleaned] = ["started", "cleaned"].map(|name| folder.path().join(name));
            let (git, alias, root) = (git.clone(), alias.clone(), folder.path().to_owned());
            let result = in_time(move || {
                let call = git.call(&root, ["-c", &alias, "print"]);
                if !is_canceled {
                    return call.output_up_to(1).map(drop);
                }
                let control = Control::default();
                thread::scope(|scope| {
                    scope.spawn(|| {
                        while !started.exists() {
                            thread::sleep(POLL_INTERVAL);
                        }
                        control.cancel();
                    });
                    call.run(&control).map(drop)
                })
            });
            assert_eq!(
                matches!(result, Err(Error::Canceled)),
                is_canceled,
                "{result:?}"
            );
            assert!(cleaned.exists(), "a full pipe stopped the command");
        }
    }

    #[test]
    fn a_cancellation_ends_the_waiting_for_a_helper() {
        let git = Git::with_search_path(DEFAULT_SEARCH_PATH).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let control = Control::default();
        let ended = folder.path().join("ended");
        let alias = "alias.start=!sleep 20 & echo failed >&2; touch ended; exit 3";
        let mut call = git.call(folder.path(), ["-c", alias, "start"]);
        call.output_timeout = HELPER_TIME;
        thread::scope(|scope| {
            let start = Instant::now();
            let run = scope.spawn(|| call.run(&control));
            while !ended.exists() {
                thread::sleep(POLL_INTERVAL);
            }
            // The processes of Git end shortly after the file appears.
            thread::sleep(Duration::from_secs(1));
            assert!(!run.is_finished());
            control.cancel();
            // The command ended before the cancellation, so its result counts.
            let result = run.join().unwrap();
            assert!(
                matches!(&result, Err(Error::Command { message, .. }) if message == "failed"),
                "{result:?}"
            );
            assert!(start.elapsed() < HELPER_TIME / 2);
        });
    }

    #[test]
    fn the_messages_have_no_progress() {
        let phases = Arc::new(Mutex::new(Vec::new()));
        let control = Control::new({
            let phases = phases.clone();
            move |progress| phases.lock().unwrap().push(progress.phase)
        });
        let mut messages = Messages::new(&control);
        for part in [
            "To origin\nCoun",
            "ting:  5% (1/20)\rCounting: 100%",
            "\nDone",
        ] {
            messages.add(part.as_bytes());
        }
        assert_eq!(messages.finish(), b"To origin\nDone");
        assert_eq!(*phases.lock().unwrap(), ["Counting", "Counting"]);
    }

    #[test]
    fn a_failed_command_explains_the_reason() {
        let git = Git::with_search_path(DEFAULT_SEARCH_PATH).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let error = git
            .call(folder.path(), ["rev-parse", "--verify", "missing"])
            .output()
            .unwrap_err();
        let Error::Command {
            command, message, ..
        } = error
        else {
            panic!("{error}");
        };
        assert_eq!(command, "git rev-parse --verify missing");
        assert!(!message.is_empty());
    }

    #[test]
    fn a_limit_ends_the_reading_in_the_middle_of_a_line() {
        let git = Git::with_search_path(DEFAULT_SEARCH_PATH).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let limit = 3 * PART_LENGTH;
        let read = |command: &str| {
            let alias = format!("alias.print=!{command}");
            git.call(folder.path(), ["-c", &alias, "print"])
                .output_up_to(limit)
        };
        // The output has no line break and no end.
        let length = read("tr '\\\\0' x < /dev/zero").unwrap().len();
        assert!(
            (limit + 1..=limit + PART_LENGTH).contains(&length),
            "{length}"
        );
        assert_eq!(read("printf abc").unwrap(), b"abc");
        assert!(read("printf abc; exit 3").is_err());
    }

    #[test]
    fn a_limit_ends_the_helpers_of_git() {
        let git = Git::with_search_path(DEFAULT_SEARCH_PATH).unwrap();
        let folder = tempfile::tempdir().unwrap();
        // Git starts a shell, and the shell starts a program without an end.
        let helper = "ps -o pgid= -p $$ > group; cat /dev/zero; true";
        let alias = format!("alias.print=!{helper}");
        let call = || git.call(folder.path(), ["-c", &alias, "print"]);
        let has_helper = || {
            let group = fs::read_to_string(folder.path().join("group")).unwrap();
            let signal = |name: &str| {
                let group = format!("-{}", group.trim());
                let mut command = Command::new("/bin/kill");
                command.args([name, "--", &group]).stderr(Stdio::null());
                command.status().unwrap().success()
            };
            let remains = signal("-0");
            if remains {
                // A failed test must not leave a program that uses the processor.
                signal("-KILL");
            }
            remains
        };
        call().output_up_to(PART_LENGTH).unwrap();
        assert!(!has_helper(), "the limit left a helper");
        let control = Control::default();
        call()
            .for_each_record(0, &control, |_| ControlFlow::Break(()))
            .unwrap();
        assert!(!has_helper(), "the last record left a helper");
    }

    #[test]
    fn a_canceled_reading_ends_without_a_record() {
        let git = Git::with_search_path(DEFAULT_SEARCH_PATH).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let control = Control::default();
        let read = |command: &str| {
            let mut records = 0;
            let alias = format!("alias.print=!{command}");
            let result = git
                .call(folder.path(), ["-c", &alias, "print"])
                .for_each_record(b'\n', &control, |_| {
                    records += 1;
                    ControlFlow::Continue(())
                });
            (result, records)
        };
        assert!(matches!(read("printf 'a\\nb\\n'"), (Ok(()), 2)));
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(100));
                control.cancel();
            });
            let start = Instant::now();
            assert!(matches!(read("exec sleep 20"), (Err(Error::Canceled), 0)));
            assert!(start.elapsed() < Duration::from_secs(10));
        });
        assert!(matches!(read("echo"), (Err(Error::Canceled), 0)));
    }

    #[test]
    fn a_canceled_command_ends() {
        let git = Git::with_search_path(DEFAULT_SEARCH_PATH).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let control = Control::default();
        let cancel = {
            let control = control.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(100));
                control.cancel();
            })
        };
        let start = Instant::now();
        let result = git
            .call(folder.path(), ["-c", "alias.wait=!sleep 20", "wait"])
            .run(&control);
        assert!(matches!(result, Err(Error::Canceled)), "{result:?}");
        assert!(start.elapsed() < Duration::from_secs(10));
        cancel.join().unwrap();
    }
}
