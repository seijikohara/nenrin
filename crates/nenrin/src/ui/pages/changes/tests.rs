//! Tests that use the page like a user.

use std::{fs, os::unix::fs::PermissionsExt as _, path::PathBuf};

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Context, ElementId, Entity, Focusable as _,
    InteractiveElement as _, IntoElement, Modifiers, MouseButton, ParentElement as _, Render,
    Styled as _, Subscription, TestAppContext, VisualTestContext, Window,
    base::Root,
    div, px, size,
    test::{TestQueryExt as _, TestWindowExt as _},
};
use nenrin_git::{
    ChangeKind, Control, DiffOptions, DiffTarget, MergeMode, Operation, Outcome, PatchTarget,
    RebaseAction, RebaseStep, Repository,
    testing::{self, TestRepository},
};

use super::{
    ChangesPage,
    conflict::WriteError,
    result::EDITABLE_SIZE,
    rows::{Key, Section},
};
use crate::{
    actions::{self, Commit, Find, UndoOperation, WINDOW_CONTEXT},
    model::{Destination, RepositoryEvent, RepositoryModel, Snapshot},
    settings::{Settings, Values},
    theme,
    ui::pages::harness::click,
};

const LINES: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\n";

/// Shows the page with the commands of the window that lead to it.
struct Host {
    page: Entity<ChangesPage>,
    undos: usize,
    destinations: Vec<Destination>,
    _events: Subscription,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .key_context(WINDOW_CONTEXT)
            .on_action(cx.listener(|this, _: &Commit, window, cx| {
                this.page.update(cx, |page, cx| page.commit(window, cx));
            }))
            .on_action(cx.listener(|this, _: &Find, window, cx| {
                this.page.update(cx, |page, cx| page.find(window, cx));
            }))
            .on_action(cx.listener(|this, _: &UndoOperation, _, _| this.undos += 1))
            .child(self.page.clone())
    }
}

struct Scene<'a> {
    cx: &'a mut TestAppContext,
    window: AnyWindowHandle,
    host: Entity<Host>,
    page: Entity<ChangesPage>,
    model: Entity<RepositoryModel>,
}

impl<'a> Scene<'a> {
    /// Opens the page, and moves the focus to the list like the window does.
    fn open(test: &TestRepository, cx: &'a mut TestAppContext) -> Self {
        Self::open_repository(test.repository(), cx)
    }

    fn open_repository(repository: &Repository, cx: &'a mut TestAppContext) -> Self {
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            Settings::temporary(Values::default(), cx);
            actions::init(cx);
        });
        let model = cx.new(|cx| RepositoryModel::new(repository.clone(), cx));
        let mut host = None;
        let window = cx.open_window(size(px(1_000.), px(700.)), |window, cx| {
            let page = cx.new(|cx| ChangesPage::new(model.clone(), window, cx));
            let view = cx.new(|cx: &mut Context<Host>| Host {
                page,
                undos: 0,
                destinations: Vec::new(),
                _events: cx.subscribe(&model, |this, _, event, _| {
                    if let RepositoryEvent::Show(destination) = event {
                        this.destinations.push(destination.clone());
                    }
                }),
            });
            host = Some(view.clone());
            Root::new(view, window, cx)
        });
        cx.run_until_parked();
        let host = host.unwrap();
        let page = cx.read(|cx| host.read(cx).page.clone());
        let mut scene = Self {
            cx,
            window: window.into(),
            host,
            page,
            model,
        };
        let page = scene.page.clone();
        scene.act(|window, cx| page.focus_handle(cx).focus(window, cx));
        scene
    }

    /// Changes the window, and waits for Git.
    fn act<R>(&mut self, act: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let result = self
            .cx
            .update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                act(window, cx)
            })
            .unwrap();
        self.cx.run_until_parked();
        result
    }

    fn press(&mut self, keys: &str) {
        for key in keys.split_whitespace() {
            self.act(|window, cx| window.press(key, cx));
        }
    }

    fn write(&mut self, text: &str) {
        self.act(|window, cx| window.input(text, cx));
    }

    fn click(&mut self, id: impl Into<ElementId>) {
        let id = id.into();
        self.act(|window, cx| window.click(id, cx));
    }

    fn has(&mut self, id: impl Into<ElementId>) -> bool {
        let id = id.into();
        self.act(|window, _| window.try_find(id).is_some())
    }

    fn is_disabled(&mut self, id: &'static str) -> bool {
        self.act(|window, _| window.find(id).disabled() == Some(true))
    }

    fn refresh(&mut self) {
        let model = self.model.clone();
        self.act(|_, cx| model.update(cx, |model, cx| model.refresh(cx)));
    }

    /// Returns the selected files, such as "Staged a.txt".
    fn selected(&self) -> Vec<String> {
        let selected = self.cx.read(|cx| self.page.read(cx).selected());
        selected.iter().map(|file| text(&file.key)).collect()
    }

    /// Returns all files of the list.
    fn files(&self) -> Vec<String> {
        self.cx
            .read(|cx| self.page.read(cx).order.iter().map(text).collect())
    }

    fn message(&self) -> String {
        self.cx
            .read(|cx| self.page.read(cx).form.read(cx).text(cx).to_string())
    }

    fn is_list_focused(&mut self) -> bool {
        let page = self.page.clone();
        self.act(|window, cx| page.read(cx).focus.is_focused(window))
    }

    fn is_filter_focused(&mut self) -> bool {
        let page = self.page.clone();
        self.act(|window, cx| page.read(cx).filter.focus_handle(cx).is_focused(window))
    }

    fn is_message_focused(&mut self) -> bool {
        let page = self.page.clone();
        self.act(|window, cx| page.read(cx).form.focus_handle(cx).is_focused(window))
    }
}

fn text(key: &Key) -> String {
    format!("{} {}", key.section.label(), key.path.display())
}

/// Returns a repository with three changed files.
fn repository() -> TestRepository {
    let test = TestRepository::new();
    for name in ["a.txt", "b.txt", "src/c.txt"] {
        test.write(name, LINES);
    }
    test.git(&["add", "."]);
    test.commit("Add files");
    for name in ["a.txt", "b.txt", "src/c.txt"] {
        test.write(name, LINES.replace("one", "ONE").replace("ten", "TEN"));
    }
    test
}

/// Returns a repository in which `main` and `feature` change the same line.
fn branches() -> TestRepository {
    let test = TestRepository::new();
    test.commit_file("a.txt", "start\none\nend\n", "Add a file");
    test.git(&["switch", "--create", "feature"]);
    test.commit_file("a.txt", "start\ntwo\nend\n", "Write two");
    test.git(&["switch", "main"]);
    test.commit_file("a.txt", "start\nthree\nend\n", "Write three");
    test
}

fn merge(scene: &mut Scene<'_>) {
    let model = scene.model.clone();
    scene.act(|_, cx| {
        model.update(cx, |model, cx| {
            let operation = Operation::Merge {
                source: "feature".to_owned(),
                mode: MergeMode::Automatic,
                head: model.snapshot().unwrap().status.head.clone(),
            };
            model.perform(operation, cx);
        });
    });
}

fn staged(test: &TestRepository) -> Vec<String> {
    let names = test.git(&["diff", "--cached", "--name-only"]);
    names.lines().map(str::to_owned).collect()
}

fn subject(test: &TestRepository) -> String {
    test.git(&["log", "-1", "--format=%s"]).trim().to_owned()
}

fn hunk_button(index: usize, target: PatchTarget) -> ElementId {
    ("hunk", index * 3 + target as usize).into()
}

#[gpui_kit::test]
fn space_stages_one_file_after_another(cx: &mut TestAppContext) {
    let test = repository();
    let mut scene = Scene::open(&test, cx);
    assert_eq!(scene.selected(), ["Changes a.txt"]);
    scene.press("space");
    assert_eq!(staged(&test), ["a.txt"]);
    assert_eq!(scene.selected(), ["Changes b.txt"]);
    scene.press("space space");
    assert_eq!(staged(&test), ["a.txt", "b.txt", "src/c.txt"]);

    scene.press("home space");
    assert_eq!(staged(&test), ["b.txt", "src/c.txt"]);
    assert_eq!(scene.selected(), ["Staged b.txt"]);
}

