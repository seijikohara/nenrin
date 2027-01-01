//! The question before the undo of an operation that ended together with the app.
//!
//! Nothing shows which changes come from the operation, and which ones the user made
//! later. The dialog therefore shows everything that the undo changes.

use std::{path::PathBuf, rc::Rc};

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, TestSupportExt as _, Window,
    component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex},
    div, relative, text,
};
use nenrin_git::{Error, JournalEntry, MovedReference, ReferenceKind, UndoPreview};

use super::{FirstFocus, Style, open};
use crate::{
    format,
    model::{RepositoryEvent, RepositoryModel},
    theme::{BODY, CAPTION},
    ui::{
        elements::{button_caption, button_code, caption, reading},
        notices,
    },
};

const EXPLANATION: &str = "Nenrin stopped before it recorded the result of the operation. \
                           The restore changes everything in the list. The list also contains \
                           the work that you did there after the operation. \
                           ⇧⌘Z returns to the current state until you start the next operation.";
/// The number of files that each part of the list contains.
const FILE_LIMIT: usize = 10;

/// The changes that the undo makes.
enum State {
    Reading,
    Known(UndoPreview),
    Failed(SharedString),
}

struct Restore {
    model: Entity<RepositoryModel>,
    /// The number of the operation.
    id: u64,
    state: State,
    _reading: Task<()>,
    _events: Subscription,
}

/// Reverses an operation. The function asks first if the operation ended together with
/// the app.
pub fn undo(
    entry: &JournalEntry,
    model: &Entity<RepositoryModel>,
    window: &mut Window,
    cx: &mut App,
) {
    if entry.is_unfinished {
        restore(entry, model, window, cx);
    } else {
        model.update(cx, |model, cx| model.undo(entry.id, cx));
    }
}

/// Shows what the undo of an operation changes, and asks whether to continue.
pub fn restore(
    entry: &JournalEntry,
    model: &Entity<RepositoryModel>,
    window: &mut Window,
    cx: &mut App,
) {
    // The message offers the same dialog, and it can cover the buttons in a small window. Its
    // own button calls the function, so the message is not available before the end.
    window.defer(cx, notices::forget_undo);
    let title = format!("Restore the state before “{}”?", entry.title);
    let style = Style::new(title, "Restore");
    let (id, model) = (entry.id, model.clone());
    let content = cx.new(|cx| Restore::new(&model, id, cx));
    let read = {
        let content = content.clone();
        Rc::new(move |cx: &App| match &content.read(cx).state {
            State::Reading => Err(SharedString::default()),
            State::Failed(problem) => Err(problem.clone()),
            State::Known(_) => Ok(Vec::new()),
        })
    };
    let style = Rc::new(move |_: &App| style.clone());
    let undo = move |_, cx: &mut App| model.update(cx, |model, cx| model.undo(id, cx));
    let focus = FirstFocus::Perform;
    open(style, content, read, focus, undo, window, cx);
}

impl Restore {
    fn new(model: &Entity<RepositoryModel>, id: u64, cx: &mut Context<Self>) -> Self {
        // The user can change the repository while the dialog is open.
        let events = cx.subscribe(model, |this, _, event, cx| {
            if matches!(event, RepositoryEvent::Refreshed) {
                this.read(cx);
            }
        });
        let mut this = Self {
            model: model.clone(),
            id,
            state: State::Reading,
            _reading: Task::ready(()),
            _events: events,
        };
        this.read(cx);
        this
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let repository = self.model.read(cx).repository().clone();
        let id = self.id;
        let reading = cx.background_spawn(async move { repository.preview_undo(id) });
        self._reading = cx.spawn(async move |this, cx| {
            let result = reading.await;
            // The user can close the dialog.
            let _ = this.update(cx, |this, cx| {
                this.state = match result {
                    Ok(preview) => State::Known(preview),
                    Err(error) => State::Failed(explain(&error).into()),
                };
                cx.notify();
            });
        });
    }
}

/// Explains why the restore is not possible.
fn explain(error: &Error) -> String {
    format!(
        "Nenrin cannot restore the state. {}",
        notices::sentence(&error.to_string())
    )
}

