//! The smallest window with the largest text.

use gpui_kit::{
    Action, Pixels, Point, ScrollDelta, TestAppContext, component::WindowExt as _, point, px,
    test::TestWindowExt as _,
};
use nenrin_git::{MergeMode, Operation, testing::TestRepository};

use super::SIDEBAR_WIDTHS;
use crate::{
    MIN_WINDOW_SIZE,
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

/// Shows every page, and checks its controls.
fn check_pages(window: &mut TestWindow) {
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
        show(window, destination);
        // The first line of the blame shows the details of its commit.
        window.press("down");
        assert_eq!(window.unreachable(), [""; 0], "{name}");
    }
}

/// Returns the position of the edge between the sidebar and the page.
fn sidebar_edge(window: &mut TestWindow) -> Point<Pixels> {
    window.update(|window, _| {
        let edges = window.find_all(("resizable-handle", 0_usize)).into_iter();
        // The other edges are in the page.
        let edges = edges.map(|edge| edge.bounds().center());
        edges.min_by_key(|position| position.x).unwrap()
    })
}

/// Uses the smallest size of the window, and drags the edge of the sidebar to its largest width.
fn widen_sidebar(window: &mut TestWindow) {
    window.cx.simulate_resize(MIN_WINDOW_SIZE);
    let from = sidebar_edge(window);
    let to = point(px(SIDEBAR_WIDTHS.1), from.y);
    window.update(|window, cx| window.drag(from, to, cx));
    assert!(sidebar_edge(window).x > from.x);
}

#[gpui_kit::test]
fn every_control_of_a_page_stays_in_the_window(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::new(test.repository(), cx);
    window.shrink();
    check_pages(&mut window);
}

#[gpui_kit::test]
fn a_wide_sidebar_leaves_space_for_the_page(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::new(test.repository(), cx);
    widen_sidebar(&mut window);
    check_pages(&mut window);
    // The text becomes larger beside the wide sidebar.
    window.shrink();
    check_pages(&mut window);

    let test = conflict();
    let mut window = TestWindow::new(test.repository(), cx);
    widen_sidebar(&mut window);
    assert_eq!(window.unreachable(), [""; 0]);
    window.shrink();
    assert_eq!(window.unreachable(), [""; 0]);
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