#[gpui_kit::test]
fn delete_discards_only_unstaged_changes(cx: &mut TestAppContext) {
    let test = repository();
    test.write("new.txt", "new\n");
    test.git(&["add", "a.txt"]);
    let mut scene = Scene::open(&test, cx);
    assert_eq!(scene.selected(), ["Staged a.txt"]);
    scene.press("delete");
    assert_eq!(staged(&test), ["a.txt"]);

    scene.press("down");
    assert_eq!(scene.selected(), ["Changes b.txt"]);
    scene.press("shift-down backspace");
    assert_eq!(test.read("b.txt").unwrap(), LINES);
    assert_eq!(test.read("new.txt"), None);
    assert_eq!(scene.files(), ["Staged a.txt", "Changes src/c.txt"]);
}

#[gpui_kit::test]
fn the_selection_stays_with_its_file(cx: &mut TestAppContext) {
    let test = repository();
    let mut scene = Scene::open(&test, cx);
    scene.press("down");
    // Another app changes the list around the selected file.
    test.write("a-new.txt", "new\n");
    test.git(&["checkout", "--quiet", "a.txt"]);
    scene.refresh();
    assert_eq!(scene.selected(), ["Changes b.txt"]);
    test.git(&["add", "b.txt"]);
    scene.refresh();
    assert_eq!(scene.selected(), ["Staged b.txt"]);
    test.git(&["reset", "--quiet"]);
    scene.refresh();
    assert_eq!(scene.selected(), ["Changes b.txt"]);

    // The selected file has no change any more, and the keys have no target.
    test.git(&["checkout", "--quiet", "b.txt"]);
    scene.refresh();
    assert!(scene.selected().is_empty());
    scene.press("backspace space");
    assert_eq!(scene.files(), ["Changes a-new.txt", "Changes src/c.txt"]);
    // The arrow keys continue at the same place.
    scene.press("down");
    assert_eq!(scene.selected(), ["Changes src/c.txt"]);
}

#[gpui_kit::test]
fn a_discarded_file_selects_no_other_file(cx: &mut TestAppContext) {
    let test = repository();
    let mut scene = Scene::open(&test, cx);
    scene.press("backspace backspace backspace");
    assert_eq!(scene.files(), ["Changes b.txt", "Changes src/c.txt"]);
    scene.press("up");
    assert_eq!(scene.selected(), ["Changes b.txt"]);
    scene.press("down backspace up backspace");
    assert!(scene.files().is_empty());
}

#[gpui_kit::test]
fn a_new_list_selects_no_file_before_the_next_key(cx: &mut TestAppContext) {
    let test = repository();
    let mut scene = Scene::open(&test, cx);
    // Another app hides the changes for a moment.
    let replace_list = |scene: &mut Scene<'_>| {
        test.git(&["stash", "push", "--quiet"]);
        scene.refresh();
        assert!(scene.files().is_empty());
        test.git(&["stash", "pop", "--quiet"]);
        scene.refresh();
    };
    scene.press("end");
    replace_list(&mut scene);
    let files = scene.files();
    scene.press("backspace space");
    assert_eq!(scene.files(), files);
    assert!(scene.selected().is_empty());
    scene.press("down");
    assert_eq!(scene.selected(), ["Changes a.txt"]);

    // The next key reaches the message, so the page can show the changes of a file.
    scene.press("cmd-enter");
    assert!(scene.is_message_focused());
    replace_list(&mut scene);
    assert_eq!(scene.selected(), ["Changes a.txt"]);
}

#[gpui_kit::test]
fn the_page_shows_the_first_file_from_another_app(cx: &mut TestAppContext) {
    let test = repository();
    let mut scene = Scene::open(&test, cx);
    scene.act(|window, _| window.activate_window());
    scene.press("cmd-a backspace");
    assert!(scene.files().is_empty());
    assert!(scene.is_list_focused());

    // The user continues in an editor, which can save the file after the user comes back.
    VisualTestContext::from_window(scene.window, scene.cx).deactivate_window();
    scene.act(|window, _| window.activate_window());
    test.write("b.txt", "new\n");
    scene.refresh();
    assert_eq!(scene.selected(), ["Changes b.txt"]);
}

#[gpui_kit::test]
fn the_last_file_of_a_section_keeps_the_selection(cx: &mut TestAppContext) {
    let test = repository();
    let mut scene = Scene::open(&test, cx);
    scene.press("space space space");
    assert_eq!(scene.selected(), ["Staged src/c.txt"]);
    scene.press("space");
    assert_eq!(staged(&test), ["a.txt", "b.txt"]);
}

#[gpui_kit::test]
fn the_row_below_the_pointer_has_buttons(cx: &mut TestAppContext) {
    let test = repository();
    let mut scene = Scene::open(&test, cx);
    let (stage, discard) = (("Stage", 2_usize), ("Discard", 2_usize));
    assert!(!scene.has(stage));
    scene.act(|window, cx| window.hover(("file", 2_usize), cx));
    assert!(scene.has(discard));
    scene.click(stage);
    assert_eq!(staged(&test), ["b.txt"]);
    // The buttons ignore the selection.
    assert_eq!(scene.selected(), ["Changes a.txt"]);
}

#[gpui_kit::test]
fn commands_apply_to_all_selected_files(cx: &mut TestAppContext) {
    let test = repository();
    let mut scene = Scene::open(&test, cx);
    scene.act(|window, cx| {
        window.click_with_modifiers(("file", 3_usize), Modifiers::command(), cx);
    });
    assert_eq!(scene.selected(), ["Changes a.txt", "Changes src/c.txt"]);
    assert!(!scene.has("stage-file"));
    scene.click("stage-selected");
    assert_eq!(staged(&test), ["a.txt", "src/c.txt"]);

    scene.press("cmd-a");
    assert_eq!(scene.selected().len(), 3);
    scene.click("unstage-selected");
    assert!(staged(&test).is_empty());
}

#[gpui_kit::test]
fn a_section_has_a_button_for_all_files(cx: &mut TestAppContext) {
    let test = repository();
    let mut scene = Scene::open(&test, cx);
    scene.click("stage-all");
    assert_eq!(staged(&test).len(), 3);
    assert!(!scene.has("stage-all"));
    scene.click("unstage-all");
    assert!(staged(&test).is_empty());
}

#[gpui_kit::test]
fn the_filter_limits_the_list_and_the_commands(cx: &mut TestAppContext) {
    let test = repository();
    let mut scene = Scene::open(&test, cx);
    scene.press("cmd-f");
    scene.write("SRC");
    assert_eq!(scene.files(), ["Changes src/c.txt"]);
    assert_eq!(scene.selected(), ["Changes src/c.txt"]);
    scene.click("stage-all");
    assert_eq!(staged(&test), ["src/c.txt"]);

    scene.press("cmd-f escape");
    assert_eq!(scene.files().len(), 3);
    assert!(!scene.is_list_focused());
    scene.press("escape");
    assert!(scene.is_list_focused());

    scene.press("cmd-f");
    scene.write("b.txt");
    scene.press("enter");
    assert!(scene.is_list_focused());
    assert_eq!(scene.files(), ["Changes b.txt"]);
}

#[gpui_kit::test]
fn return_moves_to_the_difference_and_escape_returns(cx: &mut TestAppContext) {
    let test = repository();
    let mut scene = Scene::open(&test, cx);
    scene.press("enter");
    let page = scene.page.clone();
    let is_focused = scene.act(|window, cx| page.read(cx).diff.focus_handle(cx).is_focused(window));
    assert!(is_focused);
    scene.press("escape");
    assert!(scene.is_list_focused());
    scene.press("enter cmd-f");
    assert!(scene.is_filter_focused());
}

#[gpui_kit::test]
fn the_context_menu_leads_to_other_pages(cx: &mut TestAppContext) {
    let test = repository();
    let mut scene = Scene::open(&test, cx);
    let choose = |scene: &mut Scene<'_>, label: &str| {
        scene.act(|window, cx| window.right_click(("file", 2_usize), cx));
        assert_eq!(scene.selected(), ["Changes b.txt"]);
        scene.act(|window, cx| {
            let mut menu = window.within("popup-menu");
            let id = menu.find_by_label(label).path().last().cloned().unwrap();
            menu.click(id, cx);
        });
    };
    choose(&mut scene, "Show file history");
    choose(&mut scene, "Blame");
    let path = PathBuf::from("b.txt");
    let destinations = scene.cx.read(|cx| scene.host.read(cx).destinations.clone());
    assert_eq!(
        destinations,
        [
            Destination::FileHistory(path.clone()),
            Destination::Blame(path, None)
        ]
    );
    choose(&mut scene, "Copy path");
    let copied = scene.cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("b.txt"));
    choose(&mut scene, "Discard");
    assert_eq!(test.read("b.txt").unwrap(), LINES);
}