impl Render for Restore {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = v_flex()
            .gap_4()
            .text_size(BODY)
            .child(div().line_height(relative(1.5)).child(text!(EXPLANATION)));
        match &self.state {
            State::Reading => content.child(reading("Reading the changes…", cx)),
            // The dialog shows the problem below the content.
            State::Failed(_) => content,
            State::Known(preview) => content.children(sections(preview, cx)),
        }
    }
}

/// Returns the parts of the list. Each part has a title.
fn sections(preview: &UndoPreview, cx: &App) -> Vec<AnyElement> {
    let UndoPreview {
        position,
        renamed_branch,
        references,
        deleted_files,
        changed_files,
        staged_files,
        stashes,
    } = preview;
    let mut sections = Vec::new();
    if let Some((current, target)) = position {
        let text = format!("{current} → {target}");
        sections.push(section("Current branch", [row(text, None, cx)], cx));
    }
    if let Some((current, target)) = renamed_branch {
        let text = format!("{current} → {target}");
        sections.push(section("Name of a branch", [row(text, None, cx)], cx));
    }
    if !references.is_empty() {
        let rows = references.iter().map(|it| reference_row(it, cx));
        sections.push(section("Branches and tags", rows, cx));
    }
    // The deleted files are the most important ones for the user.
    let deleted = sentence_about(deleted_files.len(), "file", ["is deleted", "are deleted"]);
    let changed = sentence_about(changed_files.len(), "file", ["changes", "change"]);
    let staged = format::count(staged_files.len(), "file");
    let staged = format!("The staged version of {staged} changes");
    let files = [
        (deleted, deleted_files),
        (changed, changed_files),
        (staged, staged_files),
    ];
    let files = files.into_iter().filter(|(_, files)| !files.is_empty());
    sections.extend(files.map(|(title, files)| file_section(title, files, cx)));
    if *stashes > 0 {
        let title = sentence_about(*stashes, "stash", ["returns", "return"]);
        sections.push(section(title, [], cx));
    }
    if sections.is_empty() {
        let title = "The repository is already in this state";
        sections.push(section(title, [], cx));
    }
    sections
}

/// Lists the first files.
fn file_section(title: String, files: &[PathBuf], cx: &App) -> AnyElement {
    let rest = files.len().saturating_sub(FILE_LIMIT);
    let rows = files.iter().take(FILE_LIMIT);
    let rows = rows.map(|file| row(file.display().to_string(), None, cx));
    let rest = (rest > 0).then(|| caption(others(rest, "file"), cx).into_any_element());
    section(title, rows.chain(rest), cx)
}

fn section(
    title: impl Into<SharedString>,
    rows: impl IntoIterator<Item = AnyElement>,
    cx: &App,
) -> AnyElement {
    let title = title.into();
    let rows: Vec<_> = rows.into_iter().collect();
    let list = (!rows.is_empty()).then(|| {
        v_flex()
            .gap_1p5()
            .pl_3()
            .border_l_2()
            .border_color(cx.theme().border)
            .children(rows)
    });
    v_flex()
        .id(title.clone())
        .test_support()
        .role(Role::List)
        .aria_label(title.clone())
        .gap_1p5()
        .child(div().font_medium().child(title))
        .children(list)
        .into_any_element()
}

/// Returns a sentence with the form of the verb for the number.
fn sentence_about(number: usize, noun: &str, [singular, plural]: [&str; 2]) -> String {
    let verb = if number == 1 { singular } else { plural };
    format!("{} {verb}", format::count(number, noun))
}

/// Describes the number of the elements that a list leaves out.
fn others(number: usize, noun: &str) -> String {
    format!("and {}", format::count(number, &format!("other {noun}")))
}

