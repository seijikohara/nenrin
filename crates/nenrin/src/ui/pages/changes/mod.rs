//! The page with the changed files and the message of the next commit.

mod banner;
mod commands;
mod conflict;
mod detail;
mod kept;
mod list;
mod message;
mod result;
mod rows;
mod stop;
#[cfg(test)]
mod tests;
mod versions;

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Pixels, Render,
    ScrollStrategy, Styled as _, Subscription, UniformListScrollHandle, Window,
    component::{
        input::{InputEvent, InputState},
        resizable::{h_resizable, resizable_panel},
        v_flex,
    },
    div, px,
};
use nenrin_git::{
    DiffOptions, DiffTarget, Error, FileDiff, Operation, Outcome, PatchTarget, StepId,
};

use self::{
    conflict::{CONFLICT_WIDTH, ConflictEvent, ConflictView},
    message::CommitForm,
    rows::{FileRow, Key, Mark, Row, Section, moved_files, present_keys, rows, successor},
    stop::Progress,
    versions::Versions,
};
use super::{CONTENT_WIDTH, LIST_WIDTH, LIST_WIDTHS};
use crate::{
    assets::IconName,
    drafts::{Draft, EditedResult, KeptText},
    model::{Report, RepositoryEvent, RepositoryModel, Request, Snapshot},
    settings::Settings,
    ui::{
        diff_view::{DiffView, DiffViewEvent},
        elements::{explained, reading},
        selection::Selection,
    },
};

/// The previous file stays visible during this time, so a fast selection of
/// files does not flicker.
const READING_DELAY: Duration = Duration::from_millis(150);

/// A reading can already run when an operation ends. The next one contains the result.
const READINGS_AFTER_OPERATION: u64 = 2;

/// The page with the changed files.
pub struct ChangesPage {
    model: Entity<RepositoryModel>,
    /// The focus of the list.
    focus: FocusHandle,
    filter: Entity<InputState>,
    rows: Rc<[Row]>,
    /// The files of `rows`, which the keyboard moves between.
    order: Vec<Key>,
    selection: Selection<Key>,
    /// The files that the user moved to another section with the latest operation. They
    /// apply until the list has the revision `moved_until`.
    moved: Vec<Key>,
    moved_until: u64,
    /// The position of the row below the pointer, which shows its buttons. The
    /// pointer can stay at the same position while the files change.
    hovered: Option<usize>,
    scroll: UniformListScrollHandle,
    form: Entity<CommitForm>,
    diff: Entity<DiffView>,
    /// The file in `diff`.
    shown: Option<FileRow>,
    /// The conflict that the page shows.
    conflict: Option<Entity<ConflictView>>,
    /// The views of all conflicts that the page showed. They contain the choices of the
    /// user until Git reports no conflict in the file any more.
    conflicts: HashMap<PathBuf, (Entity<ConflictView>, Subscription)>,
    /// The edited texts from an earlier page. Each one waits for the view of its file.
    results: BTreeMap<PathBuf, EditedResult>,
    /// The edited texts whose conflicts ended.
    kept: Vec<KeptText>,
    /// The names of both sides of a conflict. The page reads them only while an
    /// operation waits for the user.
    versions: Option<Versions>,
    /// The state of an operation that waits for the user.
    progress: Option<Progress>,
    /// The message of Git at the latest step that the app performed. An operation can stop
    /// without a conflict there.
    reason: Option<(StepId, String)>,
    /// The number of the latest reading of a difference. Older results are
    /// outdated.
    request: u64,
    /// The reading of the repository that the page shows.
    revision: u64,
    ignores_spaces: bool,
    _subscriptions: [Subscription; 7],
}

/// The user changed a text that belongs to the draft. The form for the commit informs
/// its own observers.
pub struct DraftChanged;

impl EventEmitter<DraftChanged> for ChangesPage {}

