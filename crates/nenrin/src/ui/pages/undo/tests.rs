use std::{fs, os::unix::fs::PermissionsExt as _, thread, time::Duration};

use gpui_kit::{MouseButton, TestAppContext, test::TestWindowExt as _};
use nenrin_git::{Control, Operation, ResetMode, testing::TestRepository};

use super::*;
use crate::{
    model::Page,
    ui::pages::harness::{TestWindow, click},
};

/// Creates a repository with three operations.
fn operations() -> TestRepository {
    let test = TestRepository::new();
    test.commit_file("a.txt", "one\n", "Add a file");
    for name in ["first", "second", "third"] {
        create_branch(&test, name);
    }
    test
}

fn create_branch(test: &TestRepository, name: &str) {
    let operation = Operation::CreateBranch {
        name: name.to_owned(),
        start: "HEAD".to_owned(),
        switches: false,
    };
    test.repository()
        .perform(&operation, &Control::default())
        .result
        .unwrap();
}

fn branches(window: &mut TestWindow<'_>) -> Vec<String> {
    let snapshot = window.snapshot();
    let branches = snapshot.refs.branches.iter();
    let mut names: Vec<_> = branches.map(|branch| branch.name.clone()).collect();
    names.sort();
    names
}

fn entry(id: u64, is_undone: bool, obstacle: Option<&str>) -> JournalEntry {
    JournalEntry {
        id,
        title: format!("Operation {id}"),
        commands: Vec::new(),
        performed_at: 0,
        is_undone,
        is_unfinished: false,
        obstacle: obstacle.map(str::to_owned),
    }
}

fn steps(entries: &[JournalEntry]) -> Vec<Option<Step>> {
    (0..entries.len())
        .map(|index| step(entries, index))
        .collect()
}

#[test]
fn a_row_has_the_command_for_its_position() {
    let entries = [
        entry(5, true, None),
        entry(4, true, None),
        entry(3, false, None),
        entry(2, false, None),
        entry(1, false, None),
    ];
    assert_eq!(
        steps(&entries),
        [
            None,
            Some(Step::Redo),
            Some(Step::Undo),
            Some(Step::UndoUntil(2)),
            Some(Step::UndoUntil(3)),
        ]
    );
}

#[test]
fn an_obstacle_blocks_the_older_operations() {
    let entries = [
        entry(4, true, Some("old")),
        entry(3, false, None),
        entry(2, false, Some("old")),
        entry(1, false, None),
    ];
    assert_eq!(steps(&entries), [None, Some(Step::Undo), None, None]);
    assert_eq!(steps(&[]), []);
}

#[test]
fn an_unfinished_operation_needs_a_question_first() {
    let unfinished = |obstacle| JournalEntry {
        is_unfinished: true,
        ..entry(2, false, obstacle)
    };
    let older = entry(1, false, None);
    let restore = [Some(Step::Restore), None];
    assert_eq!(steps(&[unfinished(None), older.clone()]), restore);
    // A series of undos ends before the unfinished operation.
    assert_eq!(
        steps(&[
            entry(4, false, None),
            entry(3, false, None),
            unfinished(None),
            older.clone(),
        ]),
        [Some(Step::Undo), Some(Step::UndoUntil(2)), None, None]
    );
    assert_eq!(
        steps(&[unfinished(Some("Git still runs")), older]),
        [None, None]
    );
}

#[gpui_kit::test]
fn an_unfinished_operation_has_its_own_command(cx: &mut TestAppContext) {
    let test = operations();
    test.git(&["switch", "--quiet", "--create", "other"]);
    test.commit_file("a.txt", "two\n", "Change the file");
    test.git(&["switch", "--quiet", "main"]);
    test.perform_unrecorded(&Operation::SwitchBranch {
        name: "other".to_owned(),
    });
    let mut window = TestWindow::open(&test, Page::Undo, cx);
    assert_eq!(
        window.rows("operation")[0],
        "Switch to other, now, unfinished"
    );
    window.click_in("operation", 0, "step");
    assert_eq!(test.read("a.txt").as_deref(), Some("two\n"));
    window.press("escape");
    window.press("enter");
    assert_eq!(test.read("a.txt").as_deref(), Some("two\n"));
    window.press("enter");
    assert_eq!(test.read("a.txt").as_deref(), Some("one\n"));
    assert_eq!(
        window.rows("operation")[0],
        "Switch to other, now, undone, unfinished"
    );
}