#[gpui_kit::test]
fn a_hunk_button_applies_only_its_lines(cx: &mut TestAppContext) {
    let test = repository();
    let mut scene = Scene::open(&test, cx);
    scene.click(hunk_button(1, PatchTarget::Stage));
    let index = test.git(&["show", ":a.txt"]);
    assert_eq!(index.trim(), LINES.replace("ten", "TEN").trim());
    assert_eq!(scene.selected(), ["Changes a.txt"]);
    assert_eq!(scene.files().len(), 4);

    // One hunk is left. After it disappears, the file is only in the other section.
    scene.click(hunk_button(0, PatchTarget::Discard));
    assert_eq!(test.read("a.txt").unwrap(), LINES.replace("ten", "TEN"));
    assert_eq!(scene.selected(), ["Staged a.txt"]);
}

/// Returns a repository with a file that changed in three places, and the lines
/// that changed.
fn three_places() -> (TestRepository, impl Fn(&TestRepository) -> Vec<String>) {
    let test = TestRepository::new();
    let mut lines: Vec<String> = (0..60).map(|number| format!("line {number}\n")).collect();
    test.commit_file("a.txt", &lines.concat(), "Add a file");
    for number in [5, 30, 55] {
        lines[number] = format!("changed {number}\n");
    }
    test.write("a.txt", lines.concat());
    let changed = |test: &TestRepository| {
        let text = test.read("a.txt").unwrap();
        let lines = text.lines().filter(|line| line.starts_with("changed"));
        lines.map(str::to_owned).collect()
    };
    (test, changed)
}

#[gpui_kit::test]
fn a_second_click_does_not_reach_the_next_hunk(cx: &mut TestAppContext) {
    let (test, changed) = three_places();
    let mut scene = Scene::open(&test, cx);
    scene.act(|window, cx| {
        for _ in 0..2 {
            window.click(hunk_button(0, PatchTarget::Discard), cx);
        }
    });
    assert_eq!(changed(&test), ["changed 30", "changed 55"]);
    // The buttons work again with the next difference.
    scene.click(hunk_button(0, PatchTarget::Discard));
    assert_eq!(changed(&test), ["changed 55"]);
}

#[gpui_kit::test]
fn a_hunk_button_ignores_a_difference_that_nobody_saw(cx: &mut TestAppContext) {
    for target in [PatchTarget::Discard, PatchTarget::Stage] {
        let (test, changed) = three_places();
        let mut scene = Scene::open(&test, cx);
        // Another app reverts the first hunk, so the second one gets its number.
        let text = test
            .read("a.txt")
            .unwrap()
            .replace("changed 5\n", "line 5\n");
        test.write("a.txt", text);
        scene.click(hunk_button(0, target));
        assert_eq!(changed(&test), ["changed 30", "changed 55"], "{target:?}");
        assert!(staged(&test).is_empty(), "{target:?}");
        assert!(scene.has(hunk_button(1, target)));
        assert!(!scene.has(hunk_button(2, target)));
    }
}

#[gpui_kit::test]
fn hidden_spaces_prevent_commands_for_lines(cx: &mut TestAppContext) {
    let test = repository();
    let mut scene = Scene::open(&test, cx);
    let button = || hunk_button(0, PatchTarget::Stage);
    assert!(scene.has(button()));
    scene.act(|_, cx| Settings::update(cx, |values| values.ignores_spaces = true));
    assert!(!scene.has(button()));
    assert!(scene.has("stage-file"));
}

#[gpui_kit::test]
fn a_second_change_of_a_file_updates_the_difference(cx: &mut TestAppContext) {
    let test = repository();
    let mut scene = Scene::open(&test, cx);
    assert!(scene.has(hunk_button(1, PatchTarget::Stage)));
    // The list of changed files stays the same.
    test.write("a.txt", LINES.replace("one", "ONE"));
    scene.refresh();
    assert!(scene.has(hunk_button(0, PatchTarget::Stage)));
    assert!(!scene.has(hunk_button(1, PatchTarget::Stage)));
}

#[gpui_kit::test]
fn command_return_commits_the_staged_changes(cx: &mut TestAppContext) {
    let test = repository();
    test.git(&["add", "a.txt"]);
    let mut scene = Scene::open(&test, cx);
    // Without a message, the keys lead to the field.
    scene.press("cmd-enter");
    assert!(scene.is_message_focused());
    assert!(scene.is_disabled("commit"));
    // The other keys of the window work in the field, too.
    scene.press("cmd-f");
    assert!(scene.is_filter_focused());
    scene.press("cmd-enter");
    scene.write("Change a");
    scene.press("cmd-enter");
    assert_eq!(subject(&test), "Change a");
    assert_eq!(scene.message(), "");
    assert_eq!(scene.files(), ["Changes b.txt", "Changes src/c.txt"]);

    // The empty field leaves the undo keys to the window.
    scene.press("cmd-z");
    let undos = scene.cx.read(|cx| scene.host.read(cx).undos);
    assert_eq!(undos, 1);
}

#[gpui_kit::test]
fn a_commit_without_staged_changes_stages_all(cx: &mut TestAppContext) {
    let test = repository();
    let mut scene = Scene::open(&test, cx);
    scene.press("cmd-enter");
    scene.write("Change all\n\nA body");
    scene.click("commit");
    let message = test.git(&["log", "-1", "--format=%B"]);
    assert_eq!(message.trim(), "Change all\n\nA body");
    assert!(test.git(&["status", "--porcelain"]).is_empty());
    assert!(scene.files().is_empty());
    assert!(scene.has("history"));
}

#[gpui_kit::test]
fn a_refused_commit_keeps_the_message(cx: &mut TestAppContext) {
    let test = repository();
    let hook = test.repository().git_folder().join("hooks/pre-commit");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, "#!/bin/sh\necho refused >&2\nexit 1\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    test.git(&["add", "a.txt"]);
    let mut scene = Scene::open(&test, cx);
    scene.press("cmd-enter");
    scene.write("Change a");
    scene.press("cmd-enter");
    assert_eq!(subject(&test), "Add files");
    assert_eq!(scene.message(), "Change a");
    assert!(!scene.is_disabled("commit"));

    fs::remove_file(&hook).unwrap();
    scene.press("cmd-enter");
    assert_eq!(subject(&test), "Change a");
    assert_eq!(scene.message(), "");
}

#[gpui_kit::test]
fn an_amended_commit_returns_to_the_draft(cx: &mut TestAppContext) {
    let test = repository();
    test.git(&["add", "a.txt"]);
    let mut scene = Scene::open(&test, cx);
    scene.press("cmd-enter");
    scene.write("A draft");
    scene.click("amend");
    assert_eq!(scene.message(), "Add files");
    scene.click("amend");
    assert_eq!(scene.message(), "A draft");

    scene.click("amend");
    scene.click("commit");
    let count = test.git(&["rev-list", "--count", "HEAD"]);
    assert_eq!(count.trim(), "1");
    assert_eq!(subject(&test), "Add files");
    assert!(staged(&test).is_empty());
    assert_eq!(scene.message(), "A draft");
}

#[gpui_kit::test]
fn another_latest_commit_ends_the_amend(cx: &mut TestAppContext) {
    let test = repository();
    let mut scene = Scene::open(&test, cx);
    scene.press("cmd-enter");
    scene.write("A draft");
    scene.click("amend");
    assert_eq!(scene.message(), "Add files");
    scene.press("cmd-a");
    scene.write("Add three files");
    // Another app creates a commit.
    test.git(&["commit", "--allow-empty", "--message", "Unknown"]);
    let new = test.tip("main");
    scene.refresh();
    assert_eq!(scene.message(), "A draft");
    scene.press("cmd-enter");
    assert_eq!(subject(&test), "A draft");
    assert_eq!(test.tip("main~1"), new);

    // The text belongs to the first commit, so it returns together with the commit.
    scene.click("amend");
    assert_eq!(scene.message(), "A draft");
    test.git(&["reset", "--soft", "HEAD~2"]);
    scene.refresh();
    assert_eq!(scene.message(), "");
    scene.click("amend");
    assert_eq!(scene.message(), "Add three files");
    scene.click("commit");
    assert_eq!(subject(&test), "Add three files");
}

