use std::{fs, path::Path};

use gpui_kit::{
    MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, TestAppContext,
    test::TestWindowExt as _,
};
use nenrin_git::testing::TestRepository;

use super::*;
use crate::{
    model::Page,
    ui::{
        Shell,
        pages::harness::{TestWindow, click},
    },
};

/// Creates a repository with a remote and three other worktrees: the branch
/// `done` is in the default branch, `idea` has its own commit, and `new` has no
/// commits.
fn worktrees() -> TestRepository {
    let test = TestRepository::new();
    test.commit_file("a.txt", "one\n", "Add a file");
    for branch in ["done", "idea"] {
        test.git(&["switch", "--quiet", "--create", branch, "main"]);
        test.commit_file(&format!("{branch}.txt"), "one\n", &format!("Add {branch}"));
    }
    test.git(&["switch", "--quiet", "main"]);
    test.git(&["merge", "--quiet", "--no-ff", "--no-edit", "done"]);
    test.add_origin();
    test.git(&["push", "--quiet", "origin", "main"]);
    test.git(&["remote", "set-head", "origin", "main"]);
    test.git(&["branch", "new", "main"]);
    for branch in ["done", "idea", "new"] {
        add(&test, branch, branch);
    }
    test
}

fn add(test: &TestRepository, name: &str, branch: &str) {
    let path = folder(test, name).display().to_string();
    test.git(&["worktree", "add", "--quiet", &path, branch]);
}

fn folder(test: &TestRepository, name: &str) -> PathBuf {
    test.beside(&format!("project-{name}"))
}

/// Returns the row of a worktree.
fn row(window: &mut TestWindow<'_>, name: &str) -> usize {
    let rows = window.rows("worktree");
    rows.iter()
        .position(|row| row.starts_with(&format!("project-{name},")))
        .unwrap()
}

fn select(window: &mut TestWindow<'_>, name: &str) -> usize {
    let index = row(window, name);
    window.update(|window, cx| {
        window.click(("worktree", index), cx);
    });
    index
}

#[gpui_kit::test]
fn the_rows_show_the_state(cx: &mut TestAppContext) {
    let test = worktrees();
    fs::write(folder(&test, "idea").join("b.txt"), "two\n").unwrap();
    test.git(&["worktree", "lock", "--reason=A disk", "../project-new"]);
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    let mut rows = window.rows("worktree");
    rows.sort();
    assert_eq!(
        rows,
        [
            "project, main, No changes",
            "project-done, done, No changes, All changes are in origin/main",
            "project-idea, idea, 1 changed file",
            "project-new, new, Locked: A disk, No changes, No commits of its own",
        ]
    );
}

#[gpui_kit::test]
fn a_fast_forward_finishes_a_worktree(cx: &mut TestAppContext) {
    let test = worktrees();
    let fast = folder(&test, "new");
    test.git_in(
        &fast,
        &["commit", "--quiet", "--allow-empty", "--message=Fast"],
    );
    test.git(&["merge", "--quiet", "--ff-only", "new"]);
    test.git(&["push", "--quiet", "origin", "main"]);
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    let index = row(&mut window, "new");
    assert_eq!(
        window.rows("worktree")[index],
        "project-new, new, No changes, All changes are in origin/main"
    );
    window.click("remove-finished");
    window.click("perform");
    assert!(!fast.exists());
    assert!(!folder(&test, "done").exists());
    assert!(folder(&test, "idea").exists());
}

#[gpui_kit::test]
fn the_list_has_two_orders(cx: &mut TestAppContext) {
    let test = worktrees();
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    let names = |window: &mut TestWindow<'_>| {
        let rows = window.rows("worktree").into_iter();
        rows.map(|row| row.split(',').next().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names(&mut window),
        ["project", "project-new", "project-idea", "project-done"]
    );
    window.click("By name");
    assert_eq!(
        names(&mut window),
        ["project", "project-done", "project-idea", "project-new"]
    );
    let is_selected =
        |window: &mut TestWindow<'_>, id| window.read(|window, _| window.find(id).checked());
    assert_eq!(is_selected(&mut window, "By name"), Some(true));
    assert_eq!(is_selected(&mut window, "Newest first"), Some(false));
}