/// Shows a name, and an explanation below it.
fn row(name: impl Into<SharedString>, details: Option<Details<'_>>, cx: &App) -> AnyElement {
    let name = name.into();
    let details = details.unwrap_or_default();
    let others = (details.others > 0).then(|| others(details.others, "commit"));
    let label = [name.as_ref(), &details.text].into_iter();
    let label = label
        .chain(details.subjects.iter().map(String::as_str))
        .chain(others.as_deref());
    let label: Vec<_> = label.filter(|text| !text.is_empty()).collect();
    let subjects = details.subjects.iter().map(|subject| {
        h_flex()
            .gap_2()
            .text_size(CAPTION)
            .child("•")
            .child(div().flex_1().min_w_0().truncate().child(subject.clone()))
    });
    v_flex()
        .id(name.clone())
        .test_support()
        .role(Role::ListItem)
        .aria_label(label.join(", "))
        .min_w_0()
        .gap_0p5()
        .child(button_code(name, cx).text_size(CAPTION))
        .children((!details.text.is_empty()).then(|| button_caption(details.text, cx)))
        .children(subjects)
        .children(others.map(|others| button_caption(others, cx)))
        .into_any_element()
}

/// The explanation of a branch or a tag.
#[derive(Default)]
struct Details<'a> {
    text: String,
    /// The descriptions of the newest commits that the name loses.
    subjects: &'a [String],
    /// The number of the commits without a description.
    others: usize,
}

/// Shows where a branch or a tag moves, and which commits it loses.
fn reference_row(reference: &MovedReference, cx: &App) -> AnyElement {
    let MovedReference {
        kind,
        name,
        current,
        target,
        removed_commits,
        subjects,
    } = reference;
    let mut text = match (current, target) {
        (Some(current), Some(target)) => format!("{} → {}", current.short(), target.short()),
        (Some(current), None) => format!("{} → deleted", current.short()),
        (None, Some(target)) => format!("returns to {}", target.short()),
        (None, None) => String::new(),
    };
    if *removed_commits > 0 {
        let verbs = match (kind, target) {
            (ReferenceKind::Branch, Some(_)) => ["leaves the branch", "leave the branch"],
            (ReferenceKind::Tag, Some(_)) => ["leaves the tag", "leave the tag"],
            _ => ["has no other branch or tag", "have no other branch or tag"],
        };
        let sentence = sentence_about(*removed_commits, "commit", verbs);
        text = format!("{text}. {sentence}");
    }
    let name = match kind {
        ReferenceKind::Branch => name.clone(),
        ReferenceKind::Tag => format!("{name} (tag)"),
        ReferenceKind::DetachedHead => "Commit without a branch".to_owned(),
    };
    let details = Details {
        text,
        subjects,
        others: removed_commits.saturating_sub(subjects.len()),
    };
    row(name, Some(details), cx)
}

#[cfg(test)]
mod tests {
    use gpui_kit::{TestAppContext, px, size};
    use nenrin_git::{
        MergeMode, Operation,
        testing::{TestRepository, proceed},
    };

    use crate::ui::dialogs::testing::TestWindow;

    /// The smallest size of the window.
    const SMALL_WINDOW: (f32, f32) = (960., 600.);

    fn merge(test: &TestRepository) -> Operation {
        Operation::Merge {
            source: "feature".to_owned(),
            mode: MergeMode::Automatic,
            head: test.repository().head().unwrap(),
        }
    }

    /// Creates a repository in which the app ended during a merge.
    fn unfinished_merge() -> TestRepository {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Start");
        test.git(&["switch", "--create", "feature"]);
        test.commit_file("b.txt", "two\n", "Add a file");
        test.git(&["switch", "main"]);
        test.perform_unrecorded(&merge(&test));
        test
    }

    /// Creates a repository in which the app ended during a merge with a conflict.
    fn unfinished_conflict() -> TestRepository {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Start");
        test.git(&["switch", "--create", "feature"]);
        test.commit_file("a.txt", "two\n", "Change the file");
        test.git(&["switch", "main"]);
        test.commit_file("a.txt", "three\n", "Change the file differently");
        test.perform_unrecorded(&merge(&test));
        test
    }