#[gpui_kit::test]
fn the_user_resolves_a_conflict_place_by_place(cx: &mut TestAppContext) {
    let test = branches();
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    assert_eq!(scene.selected(), ["Conflicts a.txt"]);
    assert!(scene.is_disabled("continue"));
    assert!(scene.is_disabled("mark-as-resolved"));
    scene.press("space");
    assert_eq!(scene.files(), ["Conflicts a.txt"]);

    scene.click(("accept-incoming", 0_usize));
    // A refresh keeps the choice.
    test.write("other.txt", "text\n");
    scene.refresh();
    assert!(!scene.is_disabled("mark-as-resolved"));
    scene.click("mark-as-resolved");
    assert_eq!(test.read("a.txt").unwrap(), "start\ntwo\nend\n");
    assert_eq!(scene.files(), ["Staged a.txt", "Changes other.txt"]);

    scene.click("continue");
    assert!(!scene.has("continue"));
    assert_eq!(test.git(&["rev-list", "--count", "HEAD"]).trim(), "4");
}

#[gpui_kit::test]
fn the_choices_stay_while_the_page_shows_another_file(cx: &mut TestAppContext) {
    let test = branches();
    test.write("other.txt", "text\n");
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    // The headers of the sections are rows, too.
    let show = |scene: &mut Scene<'_>, row: usize, file: &str| {
        scene.click(("file", row));
        assert_eq!(scene.selected(), [file]);
    };
    show(&mut scene, 1, "Conflicts a.txt");
    scene.click(("accept-incoming", 0_usize));
    show(&mut scene, 3, "Changes other.txt");
    scene.refresh();
    show(&mut scene, 1, "Conflicts a.txt");
    assert!(!scene.is_disabled("mark-as-resolved"));

    // The choices do not fit another content.
    show(&mut scene, 3, "Changes other.txt");
    let edited = test.read("a.txt").unwrap().replace("start", "START");
    test.write("a.txt", &edited);
    show(&mut scene, 1, "Conflicts a.txt");
    assert!(scene.is_disabled("mark-as-resolved"));

    // The same conflict in the next merge needs a new choice.
    test.write("a.txt", edited.replace("START", "start"));
    scene.refresh();
    scene.click(("accept-incoming", 0_usize));
    show(&mut scene, 3, "Changes other.txt");
    scene.click("abort");
    scene.click("perform");
    assert_eq!(scene.files(), ["Changes other.txt"]);
    merge(&mut scene);
    show(&mut scene, 1, "Conflicts a.txt");
    assert!(scene.is_disabled("mark-as-resolved"));
}

/// Returns the text in the editor for the result of a conflict.
fn result(scene: &mut Scene<'_>) -> Option<String> {
    let page = scene.page.clone();
    scene.act(|_, cx| {
        let editor = page.read(cx).conflict.as_ref()?.read(cx).editor()?.clone();
        Some(editor.read(cx).text(cx).to_string())
    })
}

/// Replaces the text in the editor for the result of a conflict.
fn write_result(scene: &mut Scene<'_>, text: &str) {
    let page = scene.page.clone();
    scene.act(|window, cx| {
        let conflict = page.read(cx).conflict.clone().unwrap();
        conflict.focus_handle(cx).focus(window, cx);
    });
    scene.press("cmd-a");
    scene.write(text);
}

#[gpui_kit::test]
fn the_user_writes_the_result_of_a_conflict(cx: &mut TestAppContext) {
    let test = branches();
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    let conflict = test.read("a.txt").unwrap();
    scene.click("edit-result");
    assert_eq!(result(&mut scene).as_deref(), Some(&*conflict));
    assert!(!scene.has("use-ours"), "the editor replaces the versions");
    // The editor has the focus.
    scene.press("cmd-a");
    scene.write("start\ntwo and three\nend\n");
    assert_eq!(test.read("a.txt").unwrap(), conflict);
    scene.press("cmd-s");
    assert_eq!(test.read("a.txt").unwrap(), "start\ntwo and three\nend\n");
    assert_eq!(result(&mut scene), None);
    assert!(scene.is_list_focused());

    scene.click("mark-as-resolved");
    assert_eq!(scene.files(), ["Staged a.txt"]);
    scene.click("continue");
    assert_eq!(
        test.git(&["show", "HEAD:a.txt"]).trim_end(),
        "start\ntwo and three\nend"
    );
}

#[gpui_kit::test]
fn the_text_of_a_result_follows_the_text_size(cx: &mut TestAppContext) {
    fn line_height(scene: &mut Scene<'_>) -> f32 {
        let page = scene.page.clone();
        // The first step draws the text with the current settings.
        scene.act(|window, _| window.refresh());
        scene.act(|_, cx| {
            let conflict = page.read(cx).conflict.clone().unwrap();
            let editor = conflict.read(cx).editor().unwrap().clone();
            editor.read(cx).line_height(cx).unwrap().as_f32()
        })
    }

    let test = branches();
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    scene.click("edit-result");
    let usual = line_height(&mut scene);
    scene.act(|_, cx| Settings::update(cx, |values| values.text_size = 22));
    let large = line_height(&mut scene);
    assert!(large > usual * 1.3, "{usual} {large}");
}

#[gpui_kit::test]
fn the_editor_starts_with_the_choices(cx: &mut TestAppContext) {
    let test = branches();
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    scene.click(("accept-incoming", 0_usize));
    scene.click("edit-result");
    assert_eq!(result(&mut scene).as_deref(), Some("start\ntwo\nend\n"));
    // Nothing is lost without a change, so no question appears.
    scene.click("discard-edits");
    assert_eq!(result(&mut scene), None);
    assert!(!scene.is_disabled("mark-as-resolved"), "the choice stays");
}

#[gpui_kit::test]
fn a_result_with_conflict_markers_needs_a_confirmation(cx: &mut TestAppContext) {
    let test = branches();
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    let conflict = test.read("a.txt").unwrap();
    let edited = conflict.replace("start", "START");
    scene.click("edit-result");
    write_result(&mut scene, &edited);
    scene.click("save-result");
    scene.press("enter");
    assert_eq!(
        test.read("a.txt").unwrap(),
        conflict,
        "the first focus is on Cancel"
    );
    assert_eq!(result(&mut scene).as_deref(), Some(&*edited));

    scene.click("save-result");
    scene.click("perform");
    assert_eq!(test.read("a.txt").unwrap(), edited);
    assert_eq!(result(&mut scene), None);
    assert!(
        scene.is_disabled("mark-as-resolved"),
        "the conflict is open"
    );
}

#[gpui_kit::test]
fn a_file_can_change_while_the_user_writes_its_result(cx: &mut TestAppContext) {
    let test = branches();
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    scene.click("edit-result");
    write_result(&mut scene, "mine\n");
    test.write("a.txt", "theirs\n");
    scene.refresh();
    assert_eq!(result(&mut scene).as_deref(), Some("mine\n"));
    scene.click("save-result");
    scene.press("enter");
    assert_eq!(test.read("a.txt").unwrap(), "theirs\n");
    assert_eq!(result(&mut scene).as_deref(), Some("mine\n"));
    scene.click("save-result");
    scene.click("perform");
    assert_eq!(test.read("a.txt").unwrap(), "mine\n");
    assert_eq!(result(&mut scene), None);

    // The editor also creates a deleted file again.
    scene.click("edit-result");
    write_result(&mut scene, "again\n");
    fs::remove_file(test.repository().root().join("a.txt")).unwrap();
    scene.click("save-result");
    scene.click("perform");
    assert_eq!(test.read("a.txt").unwrap(), "again\n");
}

#[gpui_kit::test]
fn the_user_can_discard_the_edits(cx: &mut TestAppContext) {
    let test = branches();
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    let conflict = test.read("a.txt").unwrap();
    scene.click("edit-result");
    write_result(&mut scene, "mine\n");
    scene.click("discard-edits");
    scene.press("enter");
    assert_eq!(result(&mut scene).as_deref(), Some("mine\n"));
    scene.click("discard-edits");
    scene.click("perform");
    assert_eq!(result(&mut scene), None);
    assert!(scene.is_list_focused());
    assert_eq!(test.read("a.txt").unwrap(), conflict);
}

