//! The description of a run of Git that changes a repository.
//!
//! A dialog, the list of operations, and the run itself use the same description,
//! so the user always sees the command that runs.

use std::{ffi::OsString, os::unix::ffi::OsStrExt as _, path::PathBuf};

use crate::{
    Control, Error, Repository,
    git::{Call, display_command},
};

/// The number of paths in the text of a command. More paths are not readable, and
/// they would fill the list of operations.
const MAX_DISPLAYED_PATHS: usize = 20;

/// The option that keeps the content of submodules. With the setting `submodule.recurse`,
/// Git would replace the content, and an undo could not restore it.
pub(crate) const KEEP_SUBMODULES: &str = "--no-recurse-submodules";
/// The arguments with the effect of [`KEEP_SUBMODULES`] for commands without the option.
/// These commands run `git reset` or `git checkout`.
pub(crate) const KEEP_SUBMODULES_IN_STEPS: &[&str] = &["-c", "submodule.recurse=false"];

/// A run of Git.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Invocation {
    arguments: Vec<OsString>,
    paths: Vec<PathBuf>,
    /// Whether Git reads the paths from its standard input. The operating system
    /// limits the length of the arguments, but not of the input.
    reads_paths: bool,
    input: Vec<u8>,
    environment: Vec<(&'static str, OsString)>,
}

impl Invocation {
    pub fn new<I>(arguments: I) -> Self
    where
        I: IntoIterator,
        I::Item: Into<OsString>,
    {
        Self {
            arguments: arguments.into_iter().map(Into::into).collect(),
            paths: Vec::new(),
            reads_paths: true,
            input: Vec::new(),
            environment: Vec::new(),
        }
    }

    /// Adds an argument at the end.
    pub fn argument(mut self, argument: impl Into<OsString>) -> Self {
        self.arguments.push(argument.into());
        self
    }

    /// Limits the run to files. Git does not interpret characters such as `*` in
    /// the paths.
    pub fn for_paths<I>(arguments: I, paths: impl IntoIterator<Item = PathBuf>) -> Self
    where
        I: IntoIterator,
        I::Item: Into<OsString>,
    {
        let mut invocation = Self::new(["--literal-pathspecs"]);
        invocation
            .arguments
            .extend(arguments.into_iter().map(Into::into));
        invocation.paths = paths.into_iter().collect();
        invocation
    }

    /// Passes the paths as arguments, because some commands do not read them from
    /// the standard input.
    pub fn with_path_arguments(mut self) -> Self {
        self.reads_paths = false;
        self
    }

    /// Sets the text that Git reads from its standard input.
    pub fn input(mut self, input: Vec<u8>) -> Self {
        self.input = input;
        self
    }

    pub fn env(mut self, name: &'static str, value: impl Into<OsString>) -> Self {
        self.environment.push((name, value.into()));
        self
    }

    /// Returns the command as the user would write it in a terminal.
    pub fn display(&self) -> String {
        let mut arguments = self.arguments.clone();
        if !self.paths.is_empty() {
            arguments.push("--".into());
            arguments.extend(
                self.paths
                    .iter()
                    .take(MAX_DISPLAYED_PATHS)
                    .map(|path| path.clone().into_os_string()),
            );
        }
        let mut text = display_command(&arguments);
        if self.paths.len() > MAX_DISPLAYED_PATHS {
            text.push_str(" …");
        }
        text
    }

    /// Runs Git, and returns everything that it printed.
    pub fn run(&self, repository: &Repository, control: &Control) -> Result<String, Error> {
        self.call(repository).run(control)
    }

    /// Prepares the run in a repository.
    pub fn call<'a>(&self, repository: &'a Repository) -> Call<'a> {
        let mut call = repository.call(&self.arguments);
        if self.paths.is_empty() {
            call = call.input(self.input.clone());
        } else if !self.reads_paths {
            call = call.args(["--"]).args(&self.paths);
        } else {
            call = call
                .args(["--pathspec-from-file=-", "--pathspec-file-nul"])
                .input(nul_separated(&self.paths));
        }
        for (name, value) in &self.environment {
            call = call.env(name, value);
        }
        call
    }
}

/// Returns the paths in the format that Git reads with the option `-z`.
pub(crate) fn nul_separated<'a>(paths: impl IntoIterator<Item = &'a PathBuf>) -> Vec<u8> {
    let mut text = Vec::new();
    for path in paths {
        text.extend_from_slice(path.as_os_str().as_bytes());
        text.push(0);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_contains_the_paths_as_arguments() {
        let invocation = Invocation::for_paths(["add", "--all"], ["-a.txt".into(), "b c".into()]);
        assert_eq!(
            invocation.display(),
            "git --literal-pathspecs add --all -- -a.txt 'b c'"
        );
    }

    #[test]
    fn the_text_leaves_out_most_of_many_paths() {
        let paths = (0..1000).map(|number| PathBuf::from(format!("{number}.txt")));
        let text = Invocation::for_paths(["add"], paths).display();
        assert!(text.ends_with(" 19.txt …"), "{text}");
    }
}
