//! The texts that VoiceOver reads, and the row that it follows while the keyboard focus stays
//! on a list.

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

    /// Checks that the window gives texts to VoiceOver.
    fn expect_texts(&mut self, texts: &[&str]) {
        let accessible = self.accessible_texts();
        for text in texts {
            assert!(
                accessible.iter().any(|accessible| accessible == text),
                "VoiceOver does not read {text:?}: {accessible:#?}"
            );
        }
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

#[gpui_kit::test]
fn voiceover_reads_the_texts_of_the_pages(cx: &mut TestAppContext) {
    let test = repository();
    test.write("b.txt", "two\n");
    test.git(&["mv", "b.txt", "c.txt"]);
    test.commit("Rename");
    test.git(&["branch", "next"]);
    test.write("a.txt", "six\n");
    let mut window = TestWindow::open(&test, Page::Changes, cx);
    window.start_voiceover();
    window.press("home down");
    window.expect_texts(&[
        "Test Author <author@example.com>",
        "1 added",
        "1 removed",
        "The Git command of each operation appears here",
    ]);
    window.press("cmd-2");
    // The list shows the names of the commit in less space than the details.
    window.expect_texts(&[
        "current branch main, +1",
        "branch next",
        "author@example.com",
        "2 files changed",
        "c.txt, Renamed, from b.txt, 0 added, 0 removed",
    ]);
    window.press("cmd-3");
    // The date and the folder follow.
    let description = "In this window, Rename, ";
    let texts = window.accessible_texts();
    assert!(
        texts.iter().any(|text| text.starts_with(description)),
        "{texts:#?}"
    );
    window.press("cmd-5");
    window.expect_texts(&["There are no operations"]);
}

#[gpui_kit::test]
fn voiceover_reads_whether_a_section_is_open(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::open(&test, Page::Changes, cx);
    window.start_voiceover();
    let states = |window: &mut TestWindow| {
        let mut texts = window.accessible_texts();
        texts.retain(|text| ["Expanded", "Collapsed"].contains(&text.as_str()));
        texts
    };
    // The worktrees are the first section, and the branches are the second one.
    assert_eq!(states(&mut window), ["Expanded", "Expanded"]);
    window.update(|window, cx| window.click(("row", 0_usize), cx));
    assert_eq!(states(&mut window), ["Collapsed", "Expanded"]);
}

#[gpui_kit::test]
fn voiceover_reads_the_rows_of_the_command_palette(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::open(&test, Page::Changes, cx);
    window.start_voiceover();
    window.press("cmd-k");
    // The first row also names the group.
    window.expect_texts(&["Repository, Undo operation, ⌘Z", "Redo operation, ⇧⌘Z"]);
    window.update(|window, cx| window.input("no such command", cx));
    window.expect_texts(&["Nothing matches the search"]);
}

#[gpui_kit::test]
fn voiceover_reads_the_dialogs_and_the_messages(cx: &mut TestAppContext) {
    let test = repository();
    test.write("c.txt", "six\n");
    let mut window = TestWindow::open(&test, Page::Changes, cx);
    window.start_voiceover();
    window.press("shift-cmd-m");
    window.expect_texts(&["Result", "Keeps the branch visible in the history."]);
    window.press("escape cmd-,");
    window.expect_texts(&["16 px"]);
    window.press("escape shift-cmd-s");
    window.expect_texts(&["Git does not track 1 file."]);
    window.press("enter");
    let commit = test.git(&["log", "-1", "--format=%h %s"]);
    let message = format!(
        "Saved working directory and index state WIP on main: {}",
        commit.trim()
    );
    window.expect_texts(&["Stash the changes", &message]);
}