    #[gpui_kit::test]
    fn the_window_offers_the_state_before_an_unfinished_operation(cx: &mut TestAppContext) {
        let test = unfinished_merge();
        let mut window = TestWindow::new(test.repository(), cx);
        window.click("Restore…");
        assert!(!window.has("Restore…"), "the message disappears");
        assert!(test.read("b.txt").is_some(), "the user has not agreed yet");
        window.click("Restore");
        assert_eq!(test.read("b.txt"), None);
        window.press("shift-cmd-z");
        assert!(test.read("b.txt").is_some());
        // The state can still contain later work, so the question appears again.
        window.press("cmd-z");
        assert!(test.read("b.txt").is_some());
        window.click("Restore");
        assert_eq!(test.read("b.txt"), None);
        assert!(!window.has("Restore…"), "the message appears once");
    }

    #[gpui_kit::test]
    fn the_undo_command_asks_before_it_restores(cx: &mut TestAppContext) {
        let test = unfinished_merge();
        let mut window = TestWindow::new(test.repository(), cx);
        assert!(window.has("Restore…"));
        window.press("cmd-z");
        assert!(window.has("Restore"));
        assert!(
            !window.has("Restore…"),
            "the message offers the same dialog"
        );
        window.press("escape");
        assert!(!window.has("Restore"));
        window.click("Undo: Merge feature into main");
        assert!(window.has("Restore"));
        window.press("escape");
        assert!(test.read("b.txt").is_some());
        window.press("cmd-z");
        window.press("enter");
        assert_eq!(test.read("b.txt"), None);
    }

    #[gpui_kit::test]
    fn the_dialog_shows_all_changes(cx: &mut TestAppContext) {
        let test = unfinished_merge();
        let start = test.tip("main~1").short();
        for number in 1..=6 {
            let name = format!("later {number}.txt");
            test.commit_file(&name, "later\n", &format!("Later work {number}"));
        }
        for number in 1..=4 {
            test.write(&format!("new {number}.txt"), "new\n");
        }
        test.git(&["add", "--all"]);
        let main = test.tip("main").short();
        let mut window = TestWindow::new(test.repository(), cx);
        window.press("cmd-z");
        assert!(window.has("11 files are deleted"));
        assert!(window.has("Branches and tags"));
        // The merge added one more commit.
        let label = format!(
            "main, {main} → {start}. 7 commits leave the branch, Later work 6, Later work 5, \
             Later work 4, Later work 3, Later work 2, and 2 other commits"
        );
        assert!(window.has(&label), "{label}");
        assert!(window.is_enabled("Restore"));
        window.click("Restore");
        assert_eq!(test.tip("main").short(), start);
        window.press("shift-cmd-z");
        assert_eq!(test.tip("main").short(), main);
        assert!(test.read("new 1.txt").is_some());
    }

    #[gpui_kit::test]
    fn the_dialog_separates_the_kinds_of_files(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        for number in 1..=12 {
            test.write(&format!("old {number}.txt"), "one\n");
        }
        test.git(&["add", "--all"]);
        test.commit("Start");
        test.git(&["switch", "--create", "feature"]);
        test.commit_file("b.txt", "two\n", "Add a file");
        test.git(&["switch", "main"]);
        test.write("notes.txt", "notes\n");
        test.perform_unrecorded(&merge(&test));
        for number in 1..=12 {
            test.write(&format!("old {number}.txt"), "later\n");
        }
        test.git(&["add", "--all"]);
        let mut window = TestWindow::new(test.repository(), cx);
        window.press("cmd-z");
        let titles = [
            "1 file is deleted",
            "12 files change",
            "The staged version of 1 file changes",
        ];
        let tops = titles.map(|title| window.find(title).unwrap().bounds().top());
        assert!(tops.is_sorted(), "{tops:?}");
        for name in ["b.txt", "old 1.txt", "notes.txt"] {
            assert!(window.has(name), "{name}");
        }
        // The list contains the first ten names.
        assert!(!window.has("old 9.txt"));
        window.click("Restore");
        assert_eq!(test.read("b.txt"), None);
        assert_eq!(test.read("notes.txt").as_deref(), Some("notes\n"));
    }

