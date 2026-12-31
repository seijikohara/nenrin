//! The keys while a menu is open. They belong to the menu, and not to the selected rows.

use gpui_kit::{ElementId, TestAppContext, test::TestWindowExt as _};
use nenrin_git::testing::TestRepository;

use crate::{model::Page, ui::pages::harness::TestWindow};

/// The keys of the rows and of the window. Space is the first one, because a letter can
/// select an item of the menu.
const KEYS: &str = "space backspace delete cmd-c cmd-backspace cmd-a shift-down cmd-down cmd-z \
                    cmd-enter shift-cmd-a shift-cmd-f cmd-s pagedown j k";

/// Creates a repository with two changed files and two stashes.
fn repository() -> TestRepository {
    let test = TestRepository::new();
    for name in ["a.txt", "b.txt"] {
        test.write(name, "one\n");
    }
    test.git(&["add", "."]);
    test.commit("Start");
    for text in ["two\n", "three\n"] {
        test.write("a.txt", text);
        test.git(&["stash", "push", "--quiet", "-m", "Text"]);
    }
    for name in ["a.txt", "b.txt"] {
        test.write(name, "four\n");
    }
    test.git(&[
        "worktree",
        "add",
        "--quiet",
        "-b",
        "topic",
        "../project-topic",
    ]);
    test
}

impl TestWindow<'_> {
    /// Opens the menu of an element, and presses the keys of its list.
    fn press_in_menu(&mut self, id: impl Into<ElementId>) {
        self.update(|window, cx| window.right_click(id, cx));
        let state = |window: &mut Self| {
            let snapshot = window.snapshot();
            let journal: Vec<_> = snapshot.journal.iter().map(|it| it.is_undone).collect();
            (
                snapshot.status.clone(),
                snapshot.stashes.clone(),
                snapshot.refs.clone(),
                journal,
            )
        };
        let before = state(self);
        for key in KEYS.split_whitespace() {
            assert!(self.has("popup-menu"), "the menu closed before {key}");
            self.press(key);
            assert!(state(self) == before, "{key} changes the repository");
            assert_eq!(self.copied(), "", "{key} copies a text");
        }
        self.press("escape");
        assert!(!self.has("popup-menu"));
    }
}

#[gpui_kit::test]
fn the_keys_of_a_menu_change_no_file(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::open(&test, Page::Changes, cx);
    window.press("up");
    window.press_in_menu(("file", 2_usize));
    // The menu selected its row, and no key moved the selection.
    let selected = window.read(|window, _| window.find(("file", 2_usize)).selected());
    assert_eq!(selected, Some(true));
}

#[gpui_kit::test]
fn the_keys_of_a_menu_change_no_stash(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::open(&test, Page::Stashes, cx);
    window.press_in_menu(("stash", 1_usize));
    let selected = window.read(|window, _| window.find(("stash", 1_usize)).selected());
    assert_eq!(selected, Some(true));
}

#[gpui_kit::test]
fn the_keys_of_a_menu_change_no_worktree(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    window.press_in_menu(("worktree", 0_usize));
    assert!(!window.has("dialog"));
}

#[gpui_kit::test]
fn the_keys_of_a_menu_change_no_operation(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::open(&test, Page::Changes, cx);
    // The operation is the first in the list.
    window.press("backspace cmd-5");
    window.press_in_menu(("operation", 0_usize));
}

#[gpui_kit::test]
fn the_keys_of_a_menu_change_no_branch(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::open(&test, Page::History, cx);
    window.press_in_menu(("row", 1_usize));
    window.press_in_menu(("commit", 0_usize));
}
