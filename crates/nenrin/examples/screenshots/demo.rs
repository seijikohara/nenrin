//! A repository with invented people and code for the images.

use std::{
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context as _, Result, ensure};
use nenrin_git::{Control, Git, Operation, Repository, testing};

/// Folders beside the repository, for the list of repositories.
pub const OTHER_REPOSITORIES: [&str; 2] = ["lighthouse-map", "field-notes"];

/// The parents of more copies of the repository in other states.
pub const REBASE_FOLDER: &str = "rebase";
pub const CLEAN_FOLDER: &str = "clean";

const MINA: &str = "Mina Sato <mina@example.com>";
const LEO: &str = "Leo Fischer <leo@example.com>";
const ANA: &str = "Ana Silva <ana@example.com>";

const TIDE_1: &str = "\
//! Predicts the height of the sea.

/// A part of the tide with its own period.
pub struct Constituent {
    /// The height in meters.
    pub amplitude: f64,
    /// The angle for each hour in degrees.
    pub speed: f64,
    /// The angle at the start in degrees.
    pub phase: f64,
}

/// Returns the height above the mean sea level.
pub fn height(parts: &[Constituent], hours: f64) -> f64 {
    let mut sum = 0.0;
    for part in parts {
        let angle = part.speed * hours - part.phase;
        sum += part.amplitude * angle.cos();
    }
    sum
}
";
const TIDE_2: &str = "\
//! Predicts the height of the sea.

/// A part of the tide with its own period.
#[derive(Clone, Copy, Debug)]
pub struct Constituent {
    /// The height in meters.
    pub amplitude: f64,
    /// The angle for each hour in degrees.
    pub speed: f64,
    /// The angle at the start in degrees.
    pub phase: f64,
}

impl Constituent {
    /// Returns the height of this part at a time.
    fn height(&self, hours: f64) -> f64 {
        let angle = self.speed * hours - self.phase;
        self.amplitude * angle.to_radians().cos()
    }
}

/// Returns the height above the mean sea level.
pub fn height(parts: &[Constituent], hours: f64) -> f64 {
    parts.iter().map(|part| part.height(hours)).sum()
}
";
const TIDE_3: &str = "\
//! Predicts the height of the sea.

/// The time between two samples in hours.
const STEP: f64 = 0.1;

/// A part of the tide with its own period.
#[derive(Clone, Copy, Debug)]
pub struct Constituent {
    /// The height in meters.
    pub amplitude: f64,
    /// The angle for each hour in degrees.
    pub speed: f64,
    /// The angle at the start in degrees.
    pub phase: f64,
}

impl Constituent {
    /// Returns the height of this part at a time.
    fn height(&self, hours: f64) -> f64 {
        let angle = self.speed * hours - self.phase;
        self.amplitude * angle.to_radians().cos()
    }
}

/// Returns the height above the mean sea level.
pub fn height(parts: &[Constituent], hours: f64) -> f64 {
    parts.iter().map(|part| part.height(hours)).sum()
}

/// Returns the times of high water on one day.
pub fn high_waters(parts: &[Constituent]) -> Vec<f64> {
    let samples = (0..240).map(|step| f64::from(step) * STEP);
    samples
        .filter(|&time| {
            let now = height(parts, time);
            now > height(parts, time - STEP) && now >= height(parts, time + STEP)
        })
        .collect()
}
";
const TABLE: &str = "\
//! Prints the times of one day as a table.

use crate::tide::{self, Constituent};