    #[gpui_kit::test]
    fn the_dialog_shows_a_position_and_a_stash(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Start");
        test.git(&["branch", "other"]);
        test.write("a.txt", "work\n");
        test.git(&["stash", "push"]);
        let id = test.tip("stash@{0}");
        test.perform_unrecorded(&Operation::DropStash { id });
        let mut window = TestWindow::new(test.repository(), cx);
        window.press("cmd-z");
        assert!(window.has("1 stash returns"));
        window.click("Restore");
        test.perform_unrecorded(&Operation::SwitchBranch {
            name: "other".to_owned(),
        });
        let mut window = TestWindow::new(test.repository(), cx);
        window.press("cmd-z");
        assert!(window.has("other → main"));
        assert!(!window.has("Branches and tags"));
        window.click("Restore");
        assert_eq!(test.git(&["branch", "--show-current"]).trim(), "main");
    }

    #[gpui_kit::test]
    fn the_dialog_explains_why_no_restore_is_possible(cx: &mut TestAppContext) {
        let test = unfinished_merge();
        // The first reading defines the state that a redo returns to.
        test.repository().journal().unwrap();
        test.write("b.txt", "later\n");
        let mut window = TestWindow::new(test.repository(), cx);
        window.press("cmd-z");
        assert!(!window.is_enabled("Restore"));
        window.press("enter");
        assert_eq!(test.read("b.txt").as_deref(), Some("later\n"));
        window.press("escape");

        let test = unfinished_conflict();
        let mut window = TestWindow::new(test.repository(), cx);
        window.press("cmd-z");
        assert!(!window.is_enabled("Restore"));
    }

    #[gpui_kit::test]
    fn no_restore_replaces_a_commit_that_nenrin_did_not_make(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Start");
        test.git(&["branch", "other"]);
        test.write("a.txt", "two\n");
        test.git(&["add", "a.txt"]);
        test.perform_unrecorded(&Operation::Commit {
            message: "Mine".to_owned(),
            amends: false,
            head: test.repository().head().unwrap(),
        });
        test.git(&["switch", "other"]);
        let mut window = TestWindow::new(test.repository(), cx);
        assert!(!window.has("Restore…"), "Nenrin offers no restore");
        window.press("cmd-z");
        assert!(!window.is_enabled("Restore"));
        window.press("enter");
        assert_eq!(test.git(&["branch", "--show-current"]).trim(), "other");
        assert_eq!(test.read("a.txt").as_deref(), Some("one\n"));
    }

    #[gpui_kit::test]
    fn the_message_about_the_last_step_leads_to_the_dialog(cx: &mut TestAppContext) {
        let test = unfinished_conflict();
        let mut window = TestWindow::new(test.repository(), cx);
        assert!(!window.has("Restore…"), "Git waits for the user");
        test.write("a.txt", "both\n");
        test.git(&["add", "a.txt"]);
        let head = test.tip("main");
        let step = proceed(test.repository());
        window.open(|model, _, cx| model.update(cx, |model, cx| model.perform(step, cx)));
        assert_ne!(test.tip("main"), head);
        window.click("Restore…");
        assert_ne!(test.tip("main"), head, "the user has not agreed yet");
        window.click("Restore");
        assert_eq!(test.tip("main"), head);
    }

    #[gpui_kit::test]
    fn a_long_list_keeps_the_buttons_in_the_window(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        let names: Vec<_> = (1..=40).map(|number| format!("topic-{number}")).collect();
        for name in &names {
            test.git(&["branch", name]);
        }
        test.perform_unrecorded(&Operation::DeleteBranches { names });
        let mut window = TestWindow::new(test.repository(), cx);
        let (width, height) = SMALL_WINDOW;
        window.cx.simulate_resize(size(px(width), px(height)));
        window.press("cmd-z");
        for label in ["Restore", "Cancel"] {
            let bounds = window.find(label).unwrap().bounds();
            assert!(bounds.top() > px(0.) && bounds.bottom() < px(height));
        }
        window.click("Restore");
        assert_eq!(test.git(&["branch"]).lines().count(), 41);
    }
}
