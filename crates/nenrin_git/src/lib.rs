//! Reads and changes Git repositories.
//!
//! The crate runs the Git executable, so hooks, credential helpers, signatures,
//! and extensions work in the same way as in a terminal. Every function blocks
//! until Git ends. Call the functions outside the main thread.
//!
//! [`Repository::perform`] records the state before and after each change.
//! [`Repository::undo`] returns to the state before.

#![forbid(unsafe_code)]

mod blame;
mod change;
mod details;
mod diff;
mod disk;
mod error;
mod flush;
mod git;
mod graph;
mod hosting;
mod interruption;
mod invocation;
mod journal;
mod lfs;
mod log;
mod oid;
mod operation;
mod patch;
mod patches;
mod perform;
mod plan;
mod preview;
mod raw_diff;
mod rebase;
mod recovery;
mod refs;
mod repository;
mod restore;
mod seen;
mod snapshot;
mod stash;
mod status;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod undo;
mod worktree;

pub use blame::{BlameLine, FileVersion};
pub use details::{CommitDetails, FileSummary};
pub use diff::{
    DiffContent, DiffOptions, DiffTarget, FileDiff, Fingerprint, Hunk, Line, LineKind, Version,
};
pub use error::Error;
pub use git::{Control, Git, Progress};
pub use graph::{Edge, GraphBuilder, GraphRow, Half, Lane};
pub use hosting::WebPages;
pub use interruption::StepId;
pub use lfs::LfsFile;
pub use log::{Commit, Filter, LogQuery, Person, Scope};
pub use oid::Oid;
pub use operation::{
    MergeMode, Operation, PatchTarget, PullMode, RemoteBranchName, ResetMode, Side,
};
pub use patch::LineSelection;
pub use perform::{Execution, Outcome};
pub use preview::{MovedReference, ReferenceKind, UndoPreview};
pub use rebase::{RebaseAction, RebaseStep};
pub use refs::{Branch, Refs, Remote, RemoteBranch, Tag, Upstream, short_name};
pub use repository::{Head, Repository};
pub use stash::Stash;
pub use status::{Change, ChangeKind, Conflict, InProgress, Status};
pub use undo::{JournalEntry, JournalStep};
pub use worktree::{Merged, Worktree, WorktreeOverview};