/// Prints one line for each high water.
pub fn print(name: &str, parts: &[Constituent]) {
    println!(\"{name}\");
    for time in tide::high_waters(parts) {
        let (hours, minutes) = (time.trunc(), time.fract() * 60.0);
        println!(\"{hours:02}:{minutes:02}\");
    }
}
";
const HARBORS: &str = "\
yokohama,35.45,139.65
hamburg,53.54,9.98
lisbon,38.70,-9.14
";
const README: &str = "\
# Harbor

Harbor prints the times of high water and low water for a harbor.

## Usage

```sh
harbor yokohama
```
";

/// The folders of the repository in the images.
pub struct Demo {
    pub repository: Repository,
    pub git: Git,
}

/// Writes commits in the format of `git fast-import`.
#[derive(Default)]
struct History {
    stream: String,
    commits: usize,
    now: u64,
}

/// A commit in a [`History`].
#[derive(Clone, Copy)]
struct Mark(usize);

impl History {
    /// Adds a commit with the files of its first parent and `files`. A merge
    /// must therefore contain the files of its second parent.
    fn commit<'a>(
        &mut self,
        branch: &str,
        parents: &[Mark],
        (author, hours_ago): (&str, u64),
        message: &str,
        files: impl IntoIterator<Item = (&'a str, String)>,
    ) -> Mark {
        self.commits += 1;
        let time = self.now - hours_ago * 3_600;
        let mut add = |text: String| self.stream.push_str(&text);
        add(format!(
            "commit refs/heads/{branch}\nmark :{}\n",
            self.commits
        ));
        for role in ["author", "committer"] {
            add(format!("{role} {author} {time} +0900\n"));
        }
        add(format!("data {}\n{message}\n", message.len()));
        for (index, parent) in parents.iter().enumerate() {
            let command = if index == 0 { "from" } else { "merge" };
            add(format!("{command} :{}\n", parent.0));
        }
        for (path, content) in files {
            add(format!(
                "M 100644 inline {path}\ndata {}\n{content}\n",
                content.len()
            ));
        }
        add("\n".to_owned());
        Mark(self.commits)
    }

    fn tag(&mut self, name: &str, target: Mark, author: &str, hours_ago: u64) {
        let time = self.now - hours_ago * 3_600;
        self.stream.push_str(&format!(
            "tag {name}\nfrom :{}\ntagger {author} {time} +0900\ndata {}\n{name}\n",
            target.0,
            name.len()
        ));
    }
}

/// Creates the repository `home/Developer/harbor` with its remote, worktrees,
/// stashes, changes, and operations.
pub fn create(home: &Path) -> Result<Demo> {
    let folder = home.join("Developer");
    fs::create_dir_all(&folder)?;
    let git = testing::git()
        .with_env("GIT_CONFIG_VALUE_0", "Mina Sato")
        .with_env("GIT_CONFIG_VALUE_1", "mina@example.com");
    let root = folder.join("harbor");
    let repository = Repository::create(&git, &root)?;
    import(&git, &root, &history())?;
    let call = |arguments: &[&str]| run(&git, repository.root(), arguments);
    call(&["reset", "--hard", "main"])?;

    // The remote has an older state of some branches.
    let origin = folder.join("servers/harbor.git");
    let origin = origin.display().to_string();
    call(&["clone", "--quiet", "--bare", ".", &origin])?;
    call(&[
        "remote",
        "add",
        "origin",
        "https://github.com/harbor-tides/harbor.git",
    ])?;
    let instead = format!("url.{origin}.insteadOf");
    call(&[
        "config",
        &instead,
        "https://github.com/harbor-tides/harbor.git",
    ])?;
    run(
        &git,
        Path::new(&origin),
        &["branch", "-f", "main", "main~1"],
    )?;
    run(
        &git,
        Path::new(&origin),
        &["branch", "-f", "feat/moon-phases", "feat/moon-phases~2"],
    )?;
    run(
        &git,
        Path::new(&origin),
        &["branch", "-D", "docs/usage", "spike/chart"],
    )?;
    call(&["fetch", "--quiet", "origin"])?;
    for branch in [
        "main",
        "feat/moon-phases",
        "fix/daylight-saving",
        "feat/languages",
    ] {
        call(&[
            "branch",
            "--set-upstream-to",
            &format!("origin/{branch}"),
            branch,
        ])?;
    }

    // Worktrees of other branches.
    for (name, branch) in [
        ("harbor-dst", "fix/daylight-saving"),
        ("harbor-usage", "docs/usage"),
        ("harbor-languages", "feat/languages"),
        ("harbor-ports", "feat/harbors"),
    ] {
        let path = folder.join(name);
        call(&[
            "worktree",
            "add",
            "--quiet",
            &path.display().to_string(),
            branch,
        ])?;
    }
    fs::write(folder.join("harbor-dst/src/clock.rs"), "//! Local times.\n")?;
    for name in OTHER_REPOSITORIES {
        fs::create_dir_all(folder.join(name))?;
    }

    call(&["switch", "--quiet", "feat/moon-phases"])?;
    create_clean_copy(&git, &root, &folder.join(CLEAN_FOLDER))?;
    create_rebase(&git, &root, &folder.join(REBASE_FOLDER))?;
    perform_operations(&repository)?;
    change_files(&repository)?;
    Ok(Demo { repository, git })
}

/// The name of a repository with only one commit.
pub const NEW_REPOSITORY: &str = "tide-clock";
/// The name of a worktree that waits for the user.
pub const INTERRUPTED_WORKTREE: &str =
    "harbor-a-very-long-name-that-does-not-fit-into-the-row-of-the-list";

/// Adds unusual states of worktrees, stashes, and operations. The images of the
/// documentation do not contain them.
pub fn add_unusual_states(repository: &Repository) -> Result<()> {
    let folder = repository.root().parent().context("The folder exists")?;
    let locked = folder.join("harbor-chart");
    if locked.exists() {
        return Ok(());
    }
    let call = |folder: &Path, arguments: &[&str]| run(repository.git(), folder, arguments);
    let add = |path: &Path, options: &[&str]| {
        let path = path.display().to_string();
        let command = ["worktree", "add", "--quiet"];
        call(
            repository.root(),
            &[&command, options, &[path.as_str(), "main"]].concat(),
        )
    };
    add(&locked, &["--detach"])?;
    let path = locked.display().to_string();
    let reason = "--reason=The disk is in the lighthouse";
    call(repository.root(), &["worktree", "lock", reason, &path])?;

    let missing = folder.join("harbor-missing");
    add(&missing, &["-b", "chore/old-folder"])?;
    fs::rename(&missing, folder.join("moved"))?;

    let conflict = folder.join(INTERRUPTED_WORKTREE);
    let branch = "feat/a-very-long-branch-name-that-explains-every-detail-of-the-work";
    add(&conflict, &["-b", branch])?;
    let worktree = Repository::open(repository.git(), &conflict)?;
    for idea in ["Another idea", "A better idea"] {
        fs::write(conflict.join("src/tide.rs"), format!("//! {idea}.\n"))?;
        let paths = vec!["src/tide.rs".into()];
        worktree
            .perform(&Operation::Stage { paths }, &Control::default())
            .result?;
        let commit = Operation::Commit {
            message: idea.to_owned(),
            amends: false,
            head: worktree.head()?,
        };
        worktree.perform(&commit, &Control::default()).result?;
    }
    // Git reports the conflict with an error.
    let _ = call(&conflict, &["rebase", "--onto", "main~1", "HEAD~1"]);

    // All worktrees share the stashes.
    let usage = folder.join("harbor-usage");
    let usage = Repository::open(repository.git(), &usage)?;
    let long = "A message that is much longer than the list of the stashes is wide";
    for message in ["", long] {
        for number in 1..=12 {
            let name = format!("example-{number}.txt");
            fs::write(usage.root().join(name), format!("Example {number}\n"))?;
        }
        fs::write(usage.root().join("README.md"), "# Harbor\n\nTides.\n")?;
        let save = Operation::SaveStash {
            message: message.to_owned(),
            includes_untracked: true,
        };
        usage.perform(&save, &Control::default()).result?;
    }

    let new = Repository::create(repository.git(), &folder.join(NEW_REPOSITORY))?;
    fs::write(new.root().join("README.md"), "# Tide clock\n")?;
    call(new.root(), &["add", "--all"])?;
    call(new.root(), &["commit", "--message", "Add a description"])?;
    Ok(())
}

fn import(git: &Git, root: &Path, stream: &str) -> Result<()> {
    let mut process = Command::new(git.program())
        .args(["fast-import", "--quiet"])
        .current_dir(root)
        .stdin(Stdio::piped())
        .spawn()?;
    let mut input = process.stdin.take().context("The process has an input")?;
    input.write_all(stream.as_bytes())?;
    drop(input);
    ensure!(process.wait()?.success(), "Git refused the commits");
    Ok(())
}

fn run(git: &Git, folder: &Path, arguments: &[&str]) -> Result<()> {
    let status = Command::new(git.program())
        .args([
            "-c",
            "user.name=Mina Sato",
            "-c",
            "user.email=mina@example.com",
        ])
        .args(arguments)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .current_dir(folder)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    ensure!(status.success(), "git {arguments:?} failed");
    Ok(())
}

fn history() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs());
    let mut history = History {
        now,
        ..History::default()
    };
    let text = |text: &str| text.to_owned();
    let note = |line: &str| ("CHANGELOG.md", format!("# Changelog\n\n- {line}\n"));
    let main = "main";

    let start = history.commit(
        main,
        &[],
        (MINA, 900),
        "Start the project",
        [
            ("README.md", text(README)),
            ("src/main.rs", text("fn main() {}\n")),
            (".gitignore", text("target/\n")),
        ],
    );
    let model = history.commit(
        main,
        &[start],
        (MINA, 880),
        "feat: add the tide model",
        [("src/tide.rs", text(TIDE_1))],
    );
    let ports = history.commit(
        "feat/harbors",
        &[model],
        (LEO, 860),
        "feat: read the harbors from a file",
        [("data/harbors.csv", text("yokohama,35.45,139.65\n"))],
    );
    let degrees = history.commit(
        main,
        &[model],
        (ANA, 850),
        "fix: calculate with degrees\n\nThe tables of the authorities contain angles in degrees.\n\
         The function cos needs radians, so all heights were wrong.",
        [("src/tide.rs", text(TIDE_2))],
    );
    let more_ports = history.commit(
        "feat/harbors",
        &[ports],
        (LEO, 820),
        "feat: add 12 harbors of Europe",
        [("data/harbors.csv", text(HARBORS))],
    );
    let merged = history.commit(
        main,
        &[degrees, more_ports],
        (MINA, 800),
        "Merge the branch feat/harbors",
        [
            note("Harbor knows 14 harbors"),
            ("data/harbors.csv", text(HARBORS)),
        ],
    );
    history.tag("v1.0.0", merged, MINA, 799);
    let high = history.commit(
        main,
        &[merged],
        (MINA, 640),
        "feat: find the times of high water",
        [("src/tide.rs", text(TIDE_3)), ("src/table.rs", text(TABLE))],
    );
    let chart = history.commit(
        "spike/chart",
        &[high],
        (LEO, 610),
        "wip: draw a chart in the terminal",
        [("src/chart.rs", text("//! Draws the tide of one day.\n"))],
    );
    history.commit(
        "spike/chart",
        &[chart],
        (LEO, 600),
        "wip: use Braille characters",
        [(
            "src/chart.rs",
            text("//! Draws the tide of one day with dots.\n"),
        )],
    );
    let languages = history.commit(
        "feat/languages",
        &[high],
        (ANA, 520),
        "feat: translate the table into Portuguese",
        [("i18n/pt.toml", text("high_water = \"Preia-mar\"\n"))],
    );
    let speed = history.commit(
        main,
        &[high],
        (LEO, 500),
        "perf: calculate each height once",
        [note("The table appears 3 times faster")],
    );
    let german = history.commit(
        "feat/languages",
        &[languages],
        (LEO, 470),
        "feat: translate the table into German",
        [("i18n/de.toml", text("high_water = \"Hochwasser\"\n"))],
    );
    let merged = history.commit(
        main,
        &[speed, german],
        (ANA, 400),
        "Merge the branch feat/languages",
        [
            note("The table has 3 languages"),
            ("i18n/pt.toml", text("high_water = \"Preia-mar\"\n")),
            ("i18n/de.toml", text("high_water = \"Hochwasser\"\n")),
        ],
    );
    history.tag("v1.1.0", merged, ANA, 399);
    let usage = history.commit(
        "docs/usage",
        &[merged],
        (ANA, 300),
        "docs: explain the options",
        [("docs/options.md", text("# Options\n"))],
    );
    history.commit(
        "docs/usage",
        &[usage],
        (ANA, 292),
        "docs: add an example with two harbors",
        [(
            "docs/options.md",
            text("# Options\n\nharbor yokohama lisbon\n"),
        )],
    );
    let clippy = history.commit(
        main,
        &[merged],
        (MINA, 220),
        "ci: check the code with Clippy",
        [(".github/workflows/ci.yml", text("name: CI\n"))],
    );
    let saving = history.commit(
        "fix/daylight-saving",
        &[clippy],
        (LEO, 160),
        "test: add the day of the clock change",
        [("tests/clock.rs", text("//! Checks the clock change.\n"))],
    );
    history.commit(
        "fix/daylight-saving",
        &[saving],
        (LEO, 150),
        "fix: skip the missing hour in March",
        [(
            "src/clock.rs",
            text("//! Local times without the missing hour.\n"),
        )],
    );
    let moon = history.commit(
        "feat/moon-phases",
        &[clippy],
        (MINA, 74),
        "feat: calculate the phase of the moon",
        [(
            "src/moon.rs",
            text("//! The phases of the moon.\n\npub fn phase() {}\n"),
        )],
    );
    let base = history.commit(
        main,
        &[clippy],
        (ANA, 52),
        "docs: describe the source of the data",
        [("data/README.md", text("# Sources\n"))],
    );
    let names = history.commit(
        "feat/moon-phases",
        &[moon],
        (MINA, 30),
        "feat: name the eight phases",
        [(
            "src/moon.rs",
            text("//! The eight phases of the moon.\n\npub fn phase() {}\n"),
        )],
    );
    history.commit(
        main,
        &[base],
        (LEO, 21),
        "build: update the dependencies",
        [("Cargo.lock", text("version = 4\n"))],
    );
    history.commit(
        "feat/moon-phases",
        &[names],
        (MINA, 3),
        "feat: show the phase in the table",
        [note("The table shows the phase of the moon")],
    );
    history.stream
}

