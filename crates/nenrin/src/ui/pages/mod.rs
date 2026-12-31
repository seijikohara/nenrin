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

use gpui_kit::{Rems, rems};

/// The usual width of the list on the left side of a page, and its limits.
const LIST_WIDTH: f32 = 340.;
const LIST_WIDTHS: (f32, f32) = (260., 520.);
/// The smallest width for the content beside the list. Its buttons need two lines then.
const CONTENT_WIDTH: Rems = rems(20.);