#[gpui_kit::test]
fn the_selection_stays_with_its_worktree(cx: &mut TestAppContext) {
    let test = worktrees();
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    select(&mut window, "idea");
    let selected = |window: &mut TestWindow<'_>| {
        let rows = window.rows("worktree");
        let mut selected = rows.into_iter().enumerate().filter(|(index, _)| {
            window.read(|window, _| window.find(("worktree", *index)).selected()) == Some(true)
        });
        selected.next().map(|(_, row)| row)
    };
    // Another app adds and removes worktrees.
    test.git(&["branch", "other"]);
    add(&test, "other", "other");
    test.git(&["worktree", "remove", "../project-new"]);
    window.press("cmd-r");
    assert!(selected(&mut window).unwrap().starts_with("project-idea,"));

    // The selected worktree disappears, and the keys have no target.
    test.git(&["worktree", "remove", "../project-idea"]);
    window.press("cmd-r");
    assert_eq!(selected(&mut window), None);
    window.press("backspace enter cmd-c");
    assert_eq!(window.rows("worktree").len(), 3);
    assert_eq!(window.copied(), "");
    window.press("down");
    assert!(selected(&mut window).is_some());
}

#[gpui_kit::test]
fn the_selection_survives_an_error(cx: &mut TestAppContext) {
    let test = worktrees();
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    let index = select(&mut window, "idea");
    let shell = window.shell().clone();
    window.update(|window, cx| {
        let page = shell.read(cx).worktrees();
        page.update(cx, |page, cx| {
            page.install(Err(Error::Canceled), window, cx);
        });
    });
    assert!(window.rows("worktree").is_empty());
    window.press("cmd-r");
    let is_selected = window.read(|window, _| window.find(("worktree", index)).selected());
    assert_eq!(is_selected, Some(true));
}

#[gpui_kit::test]
fn a_worktree_opens_in_the_window(cx: &mut TestAppContext) {
    let test = worktrees();
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    let index = select(&mut window, "idea");
    window.click_in("worktree", index, "open");
    let root = |window: &mut TestWindow<'_>| {
        let model = window.model();
        window.read(|_, cx| model.read(cx).repository().root().to_owned())
    };
    assert_eq!(root(&mut window), folder(&test, "idea"));
}

#[gpui_kit::test]
fn a_clean_worktree_disappears_without_a_question(cx: &mut TestAppContext) {
    let test = worktrees();
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    select(&mut window, "done");
    window.press("backspace");
    assert!(!folder(&test, "done").exists());
    assert_eq!(window.rows("worktree").len(), 3);
    // The branch stays.
    test.tip("done");
}

#[gpui_kit::test]
fn a_question_protects_changes(cx: &mut TestAppContext) {
    let test = worktrees();
    let changed = folder(&test, "idea").join("b.txt");
    fs::write(&changed, "two\n").unwrap();
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    let index = select(&mut window, "idea");
    window.click_in("worktree", index, "remove");
    assert!(changed.exists());
    window.click("cancel");
    assert!(changed.exists());
    window.click_in("worktree", index, "remove");
    window.click("perform");
    assert!(!folder(&test, "idea").exists());
}

#[gpui_kit::test]
fn a_question_protects_files_that_git_ignores(cx: &mut TestAppContext) {
    let test = worktrees();
    fs::write(
        test.repository().git_folder().join("info/exclude"),
        "*.local\n",
    )
    .unwrap();
    let ignored = folder(&test, "done").join("settings.local");
    fs::write(&ignored, "one\n").unwrap();
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    select(&mut window, "done");
    window.press("backspace");
    assert!(ignored.exists());
    assert!(window.has("perform"));
    // The first focus is on Cancel.
    window.press("enter");
    assert!(!window.has("perform"));
    assert!(ignored.exists());
    window.press("backspace");
    window.click("perform");
    assert!(!folder(&test, "done").exists());
}