/// Creates a copy in `folder` that has no changes, but new commits.
fn create_clean_copy(git: &Git, source: &Path, folder: &Path) -> Result<()> {
    let root = copy(git, source, folder)?;
    let copy = Repository::open(git, &root)?;
    for (path, message) in [
        ("docs/eclipse.md", "docs: explain eclipses"),
        ("docs/seasons.md", "docs: explain the seasons"),
        ("docs/sources.md", "docs: list the sources"),
    ] {
        commit(&copy, message, &[(path, "# Notes\n")])?;
    }
    Ok(())
}

/// Creates a copy in `folder` in which a rebase waits for the user.
fn create_rebase(git: &Git, source: &Path, folder: &Path) -> Result<()> {
    let root = copy(git, source, folder)?;
    let copy = Repository::open(git, &root)?;
    let table = |line: &str| TABLE.replace("    println!(\"{name}\");\n", line);
    let ours = table("    println!(\"{name} ({} parts)\", parts.len());\n");
    let theirs = table("    println!(\"{name}  {}\", moon::today());\n")
        .replace("{minutes:02}", "{minutes:02.0}");
    run(
        git,
        &root,
        &["switch", "--quiet", "--create", "feat/moon-table"],
    )?;
    commit(
        &copy,
        "docs: explain the moon",
        &[("docs/moon.md", "# The moon\n")],
    )?;
    commit(
        &copy,
        "feat: print the phase beside the name",
        &[
            ("src/table.rs", &theirs),
            (
                "CHANGELOG.md",
                "# Changelog\n\n- The table names the phase\n",
            ),
            ("src/moon.rs", "//! The phases and names of the moon.\n"),
            (
                "docs/observations/yokohama/the-moon-above-the-harbor-in-winter.md",
                "# Winter\n",
            ),
        ],
    )?;
    commit(
        &copy,
        "test: check the table",
        &[("tests/table.rs", "//! Checks the table.\n")],
    )?;
    run(
        git,
        &root,
        &["switch", "--quiet", "--create", "next", "HEAD~3"],
    )?;
    fs::remove_file(root.join("CHANGELOG.md"))?;
    commit(
        &copy,
        "feat: print the number of parts",
        &[("src/table.rs", &ours)],
    )?;
    run(git, &root, &["switch", "--quiet", "feat/moon-table"])?;
    let operation = Operation::Rebase {
        onto: "next".to_owned(),
        head: copy.head()?,
    };
    copy.perform(&operation, &Control::default()).result?;
    Ok(())
}

