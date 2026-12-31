use gpui_kit::{TestAppContext, base::Root, size, test::TestWindowExt as _};
use nenrin_git::{Control, testing::TestRepository};

use super::*;
use crate::{
    model::Page,
    settings::Values,
    ui::{
        Shell,
        pages::harness::{TestWindow, click},
    },
};

/// Creates a repository with two stashes. The newer one has an untracked file.
fn stashes() -> TestRepository {
    let test = TestRepository::new();
    test.commit_file("a.txt", "one\n", "Add a file");
    test.write("a.txt", "two\n");
    save(&test, "");
    test.write("a.txt", "three\n");
    test.write("new.txt", "new\n");
    save(&test, "Three: a test");
    test
}

fn save(test: &TestRepository, message: &str) {
    let operation = Operation::SaveStash {
        message: message.to_owned(),
        includes_untracked: true,
    };
    test.repository()
        .perform(&operation, &Control::default())
        .result
        .unwrap();
}

fn messages(window: &mut TestWindow<'_>) -> Vec<String> {
    let snapshot = window.snapshot();
    let stashes = snapshot.stashes.iter();
    stashes
        .map(|stash| describe(&stash.message).0.to_string())
        .collect()
}

#[test]
fn the_message_has_a_text_and_a_branch() {
    let described = |message| {
        let (text, branch) = describe(message);
        (text.to_string(), branch.map(|branch| branch.to_string()))
    };
    let branch = |name: &str| Some(name.to_owned());
    assert_eq!(
        described("On feat/a: Fix: b"),
        ("Fix: b".to_owned(), branch("feat/a"))
    );
    assert_eq!(
        described("WIP on main: 1a2b3c4 Subject"),
        ("Changes without a message".to_owned(), branch("main"))
    );
    assert_eq!(described("On (no branch): Test"), ("Test".to_owned(), None));
    assert_eq!(described("Other text"), ("Other text".to_owned(), None));
}

#[gpui_kit::test]
fn the_page_lists_the_stashes_and_their_files(cx: &mut TestAppContext) {
    let test = stashes();
    let mut window = TestWindow::open(&test, Page::Stashes, cx);
    let rows = window.rows("stash");
    assert_eq!(rows.len(), 2);
    assert!(rows[0].starts_with("Three: a test, ") && rows[0].ends_with("from main, 2 files"));
    assert!(rows[1].ends_with("from main, 1 file"));
    assert_eq!(
        window.rows("file"),
        [
            "a.txt, Modified, 1 added lines, 1 removed lines",
            "new.txt, Added, 1 added lines, 0 removed lines",
        ]
    );
    window.press("down");
    assert_eq!(window.rows("file").len(), 1);
}

#[gpui_kit::test]
fn the_selected_file_has_a_difference(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        Settings::temporary(Values::default(), cx);
    });
    let test = stashes();
    let model = cx.new(|cx| RepositoryModel::new(test.repository().clone(), cx));
    let mut page = None;
    cx.open_window(size(px(800.), px(600.)), |window, cx| {
        let view = cx.new(|cx| StashesPage::new(model, window, cx));
        page = Some(view.clone());
        Root::new(view, window, cx)
    });
    let page = page.unwrap();
    let mut difference = |step: isize| {
        page.update(cx, |page, cx| page.step_file(step, cx));
        cx.run_until_parked();
        page.read_with(cx, |page, cx| {
            let file = page.diff.read(cx).file()?;
            Some(file.path.display().to_string())
        })
    };
    assert_eq!(difference(0).as_deref(), Some("a.txt"));
    assert_eq!(difference(1).as_deref(), Some("new.txt"));
    assert_eq!(difference(-1).as_deref(), Some("a.txt"));
}

#[gpui_kit::test]
fn apply_keeps_the_stash(cx: &mut TestAppContext) {
    let test = stashes();
    let mut window = TestWindow::open(&test, Page::Stashes, cx);
    window.click("apply");
    assert_eq!(test.read("new.txt").as_deref(), Some("new\n"));
    assert_eq!(messages(&mut window).len(), 2);
}

#[gpui_kit::test]
fn apply_and_drop_removes_the_selected_stash(cx: &mut TestAppContext) {
    let test = stashes();
    let mut window = TestWindow::open(&test, Page::Stashes, cx);
    window.press("down");
    window.click("pop");
    assert_eq!(test.read("a.txt").as_deref(), Some("two\n"));
    assert_eq!(messages(&mut window), ["Three: a test"]);
}

#[gpui_kit::test]
fn drop_removes_the_selected_stash(cx: &mut TestAppContext) {
    let test = stashes();
    let mut window = TestWindow::open(&test, Page::Stashes, cx);
    window.click("drop");
    assert_eq!(messages(&mut window), ["Changes without a message"]);
}

#[gpui_kit::test]
fn a_dropped_stash_comes_back(cx: &mut TestAppContext) {
    let test = stashes();
    let mut window = TestWindow::open(&test, Page::Stashes, cx);
    window.press("backspace");
    assert_eq!(messages(&mut window), ["Changes without a message"]);
    // No other stash replaces the selected one.
    window.press("backspace");
    assert_eq!(messages(&mut window).len(), 1);
    window.press("down backspace");
    assert!(messages(&mut window).is_empty());
    assert!(window.has("save-first"));
    window.press("cmd-z cmd-z");
    assert_eq!(messages(&mut window).len(), 2);
}

