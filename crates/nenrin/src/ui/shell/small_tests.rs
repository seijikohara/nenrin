//! The smallest window with the largest text.

use gpui_kit::{
    Action, ScrollDelta, TestAppContext, component::WindowExt as _, point, px,
    test::TestWindowExt as _,
};
use nenrin_git::{MergeMode, Operation, testing::TestRepository};

use crate::{
    actions::{
        About, AddWorktree, CloneRepository, CreateBranch, CreateTag, ManageRemotes, Merge, Rebase,
        SaveStash, ShowCommands, ShowSettings, SwitchBranch,
    },
    model::{Destination, Page},
    ui::dialogs::testing::TestWindow,
};

/// A branch whose name is longer than the title bar.
const BRANCH: &str = "release/2026.12-tide-tables-for-all-northern-harbors-and-lighthouses";
/// The number of lines in the long file.
const LINES: usize = 40;
/// More than the width of the window.
const SCROLLED: f32 = 2_000.;

/// Creates a repository in which every page has content, and every button of the title bar
/// has a number.
fn repository() -> TestRepository {
    let test = TestRepository::new();
    let lines = |first: &str| format!("{first}\n{}", "a line of the file\n".repeat(LINES));
    test.commit_file("src/tide.rs", &lines("one"), "Add the file");
    test.git(&["switch", "--quiet", "--create", BRANCH]);
    test.commit_file("src/other.rs", "one\n", "Add a commit of the server");
    test.add_origin();
    test.git(&["push", "--quiet", "--set-upstream", "origin", BRANCH]);
    test.git(&["reset", "--quiet", "--hard", "HEAD~1"]);
    test.commit_file("src/moon.rs", "one\n", "Add a commit of this Mac");
    test.write("src/moon.rs", "stashed\n");
    test.git(&[
        "stash",
        "push",
        "--quiet",
        "-m",
        "A long text of a stash that does not fit",
    ]);
    let folder = test.beside("a-worktree-with-a-long-name-that-does-not-fit");
    test.git(&[
        "worktree",
        "add",
        "--quiet",
        "--detach",
        &folder.to_string_lossy(),
    ]);
    test.write("src/tide.rs", lines("two"));
    test
}

fn conflict() -> TestRepository {
    let test = TestRepository::new();
    test.commit_file("src/tide.rs", "one\n", "Start");
    test.git(&["switch", "--quiet", "--create", BRANCH]);
    test.commit_file("src/tide.rs", "two\n", "Change the file");
    test.git(&["switch", "--quiet", "main"]);
    test.commit_file("src/tide.rs", "three\n", "Change the file differently");
    let merge = Operation::Merge {
        source: BRANCH.to_owned(),
        mode: MergeMode::Automatic,
        head: test.repository().head().unwrap(),
    };
    test.perform_unrecorded(&merge);
    test
}

fn show(window: &mut TestWindow, destination: Destination) {
    let shell = window.shell.clone();
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.show(&destination, window, cx));
    });
}

#[gpui_kit::test]
fn every_control_of_a_page_stays_in_the_window(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::new(test.repository(), cx);
    window.shrink();
    for (name, destination) in [
        ("changes", Destination::Page(Page::Changes)),
        ("history", Destination::Page(Page::History)),
        ("worktrees", Destination::Page(Page::Worktrees)),
        ("stashes", Destination::Page(Page::Stashes)),
        ("undo", Destination::Page(Page::Undo)),
        (
            "file history",
            Destination::FileHistory("src/tide.rs".into()),
        ),
        ("blame", Destination::Blame("src/tide.rs".into(), None)),
    ] {
        show(&mut window, destination);
        // The first line of the blame shows the details of its commit.
        window.press("down");
        assert_eq!(window.unreachable(), [""; 0], "{name}");
    }
}

#[gpui_kit::test]
fn every_control_of_a_conflict_stays_in_the_window(cx: &mut TestAppContext) {
    let test = conflict();
    let mut window = TestWindow::new(test.repository(), cx);
    window.shrink();
    assert_eq!(window.unreachable(), [""; 0]);
    // The row of a conflict is wider than the page, so the user scrolls to its last button.
    window.update(|window, cx| {
        let distance = ScrollDelta::Pixels(point(px(-SCROLLED), px(0.)));
        window.scroll("places", distance, cx);
    });
    window.click("Accept Both");
    assert!(window.is_enabled("Mark as resolved"));
    window.click("Edit result");
    assert_eq!(window.unreachable(), [""; 0]);
}

#[gpui_kit::test]
fn every_control_of_a_dialog_stays_in_the_window(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::new(test.repository(), cx);
    window.shrink();
    let actions: [(&str, &dyn Action); 12] = [
        ("settings", &ShowSettings),
        ("about", &About),
        ("clone", &CloneRepository),
        ("branch", &CreateBranch),
        ("tag", &CreateTag),
        ("merge", &Merge),
        ("rebase", &Rebase),
        ("remotes", &ManageRemotes),
        ("worktree", &AddWorktree),
        ("stash", &SaveStash),
        ("commands", &ShowCommands),
        ("branches", &SwitchBranch),
    ];
    for (name, action) in actions {
        window.update(|window, cx| window.dispatch_action(action.boxed_clone(), cx));
        let is_open =
            |window: &mut TestWindow| window.update(|window, cx| window.has_active_dialog(cx));
        assert!(is_open(&mut window), "{name}");
        assert_eq!(window.unreachable(), [""; 0], "{name}");
        window.press("escape");
        assert!(!is_open(&mut window), "{name}");
    }
}