/// Clones a repository, and returns the root of the copy.
fn copy(git: &Git, source: &Path, folder: &Path) -> Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let root = folder.join("harbor");
    let (from, to) = (source.display().to_string(), root.display().to_string());
    run(git, folder, &["clone", "--quiet", &from, &to])?;
    Ok(root)
}

/// Writes files, and creates a commit with them.
fn commit(repository: &Repository, message: &str, files: &[(&str, &str)]) -> Result<()> {
    for (path, content) in files {
        let path = repository.root().join(path);
        fs::create_dir_all(path.parent().context("A file has a folder")?)?;
        fs::write(path, content)?;
    }
    let perform = |operation: Operation| repository.perform(&operation, &Control::default()).result;
    let changes = repository.status()?.changes.into_iter();
    let paths = changes.map(|change| change.path).collect();
    perform(Operation::Stage { paths })?;
    perform(Operation::Commit {
        message: message.to_owned(),
        amends: false,
        head: repository.head()?,
    })?;
    Ok(())
}

/// Fills the list of operations.
fn perform_operations(repository: &Repository) -> Result<()> {
    let write = |path: &str, content: &str| fs::write(repository.root().join(path), content);
    let perform = |operation: Operation| repository.perform(&operation, &Control::default()).result;

    write("src/chart.rs", "//! An idea for later.\n")?;
    perform(Operation::SaveStash {
        message: "Chart with colors".to_owned(),
        includes_untracked: true,
    })?;
    perform(Operation::CreateBranch {
        name: "feat/moon-rise".to_owned(),
        start: "HEAD".to_owned(),
        switches: false,
    })?;
    write("src/moon.rs", &moon(false))?;
    perform(Operation::Stage {
        paths: vec!["src/moon.rs".into()],
    })?;
    perform(Operation::Commit {
        message: "feat: calculate the lit part of the moon".to_owned(),
        amends: false,
        head: repository.head()?,
    })?;
    perform(Operation::CreateTag {
        name: "preview".to_owned(),
        target: "HEAD".to_owned(),
        message: String::new(),
    })?;
    nenrin_git::testing::undo(repository)?;
    Ok(())
}

