use std::fs;

use gpui_kit::TestAppContext;
use nenrin_git::testing::TestRepository;

use super::*;
use crate::ui::dialogs::testing::TestWindow;

/// Creates two commits after a base, and returns the base.
fn commits() -> (TestRepository, Oid) {
    let test = TestRepository::new();
    let base = test.commit_file("base.txt", "base\n", "Base");
    test.commit_file("a.txt", "a\n", "A");
    test.commit_file("b.txt", "b\n", "B");
    (test, base)
}

fn subjects(test: &TestRepository, name: &str) -> String {
    let log = test.git(&["log", "--format=%s", name]);
    log.lines().collect::<Vec<_>>().join(" ")
}

#[gpui_kit::test]
fn a_new_commit_stops_the_rebase_and_enters_its_list(cx: &mut TestAppContext) {
    let (test, base) = commits();
    let mut window = TestWindow::new(test.repository(), cx);
    window.open(|model, window, cx| open(model, Some(base), window, cx));
    window.press("d");
    assert!(window.has("Drop: B"));
    test.commit_file("new.txt", "new\n", "New");

    window.click("Rebase");
    assert_eq!(subjects(&test, "main"), "New B A Base");
    assert_eq!(test.read("new.txt").as_deref(), Some("new\n"));
    // The dialog appears again with the choice of the user.
    assert!(window.has("Drop: B"));
    assert!(window.has("Keep: New"));
    window.click("Rebase");
    assert_eq!(subjects(&test, "main"), "New A Base");
}

#[gpui_kit::test]
fn another_branch_stops_the_rebase(cx: &mut TestAppContext) {
    let (test, base) = commits();
    test.git(&["branch", "feature"]);
    let mut window = TestWindow::new(test.repository(), cx);
    window.open(|model, window, cx| open(model, Some(base), window, cx));
    window.press("d");
    test.git(&["switch", "feature"]);

    window.click("Rebase");
    for branch in ["main", "feature"] {
        assert_eq!(subjects(&test, branch), "B A Base");
    }
    // The steps are valid again after the user returns to the branch.
    assert!(window.has("Drop: B"));
    test.git(&["switch", "main"]);
    window.click("Rebase");
    assert_eq!(subjects(&test, "main"), "A Base");
    assert_eq!(subjects(&test, "feature"), "B A Base");
}

#[gpui_kit::test]
fn a_failure_without_a_change_keeps_the_steps_and_the_messages(cx: &mut TestAppContext) {
    let (test, base) = commits();
    let mut window = TestWindow::new(test.repository(), cx);
    window.open(|model, window, cx| open(model, Some(base), window, cx));
    window.press("r");
    window.write_to("Message", "A long new message");
    // Another Git process works in the repository.
    let lock = test.repository().git_folder().join("index.lock");
    fs::write(&lock, "").unwrap();
    window.click("Rebase");
    assert_eq!(subjects(&test, "main"), "B A Base");
    assert!(window.has("Edit message: B"));

    fs::remove_file(&lock).unwrap();
    window.click("Rebase");
    assert_eq!(subjects(&test, "main"), "A long new message A Base");
    assert!(!window.has("Edit message: B"));
}

#[gpui_kit::test]
fn a_failure_in_the_background_keeps_the_steps_and_the_messages(cx: &mut TestAppContext) {
    let (test, base) = commits();
    let other = TestRepository::new();
    other.commit("Other");
    let mut window = TestWindow::new(test.repository(), cx);
    let (model, head) = (window.model(), window.snapshot().status.head);
    let steps = ["main~1", "main"].map(|name| RebaseStep {
        id: test.tip(name),
        action: nenrin_git::RebaseAction::Pick,
        message: (name == "main").then(|| "A long new message".to_owned()),
    });
    let lock = test.repository().git_folder().join("index.lock");
    fs::write(&lock, "").unwrap();
    let show = |window: &mut TestWindow, test: &TestRepository| {
        let (shell, repository) = (window.shell.clone(), test.repository().clone());
        window.cx.update(|window, cx| {
            shell.update(cx, |shell, cx| shell.install(repository, window, cx));
        });
    };
    window.cx.update(|_, cx| {
        let rebase = Operation::RebaseCommits {
            base: Some(base),
            head,
            steps: steps.to_vec(),
        };
        model.update(cx, |model, cx| model.perform(rebase, cx));
    });
    show(&mut window, &other);
    window.settle();
    assert!(
        !window.has("Edit message: B"),
        "the window shows another repository"
    );

    fs::remove_file(&lock).unwrap();
    show(&mut window, &test);
    window.settle();
    window.click("Rebase");
    assert_eq!(subjects(&test, "main"), "A long new message A Base");
    // The dialog appears only one time.
    show(&mut window, &other);
    show(&mut window, &test);
    assert!(!window.has("Rebase"));
}

#[gpui_kit::test]
fn the_first_commit_can_change(cx: &mut TestAppContext) {
    let (test, _) = commits();
    let mut window = TestWindow::new(test.repository(), cx);
    window.open(|model, window, cx| open(model, None, window, cx));
    assert!(window.has("Keep: Base"));
    // A branch without a commit does not exist.
    for key in ["d", "up", "d", "up", "d"] {
        window.press(key);
    }
    window.click("Rebase");
    assert_eq!(subjects(&test, "main"), "B A Base");
    // The first commit moves behind the others, and the second one disappears.
    for key in ["p", "alt-down", "alt-down", "up", "p"] {
        window.press(key);
    }
    test.commit_file("new.txt", "new\n", "New");
    window.click("Rebase");
    assert_eq!(subjects(&test, "main"), "New B A Base");
    // The dialog appears again, and still contains the first commit.
    assert!(window.has("Drop: A"));
    assert!(window.has("Keep: Base"));
    window.click("Rebase");
    assert_eq!(subjects(&test, "main"), "New Base B");
}

#[gpui_kit::test]
fn the_letters_belong_to_an_open_menu(cx: &mut TestAppContext) {
    let (test, base) = commits();
    let mut window = TestWindow::new(test.repository(), cx);
    window.open(|model, window, cx| open(model, Some(base), window, cx));
    window.click_id(("choice", 1_usize));
    // No item of the menu starts with the letter.
    window.press("r");
    window.press("escape");
    assert!(window.has("Keep: B"));
    window.press("r");
    assert!(window.has("Edit message: B"));
}

#[gpui_kit::test]
fn the_smallest_window_has_space_for_the_dialog(cx: &mut TestAppContext) {
    let (test, base) = commits();
    test.git(&["switch", "--quiet", "--create", "feature"]);
    for number in 1..=VISIBLE_ROWS {
        test.commit(&format!("Commit {number}"));
    }
    test.git(&["switch", "--quiet", "main"]);
    test.git(&["merge", "--quiet", "--no-ff", "--no-edit", "feature"]);
    let mut window = TestWindow::new(test.repository(), cx);
    window.shrink();
    window.open(|model, window, cx| open(model, Some(base), window, cx));
    // The warning about the merge and the field for a message need the largest height.
    window.press("end");
    window.press("s");
    assert_eq!(window.unreachable(), [""; 0]);
    let field = window.place("Message");
    let result = window.place("11 commits become 10.");
    assert!(field.bottom() <= result.top(), "{field:?} {result:?}");
}