#[gpui_kit::test]
fn a_fast_second_command_does_not_reach_another_stash(cx: &mut TestAppContext) {
    let test = stashes();
    let mut window = TestWindow::open(&test, Page::Stashes, cx);
    window.update(|window, cx| {
        window.press("backspace", cx);
        window.press("backspace", cx);
    });
    assert_eq!(messages(&mut window), ["Changes without a message"]);
}

#[gpui_kit::test]
fn a_command_changes_only_the_stash_in_the_window(cx: &mut TestAppContext) {
    let test = stashes();
    let mut window = TestWindow::open(&test, Page::Stashes, cx);
    // A second window saves a stash, so the positions of the others change.
    test.write("a.txt", "four\n");
    save(&test, "Unknown");
    window.press("backspace");
    assert_eq!(
        messages(&mut window),
        ["Unknown", "Changes without a message"]
    );
}

#[gpui_kit::test]
fn a_missing_stash_does_not_affect_the_others(cx: &mut TestAppContext) {
    let test = stashes();
    let mut window = TestWindow::open(&test, Page::Stashes, cx);
    // Another app deletes the selected stash.
    test.git(&["stash", "drop"]);
    window.press("backspace");
    assert_eq!(messages(&mut window), ["Changes without a message"]);
    assert!(window.has("notification"), "the window shows the reason");
}

#[gpui_kit::test]
fn the_dialog_saves_a_message(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    test.commit_file("a.txt", "one\n", "Add a file");
    test.write("a.txt", "two\n");
    test.write("new.txt", "new\n");
    let mut window = TestWindow::open(&test, Page::Stashes, cx);
    window.click("save-first");
    window.update(|window, cx| {
        window.input("An idea", cx);
    });
    window.click("perform");
    assert_eq!(messages(&mut window), ["An idea"]);
    // The untracked file stays without the checkbox.
    assert!(test.read("new.txt").is_some());

    window.press("shift-cmd-s");
    window.click("perform");
    assert_eq!(messages(&mut window).len(), 2);
    assert_eq!(test.read("new.txt"), None);
}

#[gpui_kit::test]
fn the_selection_stays_with_its_stash(cx: &mut TestAppContext) {
    let test = stashes();
    test.write("a.txt", "four\n");
    save(&test, "Four");
    let mut window = TestWindow::open(&test, Page::Stashes, cx);
    window.press("down");
    let selected = |window: &mut TestWindow<'_>| {
        let count = window.rows("stash").len();
        (0..count).find(|&index| {
            window.read(|window, _| window.find(("stash", index)).selected()) == Some(true)
        })
    };
    assert_eq!(selected(&mut window), Some(1));
    // Another app changes the list above the selected stash.
    test.write("a.txt", "five\n");
    save(&test, "Five");
    window.press("cmd-r");
    assert_eq!(selected(&mut window), Some(2));
    test.git(&["stash", "drop", "--quiet", "stash@{1}"]);
    window.press("cmd-r");
    assert_eq!(selected(&mut window), Some(1));

    // The selected stash disappears, and the keys have no target.
    test.git(&["stash", "drop", "--quiet", "stash@{1}"]);
    window.press("cmd-r");
    assert_eq!(selected(&mut window), None);
    assert!(!window.has("drop"));
    window.press("backspace enter cmd-c");
    assert_eq!(messages(&mut window), ["Five", "Changes without a message"]);
    assert_eq!(window.copied(), "");
    // The arrow keys continue at the same place.
    window.press("down");
    assert_eq!(selected(&mut window), Some(1));
}

#[gpui_kit::test]
fn a_second_key_does_not_delete_a_new_stash(cx: &mut TestAppContext) {
    let test = stashes();
    let mut window = TestWindow::open(&test, Page::Stashes, cx);
    window.press("backspace down backspace");
    assert!(messages(&mut window).is_empty());
    // Another app saves a stash.
    test.write("a.txt", "four\n");
    save(&test, "Four");
    window.press("cmd-r backspace enter");
    assert_eq!(messages(&mut window), ["Four"]);
    assert_eq!(test.read("a.txt").as_deref(), Some("one\n"));
    window.press("down backspace");
    assert!(messages(&mut window).is_empty());
}

#[gpui_kit::test]
fn a_click_reaches_the_stash_that_the_user_sees(cx: &mut TestAppContext) {
    let test = stashes();
    let mut window = TestWindow::open(&test, Page::Stashes, cx);
    let select_other = |cx: &mut App, shell: &Entity<Shell>| {
        let page = shell.read(cx).stashes();
        page.update(cx, |page, cx| page.step(1, cx));
    };
    window.click_before_drawing("drop", MouseButton::Left, select_other);
    assert_eq!(messages(&mut window), ["Changes without a message"]);

    // The list has another order before the click.
    test.write("a.txt", "four\n");
    save(&test, "Four");
    let snapshot = window.read_again();
    let add = |cx: &mut App, shell: &Entity<Shell>| {
        shell
            .read(cx)
            .model()
            .unwrap()
            .clone()
            .update(cx, |model, _| model.set_snapshot(snapshot));
        let page = shell.read(cx).stashes();
        page.update(cx, |page, cx| page.update_stashes(cx));
    };
    window.click_before_drawing(("stash", 0_usize), MouseButton::Right, add);
    let drop = window.read(|window, _| {
        let item = window.within("popup-menu").find_by_label("Drop");
        item.bounds().center()
    });
    window.update(|window, cx| click(drop, MouseButton::Left, window, cx));
    assert_eq!(messages(&mut window), ["Four"]);
}
