//! The pages of the window.

pub mod changes;
#[cfg(test)]
pub(super) mod harness;
pub mod history;
pub mod stashes;
pub mod undo;
pub mod worktrees;

pub use changes::{ChangesPage, DraftChanged};
pub use history::HistoryPage;
pub use stashes::StashesPage;
pub use undo::UndoPage;
pub use worktrees::WorktreesPage;