impl Focusable for ChangesPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ChangesPage {
    /// Creates the page for a repository.
    pub fn new(
        model: Entity<RepositoryModel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Filter the files")
                .clean_on_escape()
        });
        let form = cx.new(|cx| CommitForm::new(model.clone(), window, cx));
        let diff = cx.new(|cx| DiffView::new("Select a file", cx));
        let subscriptions = [
            cx.observe_in(&model, window, |this, _, window, cx| {
                this.synchronize(window, cx);
            }),
            cx.subscribe(&model, |this, _, event, cx| {
                if let RepositoryEvent::Performed(report) = event {
                    this.remember_moved_files(report, cx);
                    this.finish_abort(report, cx);
                    this.read_reason(report, cx);
                }
            }),
            cx.observe_global::<Settings>(|this, cx| this.apply_settings(cx)),
            cx.subscribe_in(&filter, window, |this, _, event, window, cx| match event {
                InputEvent::Change => this.apply_filter(cx),
                InputEvent::PressEnter {
                    secondary: false, ..
                } => this.focus.focus(window, cx),
                // The window creates a commit with the Command key.
                InputEvent::PressEnter { .. } | InputEvent::Focus | InputEvent::Blur => {}
            }),
            cx.subscribe_in(&diff, window, |this, _, event, window, cx| {
                this.apply_lines(event, window, cx);
            }),
            // The header shows the number of changed lines.
            cx.observe(&diff, |_, _, cx| cx.notify()),
            // The user continues in another app, so the next key does not mean a file that
            // disappeared before.
            cx.observe_window_activation(window, |this, window, _| {
                if !window.is_window_active() && this.order.is_empty() {
                    this.selection.clear();
                }
            }),
        ];
        let mut page = Self {
            model,
            focus: cx.focus_handle().tab_stop(true),
            filter,
            rows: Rc::default(),
            order: Vec::new(),
            selection: Selection::default(),
            moved: Vec::new(),
            moved_until: 0,
            hovered: None,
            scroll: UniformListScrollHandle::new(),
            form,
            diff,
            shown: None,
            conflict: None,
            conflicts: HashMap::new(),
            results: BTreeMap::new(),
            kept: Vec::new(),
            versions: None,
            progress: None,
            reason: None,
            request: 0,
            revision: 0,
            ignores_spaces: Settings::get(cx).ignores_spaces,
            _subscriptions: subscriptions,
        };
        page.synchronize(window, cx);
        page
    }

    /// Creates a commit from the staged changes.
    pub fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form.update(cx, |form, cx| form.commit(window, cx));
    }

    /// Returns the form for the next commit. It informs its observers about every
    /// change of the message.
    pub fn form(&self) -> &Entity<CommitForm> {
        &self.form
    }

    /// Returns the texts that no commit and no file contains yet.
    pub fn draft(&self, cx: &App) -> Draft {
        let mut draft = self.form.read(cx).draft(cx);
        draft.kept.clone_from(&self.kept);
        draft.results.clone_from(&self.results);
        for (path, (view, _)) in &self.conflicts {
            if let Some(result) = view.read(cx).result(cx) {
                draft.results.insert(path.clone(), result);
            }
        }
        draft
    }

    /// Shows the texts that the user wrote before.
    pub fn restore_draft(&mut self, mut draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        self.kept.append(&mut draft.kept);
        self.results.append(&mut draft.results);
        // The texts that stay have an open conflict.
        self.keep_texts_without_conflict(cx);
        for (path, (view, _)) in &self.conflicts {
            if let Some(result) = self.results.remove(path) {
                view.update(cx, |view, cx| view.restore(result, cx));
            }
        }
        self.form
            .update(cx, |form, cx| form.restore(draft, window, cx));
    }

    /// Moves the focus to the search field.
    pub fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.focus_handle(cx).focus(window, cx);
    }

    /// Returns the smallest width for the list and the content of a file.
    pub fn min_width(&self, window: &Window) -> Pixels {
        px(LIST_WIDTHS.0) + self.min_content_width(window)
    }

    fn min_content_width(&self, window: &Window) -> Pixels {
        if self.conflict.is_some() {
            px(CONFLICT_WIDTH)
        } else {
            CONTENT_WIDTH.to_pixels(window.rem_size())
        }
    }

    fn snapshot(&self, cx: &App) -> Option<Arc<Snapshot>> {
        self.model.read(cx).snapshot().cloned()
    }

    /// Shows the latest state of the repository. The model also informs the page
    /// about the progress of operations, which changes no file.
    fn synchronize(&mut self, window: &Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.is_changing_file(cx) {
            self.diff.update(cx, |diff, cx| diff.set_busy(true, cx));
        }
        let revision = self.model.read(cx).revision();
        if self.revision == revision {
            return;
        }
        self.revision = revision;
        self.keep_texts_without_conflict(cx);
        self.read_versions(cx);
        let was_empty = self.order.is_empty();
        self.update_rows(cx);
        if was_empty && self.selection.is_free(&self.focus, window) {
            self.select_first(cx);
        }
        // The content can be different although the list is the same.
        self.show_selection(cx);
    }

    fn apply_settings(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let ignores_spaces = Settings::get(cx).ignores_spaces;
        if self.ignores_spaces != ignores_spaces {
            self.ignores_spaces = ignores_spaces;
            self.show_selection(cx);
        }
    }

    /// Remembers why Git stopped at a step. Only the output of the command has the reason.
    fn read_reason(&mut self, report: &Report, cx: &mut Context<Self>) {
        let is_step = matches!(
            report.request,
            Request::Perform(Operation::Continue { .. } | Operation::Skip { .. })
        );
        let message = match &report.result {
            Ok(Outcome::Interrupted(message)) => message,
            // Other operations fail without an effect on the step.
            Err(Error::Command { message, .. }) if is_step => message,
            _ => return,
        };
        let Some(reason) = stop::reason(message) else {
            return;
        };
        let repository = self.model.read(cx).repository().clone();
        let reading = cx.background_spawn(async move { repository.status() });
        cx.spawn(async move |this, cx| {
            // The page explains the state also without the reason.
            let Some(step) = reading.await.ok().and_then(|status| status.step) else {
                return;
            };
            // The page can be gone.
            let _ = this.update(cx, |this, cx| {
                this.reason = Some((step, reason));
                cx.notify();
            });
        })
        .detach();
    }

    /// Reads the names of both sides of a conflict, and the state of the operation, in the
    /// background.
    fn read_versions(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.snapshot(cx) else {
            return;
        };
        if snapshot.status.in_progress.is_none() && snapshot.conflicts() == 0 {
            self.versions = None;
            self.progress = None;
            return;
        }
        let revision = self.revision;
        let repository = self.model.read(cx).repository().clone();
        let reading = cx.background_spawn(async move {
            (
                Versions::read(&repository, &snapshot),
                Progress::read(&repository, &snapshot),
            )
        });
        cx.spawn(async move |this, cx| {
            let (versions, progress) = reading.await;
            // The page can be gone.
            let _ = this.update(cx, |this, cx| {
                if this.revision != revision {
                    return;
                }
                if this.progress.as_ref() != Some(&progress) {
                    this.progress = Some(progress);
                    cx.notify();
                }
                if this.versions.as_ref() != Some(&versions) {
                    this.versions = Some(versions);
                    if this.has_conflict_selected() {
                        this.show_selection(cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Remembers the files that the user moved to another section, until the list shows it.
    fn remember_moved_files(&mut self, report: &Report, cx: &App) {
        if let (Request::Perform(operation), Ok(_)) = (&report.request, &report.result) {
            self.moved = moved_files(operation);
            self.moved_until = self.model.read(cx).revision() + READINGS_AFTER_OPERATION;
        }
    }

    /// Returns whether the user moved a file to another section with this window.
    fn is_moved_by_user(&self, key: &Key, cx: &App) -> bool {
        let is_moved = self.moved_until >= self.revision && self.moved.contains(key);
        is_moved
            || self.model.read(cx).is_performing(|request| match request {
                Request::Perform(operation) => moved_files(operation).contains(key),
                _ => false,
            })
    }

    /// Shows the files that match the search field.
    fn apply_filter(&mut self, cx: &mut Context<Self>) {
        self.update_rows(cx);
        if self.selection.is_empty() {
            self.select_first(cx);
        }
    }

    fn select_first(&mut self, cx: &mut Context<Self>) {
        if let Some(first) = self.order.first().cloned() {
            self.select(|selection, _| selection.select(first), cx);
        }
    }

    /// Builds the list again. The selected files stay selected in their new sections. A file
    /// that has no change any more is not selected. A new conflict replaces a missing selection.
    fn update_rows(&mut self, cx: &mut Context<Self>) {
        let filter = self.filter.read(cx).value();
        self.rows = self
            .snapshot(cx)
            .map(|snapshot| rows(&snapshot.status.changes, &filter))
            .unwrap_or_default()
            .into();
        let files = self.rows.iter().filter_map(Row::file);
        let order: Vec<Key> = files.map(|file| file.key.clone()).collect();
        let previous = std::mem::replace(&mut self.order, order);
        let before = self.selected();

        let cursor = self.selection.cursor().cloned();
        let is_empty = !self.order.iter().any(|key| self.selection.contains(key));
        let next = cursor
            .filter(|cursor| is_empty && self.is_moved_by_user(cursor, cx))
            .and_then(|cursor| successor(&previous, &self.order, &cursor));
        match next {
            Some(key) => self.selection.select(key),
            None => {
                self.selection.rename(present_keys(&self.order));
                self.selection.update(&previous, &self.order);
            }
        }
        // The keys of the list change no conflict, so a key for a missing file has no effect.
        if self.selection.is_empty()
            && let Some(first) = self.order.first()
            && first.section == Section::Conflicts
            && !previous.contains(first)
        {
            self.selection.select(first.clone());
        }
        if self.selected() != before {
            self.reveal_cursor();
            self.show_selection(cx);
        }
        cx.notify();
    }

    /// Returns the selected files in the order of the list.
    fn selected(&self) -> Vec<FileRow> {
        self.rows
            .iter()
            .filter_map(Row::file)
            .filter(|file| self.selection.contains(&file.key))
            .cloned()
            .collect()
    }

    fn has_conflict_selected(&self) -> bool {
        matches!(&*self.selected(), [file] if file.mark == Mark::Conflict)
    }

    /// Changes the selection, and shows the result.
    fn select(&mut self, change: impl FnOnce(&mut Selection<Key>, &[Key]), cx: &mut Context<Self>) {
        change(&mut self.selection, &self.order);
        self.reveal_cursor();
        self.show_selection(cx);
        cx.notify();
    }

    fn reveal_cursor(&self) {
        let cursor = self.selection.cursor();
        let position = self
            .rows
            .iter()
            .position(|row| row.file().map(|file| &file.key) == cursor);
        if let Some(position) = position {
            // The header of the section belongs to its first file.
            let is_first = position == 1;
            let position = if is_first { 0 } else { position };
            self.scroll
                .scroll_to_item(position, ScrollStrategy::Nearest);
        }
    }

    /// Shows the content of the selected file on the right side.
    fn show_selection(&mut self, cx: &mut Context<Self>) {
        self.request += 1;
        match &*self.selected() {
            [file] if file.mark == Mark::Conflict => self.show_conflict(file, cx),
            [file] => self.show_file(file, cx),
            _ => {
                self.conflict = None;
                self.shown = None;
                self.diff
                    .update(cx, |diff, cx| diff.clear("Select a file", cx));
            }
        }
    }

    fn show_conflict(&mut self, file: &FileRow, cx: &mut Context<Self>) {
        self.shown = Some(file.clone());
        let change = self.snapshot(cx).and_then(|snapshot| {
            let mut changes = snapshot.status.changes.iter();
            changes.find(|change| change.path == file.key.path).cloned()
        });
        let id = self.snapshot(cx).and_then(|snapshot| {
            let id = snapshot.conflict_ids.get(&file.key.path);
            id.copied()
        });
        let (Some(change), Some(id), Some(versions)) = (change, id, self.versions.clone()) else {
            // The page comes back after it has the names and the versions.
            self.conflict = None;
            return;
        };
        let view = match self.conflicts.get(&change.path) {
            Some((view, _)) => {
                view.update(cx, |view, cx| view.update(&change, versions, cx));
                view.clone()
            }
            None => {
                let (model, list) = (self.model.clone(), self.focus.clone());
                let view = cx.new(|cx| ConflictView::new(model, &change, id, versions, list, cx));
                if let Some(result) = self.results.remove(&change.path) {
                    view.update(cx, |view, cx| view.restore(result, cx));
                }
                let events = cx.subscribe(&view, |_, _, _: &ConflictEvent, cx| {
                    cx.emit(DraftChanged);
                });
                self.conflicts.insert(change.path, (view.clone(), events));
                view
            }
        };
        self.conflict = Some(view);
    }

    /// Reads the difference of a file in the background.
    fn show_file(&mut self, file: &FileRow, cx: &mut Context<Self>) {
        self.conflict = None;
        let request = self.request;
        let is_same = self
            .shown
            .as_ref()
            .is_some_and(|shown| shown.key == file.key);
        if !is_same {
            self.show_reading_later(file.clone(), cx);
        }
        let options = DiffOptions {
            ignores_spaces: self.ignores_spaces,
            ..DiffOptions::default()
        };
        let path = file.key.path.clone();
        let target = match file.key.section {
            Section::Staged => DiffTarget::Staged {
                path,
                old_path: file.old_path.clone(),
            },
            Section::Unstaged | Section::Conflicts => DiffTarget::Unstaged { path },
        };
        let repository = self.model.read(cx).repository().clone();
        let reading = cx.background_spawn(async move { repository.diff(&target, options) });
        let file = file.clone();
        cx.spawn(async move |this, cx| {
            let result = reading.await;
            // The page can be gone.
            let _ = this.update(cx, |this, cx| {
                if this.request == request {
                    // The delayed state must not replace the result.
                    this.request += 1;
                    this.install(file, result, cx);
                }
            });
        })
        .detach();
    }

    /// Replaces the previous file if the next one takes a long time.
    fn show_reading_later(&self, file: FileRow, cx: &mut Context<Self>) {
        let request = self.request;
        let delay = if self.shown.is_some() {
            READING_DELAY
        } else {
            Duration::ZERO
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            // The page can be gone.
            let _ = this.update(cx, |this, cx| {
                if this.request == request {
                    this.shown = Some(file);
                    this.diff.update(cx, |diff, cx| diff.set_reading(false, cx));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn install(&mut self, file: FileRow, result: Result<FileDiff, Error>, cx: &mut Context<Self>) {
        let targets = match file.key.section {
            // The engine expects the lines of the complete difference.
            _ if self.ignores_spaces => Vec::new(),
            Section::Staged => vec![PatchTarget::Unstage],
            Section::Unstaged => vec![PatchTarget::Discard, PatchTarget::Stage],
            Section::Conflicts => Vec::new(),
        };
        self.shown = Some(file);
        let is_busy = self.is_changing_file(cx);
        self.diff.update(cx, |diff, cx| {
            match result {
                Ok(file) => diff.set_file(file, targets, cx),
                Err(error) => diff.set_error(error.to_string(), cx),
            }
            diff.set_busy(is_busy, cx);
        });
        cx.notify();
    }

    /// Returns whether an operation changes the file in `diff` now, or will change it.
    fn is_changing_file(&self, cx: &App) -> bool {
        let Some(FileRow { key, .. }) = &self.shown else {
            return false;
        };
        self.model.read(cx).is_performing(|request| match request {
            Request::Perform(
                Operation::Stage { paths }
                | Operation::Unstage { paths }
                | Operation::Discard { paths, .. },
            ) => paths.contains(&key.path),
            Request::Perform(Operation::ApplyLines { path, .. }) => *path == key.path,
            _ => false,
        })
    }

    fn apply_lines(&mut self, event: &DiffViewEvent, window: &mut Window, cx: &mut Context<Self>) {
        let DiffViewEvent::Apply {
            target,
            path,
            lines,
            fingerprint,
        } = event.clone();
        let operation = Operation::ApplyLines {
            target,
            path,
            lines,
            fingerprint,
            without_undo: self.is_without_undo(cx),
        };
        self.perform_or_ask(operation, window, cx);
        // The view waits for a new difference, but a question changes nothing yet.
        let is_busy = self.is_changing_file(cx);
        self.diff.update(cx, |diff, cx| diff.set_busy(is_busy, cx));
    }

    fn perform(&self, operation: Operation, cx: &mut Context<Self>) {
        self.model
            .update(cx, |model, cx| model.perform(operation, cx));
    }

    /// Returns to the list with the Escape key.
    fn leave_with_escape(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_escape = event.keystroke.key == "escape" && !event.keystroke.modifiers.modified();
        if is_escape && !self.focus.is_focused(window) {
            self.focus.focus(window, cx);
            cx.stop_propagation();
        }
    }

    fn render_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let list = v_flex()
            .size_full()
            .min_h_0()
            .child(self.render_list(window, cx))
            .child(self.form.clone());
        h_resizable("changes")
            .child(
                resizable_panel()
                    .size(px(LIST_WIDTH))
                    .size_range(px(LIST_WIDTHS.0)..px(LIST_WIDTHS.1))
                    .child(list),
            )
            .child(
                resizable_panel()
                    .size_range(self.min_content_width(window)..Pixels::MAX)
                    .child(self.render_detail(cx)),
            )
            .into_any_element()
    }
}

impl Render for ChangesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = v_flex().id("changes-page").size_full().min_h_0();
        let Some(snapshot) = self.snapshot(cx) else {
            let error = self.model.read(cx).error().cloned();
            // The keys of the window need an element with the focus.
            return page.track_focus(&self.focus).child(match error {
                Some(error) => {
                    let title = "Nenrin cannot read the repository";
                    explained(IconName::CircleAlert, title, error).into_any_element()
                }
                None => reading("Reading the repository…", cx).into_any_element(),
            });
        };
        page.on_key_down(cx.listener(Self::leave_with_escape))
            .children(self.render_banner(&snapshot, cx))
            .children(self.render_kept_text(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_columns(window, cx)),
            )
    }
}

/// Opens a file with the editor in the settings, or with the app that macOS uses
/// for the type of the file.
fn open_in_editor(file: &Path, cx: &mut App) {
    let editor = Settings::get(cx).editor();
    if !editor.is_some_and(|editor| nenrin_macos::open_folder(file, &editor)) {
        cx.open_with_system(file);
    }
}
