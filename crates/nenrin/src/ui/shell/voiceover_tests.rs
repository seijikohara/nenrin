//! The row that VoiceOver follows while the keyboard focus stays on a list.

use gpui_kit::{TestAppContext, test::TestWindowExt as _};
use nenrin_git::testing::TestRepository;

use crate::{model::Page, ui::pages::harness::TestWindow};

/// Creates a repository with two commits, two stashes, two worktrees, and two changed files.
fn repository() -> TestRepository {
    let test = TestRepository::new();
    for text in ["one\n", "two\n"] {
        test.write("a.txt", text);
        test.write("b.txt", text);
        test.git(&["add", "."]);
        test.commit(text.trim());
    }
    for text in ["three\n", "four\n"] {
        test.write("a.txt", text);
        test.write("b.txt", text);
        test.git(&["stash", "push", "--quiet", "-m", text.trim()]);
    }
    let folder = "../project-topic";
    test.git(&["worktree", "add", "--quiet", "-b", "topic", folder]);
    test.write("a.txt", "five\n");
    test.write("b.txt", "five\n");
    test
}

impl TestWindow<'_> {
    /// Checks that VoiceOver reads a selected row.
    fn expect_spoken(&mut self, list: &'static str, index: usize) {
        let row = self.read(|window, _| {
            let row = window.find((list, index));
            assert_eq!(row.selected(), Some(true), "{list} {index}");
            row.label().unwrap().to_owned()
        });
        assert_eq!(self.spoken(), row);
    }

    /// Moves the selection of a list with the keys, and checks each row.
    fn expect_spoken_rows(&mut self, list: &'static str) {
        self.press("home");
        self.expect_spoken(list, 0);
        self.press("down");
        self.expect_spoken(list, 1);
        self.press("up");
        self.expect_spoken(list, 0);
    }
}

#[gpui_kit::test]
fn voiceover_follows_the_changed_files(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::open(&test, Page::Changes, cx);
    window.start_voiceover();
    // The first row is the title of the section.
    window.press("home");
    window.expect_spoken("file", 1);
    window.press("down");
    window.expect_spoken("file", 2);
    // Only one of the selected rows is the current one.
    window.press("shift-up");
    window.expect_spoken("file", 1);
}

#[gpui_kit::test]
fn voiceover_follows_the_commits(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::open(&test, Page::History, cx);
    window.start_voiceover();
    window.expect_spoken_rows("commit");
    window.press("shift-down");
    window.expect_spoken("commit", 1);
    window.update(|window, cx| window.click(("file", 1_usize), cx));
    window.expect_spoken_rows("file");
}

#[gpui_kit::test]
fn voiceover_follows_the_stashes(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::open(&test, Page::Stashes, cx);
    window.start_voiceover();
    window.expect_spoken_rows("stash");
    window.update(|window, cx| window.click(("file", 1_usize), cx));
    window.expect_spoken_rows("file");
}

#[gpui_kit::test]
fn voiceover_follows_the_worktrees(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    window.start_voiceover();
    window.expect_spoken_rows("worktree");
}

#[gpui_kit::test]
fn voiceover_follows_the_operations(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::open(&test, Page::Changes, cx);
    window.press("backspace down backspace cmd-5");
    window.start_voiceover();
    window.expect_spoken_rows("operation");
}