#[gpui_kit::test]
fn a_row_explains_why_a_restore_is_not_possible(cx: &mut TestAppContext) {
    let test = operations();
    test.commit_file("a.txt", "two\n", "Change the file");
    test.git(&["switch", "--quiet", "--create", "other"]);
    test.perform_unrecorded(&Operation::Reset {
        target: "HEAD~1".to_owned(),
        mode: ResetMode::Mixed,
        head: test.repository().head().unwrap(),
        without_undo: false,
    });
    test.git(&["switch", "--quiet", "--force", "main"]);
    let mut window = TestWindow::open(&test, Page::Undo, cx);
    assert_eq!(
        window.rows("operation")[0],
        "Reset to HEAD~1, now, unfinished, The current commit is not the result of the operation, \
         and Nenrin recorded no files. Find the previous commit with `git reflog`"
    );
    window.press("enter");
    assert_eq!(test.read("a.txt").as_deref(), Some("two\n"));
    assert_eq!(test.git(&["branch", "--show-current"]).trim(), "main");
}

#[gpui_kit::test]
fn the_buttons_undo_and_redo(cx: &mut TestAppContext) {
    let test = operations();
    let mut window = TestWindow::open(&test, Page::Undo, cx);
    assert_eq!(
        window.rows("operation"),
        [
            "Create the branch third, now",
            "Create the branch second, now",
            "Create the branch first, now",
        ]
    );
    window.click_in("operation", 0, "step");
    assert_eq!(branches(&mut window), ["first", "main", "second"]);
    assert_eq!(
        window.rows("operation")[0],
        "Create the branch third, now, undone"
    );
    window.click_in("operation", 0, "step");
    assert_eq!(branches(&mut window), ["first", "main", "second", "third"]);
}

#[gpui_kit::test]
fn the_keyboard_undoes_until_a_row(cx: &mut TestAppContext) {
    let test = operations();
    let mut window = TestWindow::open(&test, Page::Undo, cx);
    window.press("down enter");
    assert_eq!(branches(&mut window), ["first", "main"]);
    let undone: Vec<_> = window
        .snapshot()
        .journal
        .iter()
        .map(|entry| entry.is_undone)
        .collect();
    assert_eq!(undone, [true, true, false]);
    assert!(window.has("notification"));
}

#[gpui_kit::test]
fn a_row_reverses_only_the_operations_in_the_window(cx: &mut TestAppContext) {
    let test = operations();
    let mut window = TestWindow::open(&test, Page::Undo, cx);
    window.press("down");
    // A second window creates another branch.
    create_branch(&test, "unknown");
    window.press("enter");
    let all = ["first", "main", "second", "third", "unknown"];
    assert_eq!(branches(&mut window), all);
    assert!(window.has("notification"));
}

#[gpui_kit::test]
fn an_error_ends_the_series(cx: &mut TestAppContext) {
    let test = operations();
    // Nenrin did not make this change, so an undo would lose it.
    test.commit_file("a.txt", "two\n", "Change the file");
    test.git(&["branch", "--force", "second", "HEAD"]);
    let mut window = TestWindow::open(&test, Page::Undo, cx);
    window.press("end enter");
    assert_eq!(branches(&mut window), ["first", "main", "second"]);
    assert!(window.has("notification"));
    // The page accepts other commands again.
    window.press("home enter");
    assert_eq!(branches(&mut window), ["first", "main", "second", "third"]);
}

#[gpui_kit::test]
fn the_command_is_copyable(cx: &mut TestAppContext) {
    let test = operations();
    let mut window = TestWindow::open(&test, Page::Undo, cx);
    window.press("cmd-c");
    assert_eq!(window.copied(), "git branch third HEAD");
    window.press("down");
    window.click_in("operation", 1, "copy");
    assert_eq!(window.copied(), "git branch second HEAD");
}