#[gpui_kit::test]
fn the_edits_stay_while_the_page_shows_another_file(cx: &mut TestAppContext) {
    let test = branches();
    test.write("other.txt", "text\n");
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    scene.click(("file", 1_usize));
    scene.click("edit-result");
    write_result(&mut scene, "mine\n");
    scene.press("escape");
    assert!(scene.is_list_focused());
    scene.click(("file", 3_usize));
    assert_eq!(result(&mut scene), None);
    scene.refresh();
    scene.click(("file", 1_usize));
    assert_eq!(result(&mut scene).as_deref(), Some("mine\n"));
    // The Return key leads to the text.
    scene.press("enter");
    scene.press("cmd-a");
    scene.write("other\n");
    assert_eq!(result(&mut scene).as_deref(), Some("other\n"));

    // The next conflict in the same file starts with its own text.
    scene.click("abort");
    scene.click("perform");
    assert!(
        !scene.has("copy-kept-text"),
        "the user knows about the loss"
    );
    merge(&mut scene);
    scene.click(("file", 1_usize));
    assert_eq!(result(&mut scene), None);
}

/// Starts a rebase of `feature` onto `main`.
fn rebase(scene: &mut Scene<'_>) {
    let model = scene.model.clone();
    scene.act(|_, cx| {
        model.update(cx, |model, cx| {
            let onto = "main".to_owned();
            let head = model.snapshot().unwrap().status.head.clone();
            model.perform(Operation::Rebase { onto, head }, cx);
        });
    });
}

#[gpui_kit::test]
fn a_text_does_not_enter_the_next_conflict(cx: &mut TestAppContext) {
    let test = branches();
    test.git(&["switch", "feature"]);
    test.commit_file("a.txt", "start\nfour\nend\n", "Write four");
    let mut scene = Scene::open(&test, cx);
    rebase(&mut scene);
    scene.click("edit-result");
    write_result(&mut scene, "mine\n");
    assert!(!scene.has("copy-kept-text"), "the conflict is open");
    scene.click("skip");
    scene.click("perform");
    // The second commit has another conflict in the same file.
    assert_eq!(scene.files(), ["Conflicts a.txt"]);
    assert_eq!(result(&mut scene), None);
    scene.click("copy-kept-text");
    let copied = scene.cx.read_from_clipboard().unwrap();
    assert_eq!(copied.text().as_deref(), Some("mine\n"));
    scene.click("edit-result");
    let conflict = test.read("a.txt").unwrap();
    assert_eq!(result(&mut scene).as_deref(), Some(&*conflict));
    write_result(&mut scene, "second\n");
    scene.refresh();
    assert_eq!(result(&mut scene).as_deref(), Some("second\n"));

    scene.click("discard-kept-text");
    scene.press("enter");
    assert!(scene.has("copy-kept-text"), "the first focus is on Cancel");
    scene.click("discard-kept-text");
    scene.click("perform");
    assert!(!scene.has("copy-kept-text"));
    assert_eq!(result(&mut scene).as_deref(), Some("second\n"));
}

#[gpui_kit::test]
fn a_text_stays_after_another_app_ends_the_conflict(cx: &mut TestAppContext) {
    let test = branches();
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    scene.click("edit-result");
    write_result(&mut scene, "mine\n");
    test.write("a.txt", "theirs\n");
    test.git(&["add", "a.txt"]);
    scene.refresh();
    assert_eq!(scene.files(), ["Staged a.txt"]);
    assert!(scene.has("copy-kept-text"));
    // The notice stays after the end of the operation.
    scene.click("continue");
    assert!(scene.files().is_empty());
    scene.click("discard-kept-text");
    scene.click("perform");
    assert!(!scene.has("copy-kept-text"));
}

#[gpui_kit::test]
fn an_abort_in_a_terminal_keeps_the_text(cx: &mut TestAppContext) {
    let test = branches();
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    scene.click("edit-result");
    write_result(&mut scene, "mine\n");
    test.git(&["merge", "--abort"]);
    scene.refresh();
    assert!(scene.has("copy-kept-text"));
}

#[gpui_kit::test]
fn the_end_of_a_search_keeps_the_text(cx: &mut TestAppContext) {
    let test = branches();
    test.write("a.txt", "start\nfour\nend\n");
    test.git(&["stash", "push"]);
    let id = test.tip("stash");
    test.commit_file("a.txt", "start\nfive\nend\n", "Write five");
    let mut scene = Scene::open(&test, cx);
    perform(&mut scene, Operation::ApplyStash { id, drops: false });
    // Git ends a search without a checkout although a file has a conflict.
    test.git(&["bisect", "start", "--no-checkout"]);
    scene.refresh();
    scene.click("edit-result");
    write_result(&mut scene, "mine\n");
    scene.click("abort");
    assert!(!test.git(&["status", "--porcelain=v2"]).is_empty());
    assert!(!scene.has("abort"), "the search ended");
    assert_eq!(result(&mut scene).as_deref(), Some("mine\n"));
}

#[gpui_kit::test]
fn a_result_keeps_the_format_of_its_file(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    let content = |word: &str| format!("\u{feff}start\r\n{word}\r\nend");
    test.commit_file("a.txt", &content("one"), "Add a file");
    test.git(&["switch", "--create", "feature"]);
    test.commit_file("a.txt", &content("two"), "Write two");
    test.git(&["switch", "main"]);
    test.commit_file("a.txt", &content("three"), "Write three");
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    scene.click("edit-result");
    let text = result(&mut scene).unwrap();
    assert!(!text.contains(['\r', '\u{feff}']), "{text:?}");
    write_result(&mut scene, "start\ntwo\nthree\nend");
    scene.press("cmd-s");
    assert_eq!(
        test.read("a.txt").unwrap(),
        "\u{feff}start\r\ntwo\r\nthree\r\nend"
    );
}

#[gpui_kit::test]
fn the_editor_corrects_incomplete_markers(cx: &mut TestAppContext) {
    let test = branches();
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    let damaged = test.read("a.txt").unwrap().replace(">>>>>>>", "");
    test.write("a.txt", &damaged);
    scene.refresh();
    assert!(!scene.has("mark-as-resolved"));
    scene.click("edit-result");
    assert_eq!(result(&mut scene).as_deref(), Some(&*damaged));
    write_result(&mut scene, "start\ntwo\nend\n");
    scene.press("cmd-s");
    assert!(!scene.is_disabled("mark-as-resolved"));
    // The user can change the text again.
    scene.click("edit-result");
    assert_eq!(result(&mut scene).as_deref(), Some("start\ntwo\nend\n"));
}

#[gpui_kit::test]
fn a_large_file_needs_another_editor(cx: &mut TestAppContext) {
    let test = branches();
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    let conflict = test.read("a.txt").unwrap();
    let rest = EDITABLE_SIZE - conflict.len();
    test.write("a.txt", conflict.clone() + &"\n".repeat(rest));
    scene.refresh();
    assert!(!scene.is_disabled("edit-result"));
    test.write("a.txt", conflict + &"\n".repeat(rest + 1));
    scene.refresh();
    assert!(scene.is_disabled("edit-result"));
}

#[gpui_kit::test]
fn a_line_with_two_carriage_returns_needs_another_editor(cx: &mut TestAppContext) {
    let test = branches();
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    let conflict = test.read("a.txt").unwrap();
    test.write("a.txt", conflict.clone() + "last\r\r\n");
    scene.refresh();
    assert!(scene.is_disabled("edit-result"));
    test.write("a.txt", conflict + "last\r\n");
    scene.refresh();
    assert!(!scene.is_disabled("edit-result"));
}

#[gpui_kit::test]
fn the_next_save_replaces_an_incomplete_file(cx: &mut TestAppContext) {
    let test = branches();
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    scene.click("edit-result");
    write_result(&mut scene, "mine\n");
    let page = scene.page.clone();
    test.write("a.txt", "mi");
    scene.act(|window, cx| {
        let editor = page.read(cx).conflict.as_ref().unwrap().read(cx).editor();
        let editor = editor.unwrap().clone();
        editor.update(cx, |editor, cx| {
            let text = editor.text(cx);
            let error = WriteError::incomplete(b"mi".to_vec());
            editor.finish(&text, Err(error), window, cx);
        });
    });
    scene.refresh();
    assert_eq!(result(&mut scene).as_deref(), Some("mine\n"));
    scene.click("save-result");
    assert!(!scene.has("perform"), "no other app changed the file");
    assert_eq!(test.read("a.txt").unwrap(), "mine\n");
}