#[gpui_kit::test]
fn a_question_protects_changes_that_the_list_does_not_show(cx: &mut TestAppContext) {
    let test = worktrees();
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    select(&mut window, "idea");
    let changed = folder(&test, "idea").join("b.txt");
    fs::write(&changed, "two\n").unwrap();
    window.press("backspace");
    assert!(changed.exists());
    assert!(window.has("perform"));
}

#[gpui_kit::test]
fn a_question_protects_commits_without_a_branch(cx: &mut TestAppContext) {
    let test = worktrees();
    let idea = folder(&test, "idea");
    test.git_in(&idea, &["switch", "--quiet", "--detach"]);
    test.git_in(
        &idea,
        &["commit", "--quiet", "--allow-empty", "--message=More"],
    );
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    select(&mut window, "idea");
    window.press("backspace");
    assert!(idea.exists());
    assert!(window.has("perform"));
}

#[gpui_kit::test]
fn the_open_and_the_main_worktree_stay(cx: &mut TestAppContext) {
    let test = worktrees();
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    window.press("home backspace");
    assert!(!window.has("perform"));
    assert_eq!(window.rows("worktree").len(), 4);
}

#[gpui_kit::test]
fn the_finished_worktrees_disappear_together(cx: &mut TestAppContext) {
    let test = worktrees();
    test.git(&["branch", "also-done", "done"]);
    add(&test, "also-done", "also-done");
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    window.click("remove-finished");
    assert!(folder(&test, "done").exists());
    window.click("perform");
    let exists = |name: &str| folder(&test, name).exists();
    assert!(!exists("done") && !exists("also-done"));
    // A new branch without commits is not finished.
    assert!(exists("idea") && exists("new"));
    assert!(!window.has("remove-finished"));
}

#[gpui_kit::test]
fn an_error_ends_the_removal(cx: &mut TestAppContext) {
    let test = worktrees();
    test.git(&["branch", "also-done", "done"]);
    add(&test, "also-done", "also-done");
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    window.click("remove-finished");
    // Both worktrees have changes that the dialog does not know.
    for name in ["done", "also-done"] {
        fs::write(folder(&test, name).join("b.txt"), "two\n").unwrap();
    }
    window.click("perform");
    assert!(folder(&test, "done").exists() && folder(&test, "also-done").exists());
    assert!(window.has("notification"));
}

/// Moves the folders of two worktrees away, as if their disk were not connected.
fn worktrees_without_a_disk() -> TestRepository {
    let test = worktrees();
    for name in ["done", "idea"] {
        fs::rename(folder(&test, name), test.beside(name)).unwrap();
    }
    test
}

#[gpui_kit::test]
fn the_button_forgets_all_missing_folders_after_a_question(cx: &mut TestAppContext) {
    let test = worktrees_without_a_disk();
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    let index = row(&mut window, "idea");
    assert!(window.rows("worktree")[index].ends_with("The folder is missing"));
    window.click_in("worktree", index, "remove");
    // The first focus is on Cancel.
    window.press("enter");
    assert_eq!(window.rows("worktree").len(), 4);
    window.click_in("worktree", index, "remove");
    window.click("perform");
    assert_eq!(window.rows("worktree").len(), 2);
}

#[gpui_kit::test]
fn the_delete_key_forgets_only_the_selected_folder(cx: &mut TestAppContext) {
    let test = worktrees_without_a_disk();
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    select(&mut window, "idea");
    window.press("backspace");
    window.press("enter");
    assert_eq!(window.rows("worktree").len(), 4);
    window.press("backspace");
    window.click("perform");
    assert_eq!(window.rows("worktree").len(), 3);
    // The other worktree works again after its disk returns.
    fs::rename(test.beside("done"), folder(&test, "done")).unwrap();
    test.git_in(&folder(&test, "done"), &["status"]);
}

