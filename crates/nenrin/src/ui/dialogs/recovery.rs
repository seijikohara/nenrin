//! The question before the return to the state before an operation that did not end.

use gpui_kit::{App, Entity, Window};
use nenrin_git::JournalEntry;

use super::{Style, confirm_all};
use crate::model::RepositoryModel;

const EXPLANATION: &str = "Nenrin stopped before it could record the result of the operation. \
                           The restore can also replace the changes that you made to the same \
                           files before Nenrin started again. ⇧⌘Z returns to the current state.";

/// Asks before the undo of an operation that ended together with the app.
pub fn restore(
    entry: &JournalEntry,
    model: &Entity<RepositoryModel>,
    window: &mut Window,
    cx: &mut App,
) {
    let title = format!("Restore the state before “{}”?", entry.title);
    let (id, model) = (entry.id, model.clone());
    let undo = move |_, cx: &mut App| model.update(cx, |model, cx| model.undo(id, cx));
    let style = Style::new(title, "Restore");
    confirm_all(style, EXPLANATION, Vec::new(), undo, window, cx);
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use nenrin_git::{MergeMode, Operation, testing::TestRepository};

    use crate::ui::dialogs::testing::TestWindow;

    /// Creates a repository in which the app ended during a merge.
    fn unfinished_merge() -> TestRepository {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Start");
        test.git(&["switch", "--create", "feature"]);
        test.commit_file("b.txt", "two\n", "Add a file");
        test.git(&["switch", "main"]);
        test.perform_unrecorded(&Operation::Merge {
            source: "feature".to_owned(),
            mode: MergeMode::Automatic,
            head: test.repository().head().unwrap(),
        });
        test
    }

    #[gpui_kit::test]
    fn the_window_offers_the_state_before_an_unfinished_operation(cx: &mut TestAppContext) {
        let test = unfinished_merge();
        let mut window = TestWindow::new(test.repository(), cx);
        window.click("Restore…");
        assert!(!window.has("Restore…"), "the message disappears");
        assert!(test.read("b.txt").is_some(), "the user has not agreed yet");
        window.click("Restore");
        assert_eq!(test.read("b.txt"), None);
        window.press("shift-cmd-z");
        assert!(test.read("b.txt").is_some());
        // The operation is complete, so no question appears any more.
        window.press("cmd-z");
        assert_eq!(test.read("b.txt"), None);
    }

    #[gpui_kit::test]
    fn the_undo_keys_ask_before_they_restore(cx: &mut TestAppContext) {
        let test = unfinished_merge();
        let mut window = TestWindow::new(test.repository(), cx);
        window.press("cmd-z");
        assert!(window.has("Restore"));
        window.press("escape");
        assert!(!window.has("Restore"));
        assert!(test.read("b.txt").is_some());
        window.press("cmd-z");
        window.press("enter");
        assert_eq!(test.read("b.txt"), None);
    }
}