#[gpui_kit::test]
fn an_incomplete_file_keeps_the_choices(cx: &mut TestAppContext) {
    let test = branches();
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    scene.click(("accept-incoming", 0_usize));
    // The file ends in the middle of a character.
    fs::write(test.repository().root().join("a.txt"), b"st\xc3").unwrap();
    let page = scene.page.clone();
    scene.act(|window, cx| {
        let conflict = page.read(cx).conflict.clone().unwrap();
        conflict.update(cx, |view, cx| {
            let error = WriteError::incomplete(b"st\xc3".to_vec());
            view.finish_writing(Err(error), window, cx);
        });
    });
    scene.refresh();
    scene.click("mark-as-resolved");
    assert_eq!(test.read("a.txt").unwrap(), "start\ntwo\nend\n");
    assert_eq!(scene.files(), ["Staged a.txt"]);
}

#[gpui_kit::test]
fn a_file_without_a_text_has_no_editor(cx: &mut TestAppContext) {
    let pointer = |digit: &str| {
        let hash = digit.repeat(64);
        format!("version https://git-lfs.github.com/spec/v1\noid sha256:{hash}\nsize 10\n")
    };
    let test = TestRepository::new();
    let commit = |digit: &str| {
        test.write("binary.data", format!("a\0{digit}"));
        test.commit_file("lfs.data", &pointer(digit), "Change the files");
    };
    commit("1");
    test.git(&["switch", "--create", "feature"]);
    commit("2");
    test.git(&["switch", "main"]);
    commit("3");
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    assert_eq!(
        scene.files(),
        ["Conflicts binary.data", "Conflicts lfs.data"]
    );
    for row in 1..=2_usize {
        scene.click(("file", row));
        assert!(scene.has("use-ours"));
        assert!(!scene.has("edit-result"), "row {row}");
    }
}

#[gpui_kit::test]
fn a_button_selects_one_version_of_a_conflict(cx: &mut TestAppContext) {
    let test = branches();
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    assert!(!scene.has("skip"));
    // The user edits the file, and no undo can restore this work.
    let edited = test.read("a.txt").unwrap().replace("start", "START");
    test.write("a.txt", &edited);
    scene.refresh();
    scene.click("use-ours");
    scene.press("enter");
    assert_eq!(
        test.read("a.txt").unwrap(),
        edited,
        "the first focus is on Cancel"
    );

    scene.act(|window, cx| window.right_click(("file", 1_usize), cx));
    scene.act(|window, cx| {
        let mut menu = window.within("popup-menu");
        let command = menu.find_by_label("Use the version of feature");
        let id = command.path().last().cloned().unwrap();
        menu.click(id, cx);
    });
    scene.press("enter");
    assert_eq!(test.read("a.txt").unwrap(), edited);

    scene.click("use-ours");
    scene.click("perform");
    assert_eq!(test.read("a.txt").unwrap(), "start\nthree\nend\n");
    assert!(!scene.is_disabled("continue"));
}

#[gpui_kit::test]
fn an_abort_needs_a_confirmation(cx: &mut TestAppContext) {
    let test = branches();
    let before = test.tip("HEAD");
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    scene.click("abort");
    assert_eq!(scene.files(), ["Conflicts a.txt"]);
    scene.click("perform");
    assert!(scene.files().is_empty());
    assert_eq!(test.tip("HEAD"), before);
    assert_eq!(test.read("a.txt").unwrap(), "start\nthree\nend\n");
}

/// Starts another merge while a question about the first one is open. The agreement of
/// the user must not reach the other merge.
fn agree_during_another_merge(button: &'static str, cx: &mut TestAppContext) {
    let test = branches();
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    scene.click(button);
    // A terminal ends the merge, and starts another one.
    test.git(&["merge", "--abort"]);
    test.git(&["branch", "other", "feature"]);
    test.git(&["commit", "--allow-empty", "--message", "Next"]);
    let merge = test.repository().perform(
        &Operation::Merge {
            source: "other".to_owned(),
            mode: MergeMode::Automatic,
            head: test.repository().head().unwrap(),
        },
        &Control::default(),
    );
    assert!(matches!(merge.result, Ok(Outcome::Interrupted(_))));
    test.write("a.txt", "resolved\n");
    scene.click("perform");
    assert_eq!(test.read("a.txt").as_deref(), Some("resolved\n"));
    assert!(test.repository().status().unwrap().in_progress.is_some());
    assert_eq!(scene.files(), ["Conflicts a.txt"]);
}

#[gpui_kit::test]
fn an_abort_ends_only_the_operation_in_the_window(cx: &mut TestAppContext) {
    agree_during_another_merge("abort", cx);
}

#[gpui_kit::test]
fn a_version_replaces_only_the_conflict_in_the_window(cx: &mut TestAppContext) {
    agree_during_another_merge("use-theirs", cx);
}

#[gpui_kit::test]
fn a_discard_during_a_merge_needs_a_confirmation(cx: &mut TestAppContext) {
    let test = branches();
    test.commit_file("b.txt", LINES, "Add another file");
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    let changed = LINES.replace("one", "ONE").replace("ten", "TEN");
    test.write("b.txt", &changed);
    test.write("new.txt", "new\n");
    scene.refresh();
    assert_eq!(
        scene.files(),
        ["Conflicts a.txt", "Changes b.txt", "Changes new.txt"]
    );

    let page = scene.page.clone();
    scene.press("down");
    scene.click(hunk_button(0, PatchTarget::Discard));
    // A second click before the next drawing reaches the page, not the dialog. It
    // opens no second question.
    scene.act(|window, cx| page.update(cx, |page, cx| page.discard(window, cx)));
    assert_eq!(test.read("b.txt").as_deref(), Some(&*changed));
    scene.press("enter");
    assert!(!scene.has("perform"), "the first focus is on Cancel");
    assert_eq!(test.read("b.txt").as_deref(), Some(&*changed));
    scene.click(hunk_button(0, PatchTarget::Discard));
    scene.click("perform");
    let rest = LINES.replace("ten", "TEN");
    assert_eq!(test.read("b.txt").as_deref(), Some(&*rest));

    scene.act(|window, cx| page.focus_handle(cx).focus(window, cx));
    scene.press("shift-down delete");
    assert_eq!(test.read("new.txt").as_deref(), Some("new\n"));
    scene.click("perform");
    assert_eq!(test.read("b.txt").as_deref(), Some(LINES));
    assert_eq!(test.read("new.txt"), None);
    assert_eq!(scene.files(), ["Conflicts a.txt"]);
}

#[gpui_kit::test]
fn a_conflict_with_a_deleted_file_has_two_versions(cx: &mut TestAppContext) {
    let test = branches();
    test.git(&["rm", "--quiet", "a.txt"]);
    test.commit("Remove the file");
    let mut scene = Scene::open(&test, cx);
    merge(&mut scene);
    assert_eq!(scene.selected(), ["Conflicts a.txt"]);
    assert!(!scene.has("mark-as-resolved"));
    scene.click("use-theirs");
    scene.click("perform");
    assert_eq!(test.read("a.txt").unwrap(), "start\ntwo\nend\n");
}

#[gpui_kit::test]
fn a_rebase_can_leave_out_a_commit(cx: &mut TestAppContext) {
    let test = branches();
    test.git(&["switch", "feature"]);
    let mut scene = Scene::open(&test, cx);
    rebase(&mut scene);
    assert_eq!(scene.files(), ["Conflicts a.txt"]);
    scene.click("skip");
    scene.press("enter");
    assert_eq!(
        scene.files(),
        ["Conflicts a.txt"],
        "the first focus is on Cancel"
    );
    scene.click("skip");
    scene.click("perform");
    assert!(scene.files().is_empty());
    assert_eq!(test.tip("feature"), test.tip("main"));
}

#[gpui_kit::test]
fn patches_have_their_own_steps(cx: &mut TestAppContext) {
    let test = branches();
    test.start_patches("main..feature");
    let mut scene = Scene::open(&test, cx);
    assert_eq!(scene.files(), ["Conflicts a.txt"]);
    assert!(scene.is_disabled("continue"));
    scene.click("use-theirs");
    scene.click("perform");
    scene.click("continue");
    assert!(scene.files().is_empty());
    assert_eq!(
        subject(&test),
        test.git(&["log", "-1", "--format=%s", "feature"])
    );
    assert_eq!(test.read("a.txt").unwrap(), "start\ntwo\nend\n");

    test.git(&["reset", "--hard", "HEAD~1"]);
    let before = test.tip("main");
    test.start_patches("main..feature");
    scene.refresh();
    scene.click("skip");
    scene.click("perform");
    assert!(scene.files().is_empty());
    assert!(!scene.has("skip"));
    assert_eq!(test.tip("main"), before);
}

