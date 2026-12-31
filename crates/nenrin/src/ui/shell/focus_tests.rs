//! The keys after the element with the keyboard focus disappears.

use gpui_kit::{ElementId, TestAppContext, component::WindowExt as _};
use nenrin_git::testing::TestRepository;

use crate::{model::Page, ui::pages::harness::TestWindow};

/// More than the number of controls in the window.
const FOCUS_STEPS: usize = 80;

impl TestWindow<'_> {
    /// Moves the focus to a control with the Tab key.
    fn focus_on(&mut self, id: impl Into<ElementId>) {
        let id = id.into();
        for _ in 0..FOCUS_STEPS {
            if self.is_focused(id.clone()) {
                return;
            }
            self.press("tab");
        }
        panic!("the Tab key does not reach {id:?}");
    }

    fn has_dialog(&mut self) -> bool {
        self.read(|window, cx| window.has_active_dialog(cx))
    }

    fn is_list_focused(&mut self) -> bool {
        let shell = self.shell().clone();
        self.read(|window, cx| {
            let open = shell.read(cx).open.as_ref().unwrap();
            open.focus_handle(cx).is_focused(window)
        })
    }

    /// Checks that an arrow key returns to the list of the page.
    fn expect_return(&mut self) {
        assert!(!self.is_list_focused());
        self.press("down");
        assert!(
            self.is_list_focused(),
            "the key does not return to the list"
        );
    }

    fn page(&mut self) -> Option<Page> {
        let shell = self.shell().clone();
        self.read(|_, cx| shell.read(cx).page())
    }

    /// Checks that the commands of the window have their keys.
    fn expect_keys(&mut self) {
        self.press("cmd-k");
        assert!(self.has_dialog(), "the key opens no palette");
        self.press("escape");
        assert!(!self.has_dialog(), "the key closes no palette");
        self.press("cmd-5");
        assert_eq!(self.page(), Some(Page::Undo));
        self.press("cmd-1");
        assert_eq!(self.page(), Some(Page::Changes));
    }
}

fn repository() -> TestRepository {
    let test = TestRepository::new();
    test.write("notes.txt", "one\n");
    test.git(&["add", "notes.txt"]);
    test.commit("Add the notes");
    test
}

/// Creates a repository with stashes.
fn stashes(count: usize) -> TestRepository {
    let test = repository();
    for number in 0..count {
        test.write("notes.txt", format!("change {number}\n"));
        test.git(&["stash", "push", "--quiet", "-m", &format!("Text {number}")]);
    }
    test
}

#[gpui_kit::test]
fn the_keys_work_after_the_button_of_a_stash(cx: &mut TestAppContext) {
    let test = stashes(3);
    let mut window = TestWindow::open(&test, Page::Stashes, cx);
    window.focus_on("drop");
    window.press("enter");
    assert_eq!(window.snapshot().stashes.len(), 2);
    // The second key drops no other stash.
    window.press("enter space");
    assert_eq!(window.snapshot().stashes.len(), 2);
    window.expect_return();
    window.press("down");
    window.focus_on("drop");
    window.press("enter");
    assert_eq!(window.snapshot().stashes.len(), 1);
    window.expect_keys();
}

#[gpui_kit::test]
fn the_keys_work_after_the_last_stash(cx: &mut TestAppContext) {
    let test = stashes(1);
    let mut window = TestWindow::open(&test, Page::Stashes, cx);
    window.press("backspace");
    assert!(window.snapshot().stashes.is_empty());
    window.press("backspace enter");
    window.expect_keys();
}

#[gpui_kit::test]
fn the_keys_work_after_the_undo_button(cx: &mut TestAppContext) {
    let test = repository();
    test.write("notes.txt", "two\n");
    let mut window = TestWindow::open(&test, Page::Changes, cx);
    window.press("backspace");
    window.focus_on("undo");
    window.press("enter");
    assert!(window.snapshot().undoable().is_none());
    // The button is not available now.
    window.press("enter");
    assert!(window.snapshot().redoable().is_some());
    window.expect_keys();
}

#[gpui_kit::test]
fn the_keys_work_after_the_button_of_an_operation(cx: &mut TestAppContext) {
    let test = repository();
    test.write("notes.txt", "two\n");
    let mut window = TestWindow::open(&test, Page::Changes, cx);
    window.press("backspace cmd-5");
    window.click("step");
    assert!(window.snapshot().undoable().is_none());
    window.expect_keys();
}

#[gpui_kit::test]
fn the_keys_work_without_the_sidebar(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::open(&test, Page::Changes, cx);
    window.focus_on(("add-button", 0_usize));
    window.press("alt-cmd-s");
    window.expect_return();
    window.expect_keys();
}

#[gpui_kit::test]
fn the_keys_work_after_the_last_change(cx: &mut TestAppContext) {
    let test = repository();
    test.write("notes.txt", "two\n");
    let mut window = TestWindow::open(&test, Page::Changes, cx);
    // The button is in the list, but the key belongs to the button.
    window.press("cmd-a up");
    window.focus_on("stage-all");
    window.press("enter");
    let snapshot = window.snapshot();
    assert!(snapshot.status.changes[0].staged.is_some());
    // The button "Unstage all" replaces the button.
    window.press("enter");
    let snapshot = window.snapshot();
    assert!(snapshot.status.changes[0].staged.is_some());
    window.expect_return();
    window.expect_keys();
}

#[gpui_kit::test]
fn the_keys_work_after_a_dialog(cx: &mut TestAppContext) {
    let test = repository();
    test.write("notes.txt", "two\n");
    let mut window = TestWindow::open(&test, Page::Changes, cx);
    window.press("shift-cmd-s");
    assert!(window.has_dialog());
    window.click("cancel");
    assert!(window.is_list_focused());
    window.press("cmd-4");
    window.focus_on("save-first");
    window.press("enter");
    assert!(window.has_dialog());
    // The button that opened the dialog disappears with the first stash.
    window.press("enter");
    assert_eq!(window.snapshot().stashes.len(), 1);
    window.expect_return();
    window.expect_keys();
}