#[gpui_kit::test]
fn an_interruption_blocks_all_rows(cx: &mut TestAppContext) {
    let test = operations();
    test.git(&["switch", "--quiet", "first"]);
    test.commit_file("a.txt", "two\n", "Change the file");
    test.git(&["switch", "--quiet", "main"]);
    test.commit_file("a.txt", "three\n", "Change the file differently");
    let merge = Operation::Merge {
        source: "first".to_owned(),
        mode: nenrin_git::MergeMode::Automatic,
        head: test.repository().head().unwrap(),
    };
    test.repository()
        .perform(&merge, &Control::default())
        .result
        .unwrap();
    let mut window = TestWindow::open(&test, Page::Undo, cx);
    assert!(window.has("show-changes"));
    let reason = window.read(|window, _| window.find("interruption").label().map(str::to_owned));
    assert!(reason.is_some_and(|reason| !reason.is_empty()));
    assert_eq!(window.rows("operation").len(), 4);
    window.press("enter");
    assert_eq!(branches(&mut window), ["first", "main", "second", "third"]);
    assert!(
        window
            .snapshot()
            .journal
            .iter()
            .all(|entry| !entry.is_undone)
    );
}

#[gpui_kit::test]
fn a_new_repository_has_no_operations(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    let mut window = TestWindow::open(&test, Page::Undo, cx);
    assert!(!window.has("operations"));
    window.press("enter");
    assert!(window.snapshot().journal.is_empty());
}

#[gpui_kit::test]
fn a_second_key_does_not_undo_a_new_operation(cx: &mut TestAppContext) {
    let test = operations();
    let mut window = TestWindow::open(&test, Page::Undo, cx);
    // Another app deletes the history, and then a second window creates a branch.
    fs::remove_file(test.repository().git_folder().join("nenrin/journal.json")).unwrap();
    window.press("cmd-r");
    assert!(window.snapshot().journal.is_empty());
    create_branch(&test, "fourth");
    window.press("cmd-r enter");
    let all = ["first", "fourth", "main", "second", "third"];
    assert_eq!(branches(&mut window), all);
    window.press("down enter");
    assert_eq!(branches(&mut window), ["first", "main", "second", "third"]);
}

#[gpui_kit::test]
fn a_stopped_operation_offers_an_undo(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    test.commit_file("a.txt", "one\n", "Start");
    test.git(&["switch", "--create", "feature"]);
    test.commit_file("a.txt", "two\n", "Change the file");
    test.git(&["switch", "main"]);
    let started = test.beside("started");
    let hook = test.repository().git_folder().join("hooks/post-checkout");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    let script = format!("#!/bin/sh\ntouch '{}'; sleep 60\n", started.display());
    fs::write(&hook, script).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();

    let mut window = TestWindow::open(&test, Page::Undo, cx);
    let model = window.model();
    let activity = window.read(|_, cx| {
        model.update(cx, |model, cx| {
            let name = "feature".to_owned();
            model.perform(Operation::SwitchBranch { name }, cx);
            model.activities()[0].clone()
        })
    });
    let user = thread::spawn(move || {
        while !started.exists() {
            thread::sleep(Duration::from_millis(5));
        }
        activity.cancel();
    });
    window.settle();
    user.join().unwrap();
    fs::remove_file(hook).unwrap();
    assert_eq!(test.read("a.txt").as_deref(), Some("two\n"));
    // The message stays, because the user has to decide.
    window.settle();
    window.click("undo-operation");
    assert_eq!(test.read("a.txt").as_deref(), Some("one\n"));
    assert_eq!(window.rows("operation"), ["Switch to feature, now, undone"]);
}

#[gpui_kit::test]
fn a_click_performs_only_what_the_button_says(cx: &mut TestAppContext) {
    let test = operations();
    let mut window = TestWindow::open(&test, Page::Undo, cx);
    let step = window.read(|window, _| window.within(("operation", 0_usize)).find("step").bounds());
    // Another window adds an operation, but this window does not show it yet.
    create_branch(&test, "fourth");
    let snapshot = window.read_again();
    let shell = window.shell().clone();
    window.update(|window, cx| {
        let (page, model) = (shell.read(cx).undo_history(), shell.read(cx).model());
        let model = model.unwrap().clone();
        model.update(cx, |model, _| model.set_snapshot(snapshot));
        page.update(cx, |page, cx| page.update_entries(cx));
        click(step.center(), MouseButton::Left, window, cx);
    });
    // The button "Undo" would reverse two operations now.
    assert_eq!(
        branches(&mut window),
        ["first", "fourth", "main", "second", "third"]
    );
}