#[gpui_kit::test]
fn a_refused_patch_needs_staged_changes(cx: &mut TestAppContext) {
    let test = branches();
    test.start_patches("main..feature");
    // Without a merge, Git leaves the files as they were.
    test.git(&["checkout", "HEAD", "--", "a.txt"]);
    let mut scene = Scene::open(&test, cx);
    assert!(scene.files().is_empty());
    assert!(scene.is_disabled("continue"));
    test.write("a.txt", "by hand\n");
    scene.refresh();
    assert!(scene.is_disabled("continue"));
    scene.press("cmd-a space");
    assert!(!scene.is_disabled("continue"));
    scene.click("continue");
    assert!(!scene.has("continue"));
    assert_eq!(test.read("a.txt").unwrap(), "by hand\n");
}

/// Returns the text below the title of the operation.
fn explanation(scene: &mut Scene<'_>) -> String {
    let (page, model) = (scene.page.clone(), scene.model.clone());
    scene.act(|_, cx| {
        let snapshot = model.read(cx).snapshot().unwrap();
        page.read(cx).explanation(snapshot)
    })
}

/// Performs an operation, and waits for its end.
fn perform(scene: &mut Scene<'_>, operation: Operation) {
    let model = scene.model.clone();
    scene.act(|_, cx| model.update(cx, |model, cx| model.perform(operation, cx)));
}

/// Returns a repository with a branch `feature` that adds `b.txt` in its second commit.
/// The first commit causes a conflict in `a.txt` if `has_conflict` is `true`.
fn two_commits(has_conflict: bool) -> TestRepository {
    let test = TestRepository::new();
    test.commit_file("a.txt", "one\n", "Add a");
    test.git(&["switch", "--create", "feature"]);
    test.commit_file(
        if has_conflict { "a.txt" } else { "c.txt" },
        "two\n",
        "First",
    );
    test.commit_file("b.txt", "two\n", "Second");
    test.git(&["switch", "main"]);
    test.commit_file("a.txt", "three\n", "Change a");
    test
}

#[gpui_kit::test]
fn a_rebase_tries_a_refused_commit_again(cx: &mut TestAppContext) {
    let test = two_commits(true);
    test.git(&["switch", "feature"]);
    let mut scene = Scene::open(&test, cx);
    rebase(&mut scene);
    scene.click("use-theirs");
    scene.click("perform");
    assert_eq!(explanation(&mut scene), "All conflicts are resolved.");
    test.write("b.txt", "mine\n");
    scene.click("continue");
    let text = explanation(&mut scene);
    // The reason of Git names the file.
    assert!(text.contains("overwritten by merge: b.txt."), "{text}");
    assert!(
        text.contains("Remove the cause, and click Continue"),
        "{text}"
    );

    // A restart of the app forgets the reason.
    let mut scene = Scene::open(&test, scene.cx);
    let text = explanation(&mut scene);
    assert!(text.starts_with("Git did not apply the commit."), "{text}");
    fs::remove_file(test.repository().root().join("b.txt")).unwrap();
    scene.click("continue");
    assert!(!scene.has("continue"));
    assert_eq!(subject(&test), "Second");
}

#[gpui_kit::test]
fn a_sequence_leaves_out_a_refused_commit(cx: &mut TestAppContext) {
    let test = two_commits(false);
    test.write("b.txt", "mine\n");
    let mut scene = Scene::open(&test, cx);
    let ids = ["feature~1", "feature"].map(|name| test.tip(name)).to_vec();
    let head = test.repository().head().unwrap();
    perform(&mut scene, Operation::CherryPick { ids, head });
    let text = explanation(&mut scene);
    assert!(text.contains("overwritten by merge: b.txt."), "{text}");
    assert!(
        text.contains("Continue and Skip leave the commit out."),
        "{text}"
    );
    let mut scene = Scene::open(&test, scene.cx);
    let text = explanation(&mut scene);
    assert!(
        text.starts_with("Git did not apply the next commit."),
        "{text}"
    );
    fs::remove_file(test.repository().root().join("b.txt")).unwrap();
    scene.click("continue");
    assert_eq!(subject(&test), "First", "Git leaves out the commit");
}

#[gpui_kit::test]
fn a_commit_without_changes_has_a_way_out(cx: &mut TestAppContext) {
    let test = two_commits(true);
    let mut scene = Scene::open(&test, cx);
    let ids = vec![test.tip("feature~1")];
    let head = test.repository().head().unwrap();
    perform(&mut scene, Operation::CherryPick { ids, head });
    scene.click("use-ours");
    scene.click("perform");
    let text = explanation(&mut scene);
    assert!(
        text.contains("click Skip to leave the commit out"),
        "{text}"
    );
    assert!(scene.is_disabled("continue"));
    scene.click("skip");
    scene.click("perform");
    assert!(!scene.has("skip"));

    test.git(&["switch", "feature"]);
    scene.refresh();
    rebase(&mut scene);
    scene.click("use-ours");
    scene.click("perform");
    let text = explanation(&mut scene);
    assert!(
        text.contains("click Continue to leave the commit out"),
        "{text}"
    );
    scene.click("continue");
    assert!(!scene.has("continue"));
    assert_eq!(
        test.git(&["rev-list", "--count", "main..feature"]).trim(),
        "1"
    );
}

#[gpui_kit::test]
fn the_page_shows_the_conflict_of_the_next_commit(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    let write_both = |text: &str| {
        test.commit_file("a.txt", text, "Change a");
        test.commit_file("b.txt", text, "Change b");
    };
    write_both("one\n");
    test.git(&["switch", "--create", "feature"]);
    write_both("two\n");
    test.git(&["switch", "main"]);
    write_both("three\n");
    test.git(&["switch", "feature"]);
    test.write("c.txt", "mine\n");
    let mut scene = Scene::open(&test, cx);
    // Another app removes the selected file, so the list has no selected file.
    fs::remove_file(test.repository().root().join("c.txt")).unwrap();
    scene.refresh();
    assert!(scene.files().is_empty());

    rebase(&mut scene);
    assert_eq!(scene.selected(), ["Conflicts a.txt"]);
    scene.click("use-theirs");
    scene.click("perform");
    assert_eq!(scene.selected(), ["Staged a.txt"]);
    scene.click("continue");
    assert_eq!(scene.selected(), ["Conflicts b.txt"]);
    assert!(scene.has("use-theirs"));
    // The keys that meant the previous file change nothing.
    let state = test.git(&["status", "--porcelain"]);
    scene.press("backspace space");
    assert_eq!(test.git(&["status", "--porcelain"]), state);
}

#[gpui_kit::test]
fn a_commit_of_the_user_completes_a_step(cx: &mut TestAppContext) {
    let test = two_commits(true);
    let mut scene = Scene::open(&test, cx);
    let ids = ["feature~1", "feature"].map(|name| test.tip(name)).to_vec();
    let head = test.repository().head().unwrap();
    perform(&mut scene, Operation::CherryPick { ids, head });
    let commit = |scene: &mut Scene<'_>| {
        test.commit_file("a.txt", "both\n", "By hand");
        scene.refresh();
        assert_eq!(explanation(scene), "All conflicts are resolved.");
        scene.click("continue");
        assert!(!scene.has("continue"));
        assert_eq!(subject(&test), "Second");
    };
    commit(&mut scene);
    test.git(&["reset", "--hard", "HEAD~2"]);
    test.git(&["switch", "feature"]);
    scene.refresh();
    rebase(&mut scene);
    commit(&mut scene);
}

#[gpui_kit::test]
fn a_rebase_can_stop_for_the_changes_of_the_user(cx: &mut TestAppContext) {
    let test = two_commits(false);
    test.git(&["switch", "feature"]);
    let mut scene = Scene::open(&test, cx);
    let step = |name: &str, action| RebaseStep {
        action,
        id: test.tip(name),
        message: None,
    };
    let steps = vec![
        step("feature~1", RebaseAction::Edit),
        step("feature", RebaseAction::Pick),
    ];
    let head = test.repository().head().unwrap();
    let base = Some(test.tip("feature~2"));
    perform(&mut scene, Operation::RebaseCommits { base, steps, head });
    let text = explanation(&mut scene);
    assert!(text.starts_with("Change the commit"), "{text}");
    test.write("c.txt", "changed\n");
    test.git(&["add", "c.txt"]);
    scene.refresh();
    assert_eq!(explanation(&mut scene), text);
    scene.click("continue");
    assert_eq!(test.git(&["show", "feature~1:c.txt"]).trim(), "changed");
}

