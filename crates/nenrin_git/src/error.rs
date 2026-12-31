//! The errors of this crate.

use std::{io, path::PathBuf};

/// Explains why a function of this crate failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The search path contains no Git executable.
    #[error("Git is not installed. Run `xcode-select --install` in a terminal to install it")]
    NoGit,
    /// Git is older than the version that this crate needs.
    #[error("Nenrin needs Git {needed} or later, but {} has the version {version}", .program.display())]
    OldGit {
        /// The executable.
        program: PathBuf,
        /// The version of the executable.
        version: String,
        /// The first version that works.
        needed: String,
    },
    /// The Git executable does not start, or it cannot report its version.
    #[error("{} does not work: {message}", .program.display())]
    BrokenGit {
        /// The executable.
        program: PathBuf,
        /// The explanation of the system or of the executable.
        message: String,
    },
    /// The folder is not part of a repository.
    #[error("{} is not in a Git repository", .0.display())]
    NoRepository(PathBuf),
    /// The repository has no working tree of its own.
    #[error("{} is a bare repository", .0.display())]
    Bare(PathBuf),
    /// Git ended with an error.
    #[error("{message}")]
    Command {
        /// The command as the user would write it in a terminal.
        command: String,
        /// The explanation of Git.
        message: String,
        /// The changes that remain, if Git had finished a part of an operation.
        remains: Option<String>,
    },
    /// The user canceled the operation before it changed anything.
    #[error("the operation was canceled")]
    Canceled,
    /// The user canceled the operation after it had changed a part of the
    /// repository. The text explains what remains.
    #[error("{0}")]
    Stopped(String),
    /// Git printed something that this crate does not understand.
    #[error("the output of `{command}` has an unknown format")]
    UnknownOutput {
        /// The command as the user would write it in a terminal.
        command: String,
    },
    /// The repository changed after the operation, so an undo would remove later
    /// work.
    #[error("{0}")]
    ChangedSince(String),
    /// The repository differs from the state that the user saw when the user
    /// requested the operation. Nothing changed. The text explains the difference.
    #[error("{0}")]
    Outdated(String),
    /// There is no operation to undo or to redo.
    #[error("there is nothing to undo")]
    NothingToUndo,
    /// The operation needs another state of the repository.
    #[error("{0}")]
    NotPossible(String),
    /// The operating system returned an error.
    #[error(transparent)]
    Io(#[from] io::Error),
}