#[gpui_kit::test]
fn a_folder_that_returns_during_the_question_stays(cx: &mut TestAppContext) {
    let test = worktrees_without_a_disk();
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    select(&mut window, "idea");
    window.press("backspace");
    fs::rename(test.beside("idea"), folder(&test, "idea")).unwrap();
    window.click("perform");
    assert!(folder(&test, "idea").exists());
    assert!(window.has("notification"));
    assert_eq!(window.rows("worktree").len(), 4);
}

#[gpui_kit::test]
fn the_dialog_adds_a_branch_and_a_folder(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    test.commit_file("a.txt", "one\n", "Add a file");
    // The proposed folder must be new.
    fs::create_dir(folder(&test, "login")).unwrap();
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    window.click("add-first");
    window.update(|window, cx| window.input("feat/login", cx));
    window.click("perform");
    let is_worktree = |path: &Path| path.join(".git").is_file();
    assert!(is_worktree(&folder(&test, "login-2")));
    assert_eq!(window.rows("worktree").len(), 2);
    assert_eq!(test.tip("feat/login"), test.tip("main"));
}

#[gpui_kit::test]
fn a_name_with_a_mistake_adds_nothing(cx: &mut TestAppContext) {
    let test = worktrees();
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    window.press("cmd-r");
    window.click("new-worktree");
    window.update(|window, cx| window.input("idea", cx));
    window.press("enter");
    assert!(window.has("perform"));
    assert_eq!(window.snapshot().worktrees.len(), 4);
}

#[gpui_kit::test]
fn a_click_reaches_the_worktree_that_the_user_sees(cx: &mut TestAppContext) {
    let test = worktrees();
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    let set_order = |order: Order| {
        move |cx: &mut App, shell: &Entity<Shell>| {
            let page = shell.read(cx).worktrees();
            page.update(cx, |page, cx| page.set_order(order, cx));
        }
    };
    let index = row(&mut window, "done");
    window.click_before_drawing(
        ("worktree", index),
        MouseButton::Right,
        set_order(Order::Name),
    );
    window.press("escape");
    let index = row(&mut window, "done");
    let selected = window.read(|window, _| window.find(("worktree", index)).selected());
    assert_eq!(selected, Some(true));

    // The selected row shows its buttons.
    let position = window.read(|window, _| {
        let row = window.within(("worktree", index));
        row.find("remove").bounds().center()
    });
    let shell = window.shell().clone();
    window.update(|window, cx| {
        set_order(Order::LatestCommit)(cx, &shell);
        click(position, MouseButton::Left, window, cx);
    });
    assert!(!folder(&test, "done").exists());
    assert!(folder(&test, "idea").exists() && folder(&test, "new").exists());
}

#[gpui_kit::test]
fn a_release_does_not_click_another_worktree(cx: &mut TestAppContext) {
    let test = worktrees();
    let mut window = TestWindow::open(&test, Page::Worktrees, cx);
    window.click("By name");
    let is_selected = |window: &mut TestWindow<'_>, name: &str| {
        let index = row(window, name);
        window.read(|window, _| window.find(("worktree", index)).selected()) == Some(true)
    };
    select(&mut window, "idea");
    let index = row(&mut window, "done");
    let position = window.read(|window, _| window.find(("worktree", index)).bounds().center());
    window.update(|window, cx| {
        let press = MouseDownEvent {
            position,
            click_count: 1,
            ..MouseDownEvent::default()
        };
        window.dispatch_event(PlatformInput::MouseDown(press), cx);
    });
    // Another worktree moves to the place of the press.
    let page = window.shell().clone();
    window.update(|_, cx| {
        let page = page.read(cx).worktrees();
        page.update(cx, |page, cx| page.set_order(Order::LatestCommit, cx));
    });
    assert_ne!(row(&mut window, "done"), index);
    window.update(|window, cx| {
        let release = MouseUpEvent {
            position,
            click_count: 1,
            ..MouseUpEvent::default()
        };
        window.dispatch_event(PlatformInput::MouseUp(release), cx);
    });
    assert!(is_selected(&mut window, "idea"));
}
