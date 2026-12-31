use std::{cell::Cell, rc::Rc};

use gpui_kit::{ClipboardItem, TestAppContext};
use nenrin_git::{Control, Operation, testing::TestRepository};

use crate::{model::RepositoryEvent, ui::dialogs::testing::TestWindow};

/// Creates a repository with three changed files.
fn repository() -> TestRepository {
    let test = TestRepository::new();
    for name in ["a.txt", "b.txt", "c.txt"] {
        test.write(name, "one\n");
    }
    test.git(&["add", "."]);
    test.commit("Start");
    for name in ["a.txt", "b.txt", "c.txt"] {
        test.write(name, "two\n");
    }
    test
}

fn perform(test: &TestRepository, operation: Operation) {
    let execution = test.repository().perform(&operation, &Control::default());
    execution.result.unwrap();
}

fn undone(test: &TestRepository) -> usize {
    let journal = test.repository().journal().unwrap();
    journal.iter().filter(|entry| entry.is_undone).count()
}

fn subjects(test: &TestRepository) -> String {
    let log = test.git(&["log", "--format=%s"]);
    log.lines().collect::<Vec<_>>().join(", ")
}

fn message(window: &mut TestWindow) -> String {
    window.click("Commit message");
    window.press("cmd-a");
    window
        .cx
        .write_to_clipboard(ClipboardItem::new_string(String::new()));
    window.press("cmd-c");
    window.press("right");
    let item = window.cx.read_from_clipboard();
    item.and_then(|item| item.text()).unwrap_or_default()
}

#[gpui_kit::test]
fn a_held_undo_reverses_one_operation(cx: &mut TestAppContext) {
    let test = repository();
    for name in ["first", "second", "third"] {
        perform(
            &test,
            Operation::CreateBranch {
                name: name.to_owned(),
                start: "HEAD".to_owned(),
                switches: false,
            },
        );
    }
    let mut window = TestWindow::new(test.repository(), cx);
    window.hold("cmd-z");
    assert_eq!(undone(&test), 1);
    // The field has no step of its own, so the keys belong to the window.
    window.click("Commit message");
    window.hold("cmd-z");
    assert_eq!(undone(&test), 2);
    window.hold("shift-cmd-z");
    assert_eq!(undone(&test), 1);
    window.press("cmd-1");
    window.press("cmd-z");
    window.hold("shift-cmd-z");
    assert_eq!(undone(&test), 1);
}

#[gpui_kit::test]
fn a_held_command_creates_one_commit(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::new(test.repository(), cx);
    window.write_to("Commit message", "A draft");
    window.click("Amend");
    window.write_to("Commit message", "Start again");
    // The field shows the draft again after the commit.
    window.hold("cmd-enter");
    assert_eq!(subjects(&test), "Start again");
}

#[gpui_kit::test]
fn a_held_command_starts_one_transfer(cx: &mut TestAppContext) {
    let test = repository();
    test.add_origin();
    test.git(&["push", "--quiet", "--set-upstream", "origin", "main"]);
    let mut window = TestWindow::new(test.repository(), cx);
    let count = Rc::new(Cell::new(0));
    let model = window.model();
    let _events = window.cx.update(|_, cx| {
        let count = count.clone();
        cx.subscribe(&model, move |_, event, _| {
            if matches!(event, RepositoryEvent::Performed(_)) {
                count.set(count.get() + 1);
            }
        })
    });
    for place in ["cmd-1", "cmd-f"] {
        window.press(place);
        for keys in ["shift-cmd-f", "shift-cmd-l", "shift-cmd-p"] {
            window.hold(keys);
            assert_eq!(count.take(), 1, "{keys} after {place}");
        }
    }
}

#[gpui_kit::test]
fn a_held_key_changes_one_file(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::new(test.repository(), cx);
    window.hold("space");
    assert_eq!(
        test.git(&["diff", "--cached", "--name-only"]).trim(),
        "a.txt"
    );
    window.hold("backspace");
    assert_eq!(test.git(&["diff", "--name-only"]).trim(), "c.txt");
}

#[gpui_kit::test]
fn a_held_key_drops_one_stash(cx: &mut TestAppContext) {
    let test = repository();
    for text in ["two\n", "three\n", "four\n"] {
        test.write("a.txt", text);
        perform(
            &test,
            Operation::SaveStash {
                message: text.trim().to_owned(),
                includes_untracked: false,
            },
        );
    }
    let mut window = TestWindow::new(test.repository(), cx);
    window.press("cmd-4");
    window.hold("backspace");
    assert_eq!(window.snapshot().stashes.len(), 2);
}

#[gpui_kit::test]
fn a_held_key_answers_no_question(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::new(test.repository(), cx);
    window.press("cmd-4");
    for key in ["enter", "space"] {
        window.move_focus_to("Stash the changes…");
        window.hold(key);
        assert!(window.has("Cancel"), "{key}");
        assert!(window.snapshot().stashes.is_empty(), "{key}");
        window.press("escape");
    }
}

#[gpui_kit::test]
fn a_held_command_writes_no_text(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::new(test.repository(), cx);
    // The user can release the Command key before the letter.
    window.hold("shift-cmd-n");
    window.repeat("n");
    assert!(!window.is_enabled("Create branch"), "the name is empty");
    window.press("escape");
    window.hold("cmd-f");
    window.repeat("f");
    assert!(window.has("Modified, b.txt"), "the filter is empty");
}

#[gpui_kit::test]
fn a_held_key_repeats_in_a_text(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::new(test.repository(), cx);
    window.click("Commit message");
    window.repeat("a");
    assert_eq!(message(&mut window), "aaa");
    window.hold("enter");
    window.insert("b");
    assert_eq!(message(&mut window), "aaa\n\n\n\nb");
    window.hold("backspace");
    assert_eq!(message(&mut window), "aaa\n");
    window
        .cx
        .write_to_clipboard(ClipboardItem::new_string("x".to_owned()));
    window.hold("cmd-v");
    assert_eq!(message(&mut window), "aaa\nxxxx");
    window.hold("cmd-z");
    assert_ne!(message(&mut window), "aaa\nxxxx");
    assert_eq!(subjects(&test), "Start");
}

#[gpui_kit::test]
fn a_held_key_moves_through_a_list(cx: &mut TestAppContext) {
    let test = repository();
    let mut window = TestWindow::new(test.repository(), cx);
    let is_selected = |window: &mut TestWindow, row: &str| {
        window.find(row).and_then(|row| row.selected()) == Some(true)
    };
    for (key, row) in [
        ("down", "Modified, c.txt"),
        ("up", "Modified, a.txt"),
        ("j", "Modified, c.txt"),
        ("k", "Modified, a.txt"),
    ] {
        window.hold(key);
        assert!(is_selected(&mut window, row), "{key}");
    }
}