#[gpui_kit::test]
fn the_page_explains_why_patches_have_no_undo(cx: &mut TestAppContext) {
    let test = two_commits(false);
    test.commit_file("b.txt", "mine\n", "Add b");
    test.start_patches("main..feature");
    let mut scene = Scene::open(&test, cx);
    assert!(!explanation(&mut scene).contains("undo"));
    test.git(&["reset"]);
    scene.refresh();
    let text = explanation(&mut scene);
    assert!(text.contains("You cannot undo the patches"), "{text}");
}

/// Changes the width of the window, and draws it again.
fn resize(scene: &mut Scene<'_>, width: f32) {
    let window = scene.window;
    scene
        .cx
        .simulate_window_resize(window, size(px(width), px(700.)));
    // The view reads the names again after it knows its width.
    scene.act(|_, _| {});
    scene.act(|_, _| {});
}

#[gpui_kit::test]
fn long_names_and_lines_leave_space_for_the_buttons(cx: &mut TestAppContext) {
    let names = [
        "release/tide-tables-for-all-harbors",
        "feat/ten-samples-in-each-hour",
    ];
    let test = TestRepository::new();
    let long = "word ".repeat(200);
    test.commit_file("a.txt", &format!("{long}\none\n"), "Add a");
    test.git(&["switch", "--create", names[1]]);
    test.commit_file("a.txt", &format!("{long}\ntwo\n"), "Write two");
    test.git(&["switch", "--create", names[0], "main"]);
    test.commit_file("a.txt", &format!("{long}\nthree\n"), "Write three");
    let mut scene = Scene::open(&test, cx);
    let head = test.repository().head().unwrap();
    let source = names[1].to_owned();
    let mode = MergeMode::Automatic;
    perform(&mut scene, Operation::Merge { source, mode, head });
    let ends = |scene: &mut Scene<'_>, width: f32| {
        resize(scene, width);
        scene.act(|window, _| {
            let last = window.find(("accept-both", 0_usize)).bounds().right();
            let theirs = window.find("use-theirs").bounds().right();
            last.max(theirs).as_f32()
        })
    };
    // The page has the first width in the smallest window. The letters of the tests are wider
    // than the ones of macOS there.
    for (width, tolerance) in [(712., 10.), (1_000., 0.), (1_400., 0.)] {
        let end = ends(&mut scene, width);
        assert!(
            end <= width + tolerance,
            "a button ends at {end} of {width}"
        );
    }
    scene.click(("accept-incoming", 0_usize));
    resize(&mut scene, 712.);
    assert!(!scene.is_disabled("mark-as-resolved"), "the choice stays");
}

#[gpui_kit::test]
fn a_clean_branch_shows_the_next_step(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    test.commit_file("a.txt", "one\n", "Add a file");
    let mut scene = Scene::open(&test, cx);
    let labels = |scene: &mut Scene<'_>| ["push", "pull", "fetch"].map(|id| scene.has(id));
    // A repository without a remote has no server to exchange commits with.
    assert_eq!(labels(&mut scene), [false, false, false]);
    test.add_origin();
    scene.refresh();
    assert_eq!(labels(&mut scene), [true, false, false]);
    test.git(&["push", "--set-upstream", "origin", "main"]);
    scene.refresh();
    assert_eq!(labels(&mut scene), [false, false, true]);
    test.commit_file("a.txt", "two\n", "Change the file");
    scene.refresh();
    assert_eq!(labels(&mut scene), [true, false, false]);
    test.git(&["push"]);
    test.git(&["reset", "--hard", "HEAD~1"]);
    scene.refresh();
    assert_eq!(labels(&mut scene), [false, true, false]);
    assert!(scene.is_disabled("commit"));
}

#[gpui_kit::test]
fn a_row_describes_its_change(cx: &mut TestAppContext) {
    let test = repository();
    test.write("new.txt", "new\n");
    let mut scene = Scene::open(&test, cx);
    for label in ["Modified, src/c.txt", "Untracked, new.txt"] {
        assert!(scene.act(|window, _| window.try_find_by_label(label).is_some()));
    }
    let row = scene.cx.read(|cx| {
        let page = scene.page.read(cx);
        page.shown.clone().unwrap()
    });
    assert_eq!(row.mark, super::Mark::Change(ChangeKind::Modified));
    assert_eq!(row.key.section, Section::Unstaged);
}

#[gpui_kit::test]
fn a_missing_name_prevents_a_commit(cx: &mut TestAppContext) {
    let test = repository();
    test.git(&["add", "a.txt"]);
    // The tests of the engine define the name with these variables.
    let git = testing::git()
        .with_env("GIT_CONFIG_VALUE_0", "")
        .with_env("GIT_CONFIG_VALUE_1", "");
    let repository = Repository::open(&git, test.repository().root()).unwrap();
    let mut scene = Scene::open_repository(&repository, cx);
    scene.press("cmd-enter");
    scene.write("Change a");
    assert!(scene.is_disabled("commit"));
    scene.press("cmd-enter");
    assert_eq!(subject(&test), "Add files");
    scene.click("copy-identity");
    let copied = scene.cx.read_from_clipboard().and_then(|item| item.text());
    assert!(copied.unwrap().starts_with("git config --global user.name"));
}

#[gpui_kit::test]
fn a_long_list_follows_the_keyboard(cx: &mut TestAppContext) {
    let test = TestRepository::new();
    test.commit_file("a.txt", "one\n", "Add a file");
    for number in 0..200 {
        test.write(&format!("files/{number:03}.txt"), "text\n");
    }
    let mut scene = Scene::open(&test, cx);
    let last = "Untracked, files/199.txt";
    let is_drawn =
        |scene: &mut Scene<'_>| scene.act(|window, _| window.try_find_by_label(last).is_some());
    assert!(!is_drawn(&mut scene));
    scene.press("end");
    assert_eq!(scene.selected(), ["Changes files/199.txt"]);
    assert!(is_drawn(&mut scene));
    scene.press("cmd-a space");
    assert_eq!(staged(&test).len(), 200);
}

#[gpui_kit::test]
fn a_click_reaches_the_files_that_the_user_sees(cx: &mut TestAppContext) {
    let test = repository();
    let mut scene = Scene::open(&test, cx);
    // The other files disappear or appear before the click.
    test.git(&["checkout", "--quiet", "b.txt"]);
    test.write("new.txt", "new\n");
    let change = |scene: &mut Scene<'_>, id: ElementId| {
        let snapshot = Snapshot::read(test.repository()).unwrap();
        let (page, model) = (scene.page.clone(), scene.model.clone());
        scene.act(|window, cx| {
            let position = window.find(id).bounds().center();
            model.update(cx, |model, _| model.set_snapshot(snapshot));
            page.update(cx, |page, cx| page.update_rows(cx));
            click(position, MouseButton::Left, window, cx);
        });
    };
    change(&mut scene, ("file", 2_usize).into());
    assert_eq!(scene.selected(), ["Changes a.txt"]);

    test.write("other.txt", "new\n");
    change(&mut scene, "stage-all".into());
    assert_eq!(staged(&test), ["a.txt", "new.txt", "src/c.txt"]);
}

#[gpui_kit::test]
fn a_click_reaches_the_lines_that_the_user_sees(cx: &mut TestAppContext) {
    let test = repository();
    let mut scene = Scene::open(&test, cx);
    test.write("a.txt", LINES.replace("two", "TWO"));
    let target = DiffTarget::Unstaged {
        path: "a.txt".into(),
    };
    let file = test
        .repository()
        .diff(&target, DiffOptions::default())
        .unwrap();
    let page = scene.page.clone();
    scene.act(|window, cx| {
        let button = window.find(hunk_button(0, PatchTarget::Discard));
        let position = button.bounds().center();
        let diff = page.read(cx).diff.clone();
        let targets = vec![PatchTarget::Discard, PatchTarget::Stage];
        diff.update(cx, |diff, cx| diff.set_file(file, targets, cx));
        click(position, MouseButton::Left, window, cx);
    });
    assert_eq!(test.read("a.txt").unwrap(), LINES.replace("two", "TWO"));
}