/// Changes files in the index and in the working tree.
fn change_files(repository: &Repository) -> Result<()> {
    let root = repository.root();
    let write = |path: &str, content: &str| fs::write(root.join(path), content);
    let staged: Vec<PathBuf> = vec!["src/table.rs".into(), "docs/moon.md".into()];
    fs::create_dir_all(root.join("docs"))?;
    write(
        "src/table.rs",
        &TABLE.replace(
            "    println!(\"{name}\");\n",
            "    println!(\"{name}  {}\", moon::today());\n",
        ),
    )?;
    write(
        "docs/moon.md",
        "# The moon\n\nHarbor shows the phase of the moon.\n",
    )?;
    repository
        .perform(&Operation::Stage { paths: staged }, &Control::default())
        .result?;
    write("src/moon.rs", &moon(true))?;
    write(
        "README.md",
        &README.replace(
            "high water and low water",
            "high water, low water, and the moon",
        ),
    )?;
    write("notes.txt", "Ask Leo about the eclipse.\n")?;
    fs::remove_file(root.join("data/harbors.csv"))?;
    Ok(())
}

/// Returns the source of the moon before or after the change in the images.
fn moon(is_changed: bool) -> String {
    let start = "\
//! The eight phases of the moon.

/// The time between two new moons in days.
const MONTH: f64 = 29.530_588;
/// The Julian day of a new moon.
const NEW_MOON: f64 = 2_451_550.1;

/// A phase of the moon.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    New,
    FirstQuarter,
    Full,
    LastQuarter,
}
";
    let (before, after) = (
        "
/// Returns the age of the moon in days.
pub fn age(day: f64) -> f64 {
    (day - NEW_MOON) % MONTH
}

/// Returns the lit part between 0 and 1.
pub fn lit(day: f64) -> f64 {
    let angle = age(day) / MONTH * 360.0;
    (1.0 - angle.cos()) / 2.0
}
",
        "
/// Returns the age of the moon in days.
///
/// The result is correct for days before the first new moon, too.
pub fn age(day: f64) -> f64 {
    (day - NEW_MOON).rem_euclid(MONTH)
}

/// Returns the lit part between 0 and 1.
pub fn lit(day: f64) -> f64 {
    let angle = age(day) / MONTH * 360.0;
    (1.0 - angle.to_radians().cos()) / 2.0
}
",
    );
    format!("{start}{}", if is_changed { after } else { before })
}
