//! The window with the title bar, the sidebar, a page, and the status bar.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use gpui_kit::{
    AnyElement, AnyView, App, AppContext as _, Context, Entity, ExternalPaths, FocusHandle,
    Focusable, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _,
    PathPromptOptions, Pixels, Render, SharedString, Styled as _, Subscription, Task, Window,
    component::{
        ActiveTheme as _, WindowExt as _, input,
        resizable::{h_resizable, resizable_panel},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use nenrin_git::{Error, Git, JournalEntry, Operation, Repository};

use super::{
    dialogs, held_keys, notices,
    pages::{ChangesPage, DraftChanged, HistoryPage, StashesPage, UndoPage, WorktreesPage},
    sidebar::Sidebar,
};
use crate::{
    actions::{
        About, AddWorktree, CloneRepository, CloseWindow, Commit, CreateBranch, CreateRepository,
        CreateTag, Fetch, Find, LargerText, ManageRemotes, Merge, Minimize, OpenInEditor,
        OpenInTerminal, OpenOnServer, OpenRepository, Pull, Push, Rebase, RedoOperation, Refresh,
        ResetTextSize, SaveStash, ShowChanges, ShowCommands, ShowHistory, ShowInFinder,
        ShowSettings, ShowStashes, ShowUndoHistory, ShowWorktrees, SmallerText, StageAll,
        SwitchBranch, SwitchRepository, ToggleDiffLayout, ToggleLineWrap, ToggleSidebar,
        ToggleSpaces, UndoOperation, UnstageAll, WINDOW_CONTEXT, Zoom,
    },
    drafts::{self, Draft, Drafts},
    model::{Destination, Page, Report, RepositoryEvent, RepositoryModel, Request, Snapshot},
    settings::{DiffLayout, Settings, Values},
    theme,
};

/// The name that GPUI uses to show the area for dropped folders.
const DROP_GROUP: &str = "window";
const SIDEBAR_WIDTH: f32 = 248.;
const SIDEBAR_WIDTHS: (f32, f32) = (180., 420.);

/// The time between a change of a text and its saving.
const DRAFT_PAUSE: Duration = Duration::from_secs(1);
const CLOSING: &str = "Nenrin closes after the running operation…";

/// The content of the window.
pub struct Shell {
    focus: FocusHandle,
    pub(super) git: GitState,
    open: Option<Open>,
    /// Repositories that the window does not show any more. Their operations
    /// still run.
    background: Vec<Background>,
    /// The rebases that failed in the background without a change. Their dialogs
    /// appear when the window shows the repository again.
    refused_rebases: Vec<(Repository, Operation)>,
    /// The messages that wait for a commit, also in repositories that the window
    /// does not show any more.
    drafts: Drafts,
    /// Saves the message in the window after a pause. `None` means that the message
    /// has not changed.
    saving: Option<Task<()>>,
    /// The folder that the app opens now.
    opening: Option<PathBuf>,
    /// The window closes after the last operation.
    is_closing: bool,
    /// The message that the app cannot save. The user knows this, so the next request
    /// to quit discards the message.
    discardable: Option<Draft>,
    _subscriptions: Vec<Subscription>,
}

/// The program that performs all operations.
pub(super) enum GitState {
    Searching,
    Found(Git),
    Missing(SharedString),
}

/// The repository in the window.
struct Open {
    model: Entity<RepositoryModel>,
    sidebar: Entity<Sidebar>,
    page: Page,
    changes: Entity<ChangesPage>,
    history: Entity<HistoryPage>,
    worktrees: Entity<WorktreesPage>,
    stashes: Entity<StashesPage>,
    undo: Entity<UndoPage>,
    /// The operation that ended together with the app, if the user knows about it.
    known_recovery: Option<u64>,
    _subscriptions: [Subscription; 4],
}

struct Background {
    model: Entity<RepositoryModel>,
    _events: Subscription,
}

impl Focusable for Shell {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Shell {
    /// Creates the content of the window, and opens the latest repository.
    ///
    /// The app searches for Git if `git` is `None`.
    pub fn new(git: Option<Git>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe_window_appearance(window, |_, window, cx| {
                theme::apply(window.appearance(), cx);
            }),
            // Another app can change the repository while this window is in the
            // background. The app sees most changes, but not on every volume.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active()
                    && let Some(model) = this.model().cloned()
                {
                    model.update(cx, |model, cx| model.refresh(cx));
                }
            }),
            cx.observe_global::<Settings>(|_, cx| cx.notify()),
            cx.on_focus_lost(window, Self::keep_focus),
        ];
        let shell = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            shell
                .update(cx, |shell, cx| shell.can_close(window, cx))
                .unwrap_or(true)
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);

        let mut shell = Self {
            focus,
            git: GitState::Searching,
            open: None,
            background: Vec::new(),
            refused_rebases: Vec::new(),
            drafts: Drafts::default(),
            saving: None,
            opening: None,
            is_closing: false,
            discardable: None,
            _subscriptions: subscriptions,
        };
        match git {
            Some(git) => shell.install_git(Ok(git), window, cx),
            None => shell.find_git(window, cx),
        }
        shell
    }

    /// Reads the messages of the previous start, and saves all messages to a file.
    pub fn keep_drafts(&mut self, file: PathBuf) {
        self.drafts = Drafts::open(file);
    }

    /// Returns the open repository.
    pub fn model(&self) -> Option<&Entity<RepositoryModel>> {
        self.open.as_ref().map(|open| &open.model)
    }

    /// Returns the page that the window shows.
    pub fn page(&self) -> Option<Page> {
        self.open.as_ref().map(|open| open.page)
    }

    /// Returns whether the app reads a folder that the user selected.
    pub(super) fn is_opening(&self) -> bool {
        self.opening.is_some()
    }

    /// Searches for the program Git. The search can take some seconds.
    pub(super) fn find_git(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.git = GitState::Searching;
        let search = cx.background_spawn(async { Git::find() });
        cx.spawn_in(window, async move |this, cx| {
            let result = search.await;
            // The window can be closed.
            let _ = this.update_in(cx, |this, window, cx| this.install_git(result, window, cx));
        })
        .detach();
        cx.notify();
    }

    fn install_git(
        &mut self,
        result: Result<Git, Error>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(git) => {
                self.git = GitState::Found(ask_with_dialogs(git));
                let repository = self.opening.take().or_else(|| {
                    let repositories = &Settings::get(cx).repositories;
                    repositories.first().filter(|path| path.is_dir()).cloned()
                });
                if let Some(repository) = repository {
                    self.open(repository, window, cx);
                }
            }
            Err(error) => {
                log::warn!("Git is not available: {error}");
                self.git = GitState::Missing(error.to_string().into());
            }
        }
        cx.notify();
    }

    /// Opens the repository that contains a folder.
    pub fn open(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.opening = Some(folder.clone());
        cx.notify();
        let GitState::Found(git) = &self.git else {
            // The app opens the folder after it has found Git.
            return;
        };
        let git = git.clone();
        let opening = cx.background_spawn({
            let folder = folder.clone();
            async move { Repository::open(&git, &folder) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = opening.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // The user can select another folder before the first one opens.
                if this.opening.as_ref() == Some(&folder) {
                    this.opening = None;
                    this.finish_opening(&folder, result, window, cx);
                }
            });
        })
        .detach();
    }

    fn finish_opening(
        &mut self,
        folder: &Path,
        result: Result<Repository, Error>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        match result {
            Ok(repository) => {
                Settings::update(cx, |values| values.remember(repository.root()));
                let is_open = self
                    .model()
                    .is_some_and(|model| *model.read(cx).repository() == repository);
                if !is_open {
                    self.install(repository, window, cx);
                }
            }
            Err(error) => {
                let title = format!("Nenrin cannot open {}", crate::format::path(folder));
                notices::show_error(title, &error, window, cx);
            }
        }
    }

    /// Shows a repository in the window.
    pub fn install(&mut self, repository: Repository, window: &mut Window, cx: &mut Context<Self>) {
        window.set_window_title(&repository.name());
        notices::forget_undo(window, cx);
        self.save_draft(window, cx);
        let position = self
            .background
            .iter()
            .position(|other| *other.model.read(cx).repository() == repository);
        let draft = self.drafts.get(repository.root()).cloned();
        let model = match position {
            Some(position) => self.background.remove(position).model,
            None => cx.new(|cx| RepositoryModel::new(repository, cx)),
        };
        let changes = cx.new(|cx| ChangesPage::new(model.clone(), window, cx));
        if let Some(draft) = draft {
            changes.update(cx, |page, cx| page.restore_draft(draft, window, cx));
        }
        let form = changes.read(cx).form().clone();
        let subscriptions = [
            cx.subscribe_in(&model, window, Self::handle),
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.observe_in(&form, window, |this, _, window, cx| {
                this.save_draft_later(window, cx);
            }),
            cx.subscribe_in(&changes, window, |this, _, _: &DraftChanged, window, cx| {
                this.save_draft_later(window, cx);
            }),
        ];
        let previous = self.open.replace(Open {
            sidebar: cx.new(|cx| Sidebar::new(model.clone(), cx)),
            page: Page::default(),
            changes,
            history: cx.new(|cx| HistoryPage::new(model.clone(), window, cx)),
            worktrees: cx.new(|cx| WorktreesPage::new(model.clone(), window, cx)),
            stashes: cx.new(|cx| StashesPage::new(model.clone(), window, cx)),
            undo: cx.new(|cx| UndoPage::new(model.clone(), window, cx)),
            known_recovery: None,
            model,
            _subscriptions: subscriptions,
        });
        if let Some(previous) = previous {
            self.keep_in_background(previous.model, window, cx);
        }
        self.focus_page(window, cx);
        self.open_refused_rebase(window, cx);
        cx.notify();
    }

    /// Returns the steps to the user if a rebase failed while the window showed another
    /// repository.
    fn open_refused_rebase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(model) = self.model().cloned() else {
            return;
        };
        let repository = model.read(cx).repository();
        let mut rebases = self.refused_rebases.iter();
        if let Some(position) = rebases.position(|(other, _)| other == repository) {
            let (_, rebase) = self.refused_rebases.remove(position);
            open_rebase_again(&model, &rebase, window, cx);
        }
    }

    /// Keeps a repository until its operations end.
    fn keep_in_background(
        &mut self,
        model: Entity<RepositoryModel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if model.read(cx).activities().is_empty() {
            return;
        }
        let events = cx.subscribe_in(&model, window, |this, model, event, window, cx| {
            if let RepositoryEvent::Performed(report) = event {
                let repository = model.read(cx).repository().clone();
                this.forget_draft(&repository, report, window, cx);
                notices::show(report, Some(&repository.name()), model, window, cx);
                if let Some(rebase) = refused_rebase(report) {
                    this.refused_rebases.push((repository, rebase.clone()));
                }
                this.background
                    .retain(|other| !other.model.read(cx).activities().is_empty());
                this.continue_closing(report, window, cx);
            }
        });
        self.background.push(Background {
            model,
            _events: events,
        });
    }

    /// Forgets the texts that an operation in the background used or discarded.
    fn forget_draft(
        &mut self,
        repository: &Repository,
        report: &Report,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Request::Perform(operation) = &report.request else {
            return;
        };
        let root = repository.root();
        let Some(draft) = self.drafts.get(root).filter(|_| report.result.is_ok()) else {
            return;
        };
        let mut draft = draft.clone();
        match operation {
            Operation::Commit {
                message,
                amends: true,
                ..
            } => {
                draft.amended.take_if(|text| text.message.trim() == message);
            }
            Operation::Commit { message, .. } if draft.message.trim() == message => {
                draft.message.clear();
            }
            operation if drafts::discards_results(operation) => draft.results.clear(),
            _ => return,
        }
        self.set_draft(root, draft, window, cx);
    }

    /// Saves the texts in the window soon. The user can lose only the latest words
    /// if the app stops without a warning.
    fn save_draft_later(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving.is_some() {
            return;
        }
        self.saving = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(DRAFT_PAUSE).await;
            // The window can be closed.
            let _ = this.update_in(cx, |this, window, cx| this.save_draft(window, cx));
        }));
    }

    /// Saves the texts in the window.
    fn save_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.saving = None;
        if let Some((root, draft)) = self.draft(cx) {
            self.set_draft(&root, draft, window, cx);
        }
    }

    /// Returns the folder of the worktree and the texts in the window.
    fn draft(&self, cx: &App) -> Option<(PathBuf, Draft)> {
        let open = self.open.as_ref()?;
        let root = open.model.read(cx).repository().root().to_owned();
        Some((root, open.changes.read(cx).draft(cx)))
    }

    fn set_draft(
        &mut self,
        root: &Path,
        draft: Draft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_known = self.drafts.has(root, &draft);
        match self.drafts.set(root, draft) {
            Ok(()) => {}
            // The window has shown the reason already.
            Err(error) if is_known => log::warn!("the message is still not saved: {error}"),
            Err(error) => {
                let title = "Nenrin cannot save your text";
                notices::show_error(title, &Error::Io(error), window, cx);
            }
        }
    }

    /// Saves the texts before the end of the app. If this is not possible, the function
    /// tells the user, and returns `false`. It returns `true` for texts that the user
    /// knows about.
    fn can_forget_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.saving = None;
        let Some((root, draft)) = self.draft(cx) else {
            return true;
        };
        let Err(error) = self.drafts.set(&root, draft.clone()) else {
            return true;
        };
        if self.drafts.is_empty() || self.discardable.as_ref() == Some(&draft) {
            return true;
        }
        notices::refuse_to_quit(error, window, cx);
        false
    }

    fn handle(
        &mut self,
        model: &Entity<RepositoryModel>,
        event: &RepositoryEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            RepositoryEvent::Refreshed => {
                self.offer_recovery(window, cx);
                cx.notify();
            }
            RepositoryEvent::Performed(report) => {
                // The message about the last step already has the button Restore.
                let entry = report.entry.as_ref();
                if let Some(entry) = entry.filter(|entry| entry.is_unfinished)
                    && let Some(open) = &mut self.open
                {
                    open.known_recovery = Some(entry.id);
                }
                self.announce(report, model, window, cx);
                self.continue_closing(report, window, cx);
            }
            RepositoryEvent::Show(destination) => self.show(destination, window, cx),
        }
    }

    /// Informs the user once about an operation that ended together with the app.
    fn offer_recovery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let snapshot = open.model.read(cx).snapshot();
        let entry = snapshot.and_then(|snapshot| snapshot.undoable());
        if let Some(entry) = entry.filter(|entry| entry.is_unfinished).cloned()
            && open.known_recovery.replace(entry.id) != Some(entry.id)
        {
            let model = open.model.clone();
            notices::offer_recovery(&entry, &model, window, cx);
        }
    }

    fn announce(
        &mut self,
        report: &Report,
        model: &Entity<RepositoryModel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (&report.request, &report.result) {
            (Request::Perform(operation @ Operation::Push { .. }), Err(error))
                if dialogs::remotes::is_rejected(error) =>
            {
                dialogs::remotes::resolve_push(model, operation, window, cx);
            }
            (Request::Perform(operation @ Operation::Pull { .. }), Err(error))
                if dialogs::remotes::is_diverged(error) =>
            {
                dialogs::remotes::resolve_pull(model, operation, window, cx);
            }
            _ => notices::show(report, None, model, window, cx),
        }
        if let Some(rebase) = refused_rebase(report) {
            open_rebase_again(model, rebase, window, cx);
        }
    }

    /// Shows the place that a link leads to.
    pub fn show(&mut self, destination: &Destination, window: &mut Window, cx: &mut Context<Self>) {
        if let Destination::Repository(folder) = destination {
            self.open(folder.clone(), window, cx);
            return;
        }
        let Some(open) = &mut self.open else {
            return;
        };
        let page = match destination {
            Destination::Page(page) => *page,
            Destination::Commit(_)
            | Destination::FileHistory(_)
            | Destination::Blame(..)
            | Destination::Name(_)
            | Destination::Repository(_) => Page::History,
        };
        open.page = page;
        let keeps_focus = open.sidebar.update(cx, |sidebar, cx| {
            sidebar.set_page(page, cx);
            sidebar.take_keeps_focus()
        });
        if page == Page::History {
            open.history
                .update(cx, |history, cx| history.show(destination, window, cx));
        }
        if !keeps_focus {
            self.focus_page(window, cx);
        }
        cx.notify();
    }

    fn show_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.show(&Destination::Page(page), window, cx);
    }

    fn focus_page(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = &self.open {
            open.focus_handle(cx).focus(window, cx);
        }
    }

    /// Gives the focus to the window itself after the element with the focus disappeared.
    /// The keys of the window need an element with the focus.
    ///
    /// The page does not get the focus. A second Return key would start an operation of
    /// the page that the user did not select.
    fn keep_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A dialog keeps the focus itself.
        if window.has_active_dialog(cx) {
            return;
        }
        self.focus.focus(window, cx);
        // GPUI ignores a request to draw while it draws.
        window.defer(cx, |window, _| window.refresh());
    }

    /// Returns from the window to the list of the page with an arrow key.
    fn return_to_page(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        let is_arrow = matches!(key.key.as_str(), "up" | "down") && !key.modifiers.modified();
        if is_arrow && self.focus.is_focused(window) {
            cx.stop_propagation();
            self.focus_page(window, cx);
        }
    }

    /// Asks for a folder, and opens it.
    fn select_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(folders))) = selection.await else {
                return;
            };
            if let Some(folder) = folders.into_iter().next() {
                let _ = this.update_in(cx, |this, window, cx| this.open(folder, window, cx));
            }
        })
        .detach();
    }

    /// Opens the first folder that the user dropped on the window.
    fn open_dropped(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = paths.paths().first() {
            self.open(path.clone(), window, cx);
        }
    }

    /// Returns whether the window can close now. The app asks before it quits, too.
    ///
    /// The first request stops the transfers, and waits for the local changes.
    /// A second request does not wait. The operations then continue without the
    /// app, and their undo information is lost.
    ///
    /// The first request also fails if the app cannot save the texts of the user.
    pub fn can_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let can_forget_draft = self.can_forget_draft(window, cx);
        if self.is_closing {
            return true;
        }
        if !self.is_busy(cx) {
            if !can_forget_draft {
                self.discardable = self.draft(cx).map(|(_, draft)| draft);
            }
            return can_forget_draft;
        }
        self.is_closing = true;
        for model in self.models() {
            let model = model.read(cx);
            for activity in model.activities() {
                if activity.request.is_transfer() {
                    activity.cancel();
                }
            }
        }
        // A dialog covers the message in the window.
        if can_forget_draft && window.has_active_dialog(cx) {
            notices::inform(CLOSING, "To quit immediately, quit again.", window, cx);
        }
        cx.notify();
        false
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.can_close(window, cx) {
            window.remove_window();
        }
    }

    /// Closes the window after the last operation if the user requested it. A failed
    /// operation ends the request, because the user must see the reason.
    fn continue_closing(&mut self, report: &Report, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_closing {
            return;
        }
        // The request itself stopped the transfers.
        let has_failed = !matches!(report.result, Ok(_) | Err(Error::Canceled));
        if has_failed {
            self.is_closing = false;
            cx.notify();
        } else if !self.is_busy(cx) {
            // The commit can have used the message.
            if self.can_forget_draft(window, cx) {
                window.remove_window();
            } else {
                self.is_closing = false;
                self.discardable = self.draft(cx).map(|(_, draft)| draft);
                cx.notify();
            }
        }
    }

    fn is_busy(&self, cx: &App) -> bool {
        self.models()
            .any(|model| !model.read(cx).activities().is_empty())
    }

    fn models(&self) -> impl Iterator<Item = &Entity<RepositoryModel>> {
        let background = self.background.iter().map(|other| &other.model);
        self.model().into_iter().chain(background)
    }

    /// Runs a request in the open repository.
    fn perform(&self, request: impl Into<Request>, cx: &mut Context<Self>) {
        if let Some(model) = self.model().cloned() {
            model.update(cx, |model, cx| model.perform(request, cx));
        }
    }

    /// Reverses the newest operation in the window.
    fn undo(&mut self, _: &UndoOperation, window: &mut Window, cx: &mut Context<Self>) {
        let undo = dialogs::recovery::undo;
        self.step("Undo", Snapshot::newest, undo, window, cx);
    }

    /// Repeats the operation that the last undo in the window reversed.
    fn redo(&mut self, _: &RedoOperation, window: &mut Window, cx: &mut Context<Self>) {
        let redo = |entry: &JournalEntry,
                    model: &Entity<RepositoryModel>,
                    _: &mut Window,
                    cx: &mut App| {
            model.update(cx, |model, cx| model.redo(entry.id, cx));
        };
        self.step("Redo", Snapshot::last_undone, redo, window, cx);
    }

    /// Returns whether the undo keys and the menu Edit apply to the operations now. A
    /// field handles them first, and the window gets them if the field has no step.
    ///
    /// A user who edited the text expects another step of the text, not the undo of a
    /// commit.
    fn can_undo_with_keys(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let form = self.open.as_ref().map(|open| open.changes.read(cx).form());
        match form.filter(|form| form.focus_handle(cx).is_focused(window)) {
            Some(form) => !form.read(cx).is_edited(),
            None => !window.has_focused_input(cx),
        }
    }

    /// Reverses or repeats the entry that `find` returns. The engine explains the
    /// obstacle of an entry.
    fn step(
        &self,
        name: &str,
        find: fn(&Snapshot) -> Option<&JournalEntry>,
        step: fn(&JournalEntry, &Entity<RepositoryModel>, &mut Window, &mut App),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The repeats of the undo keys change only the text of a field.
        if held_keys::is_repeat(cx) {
            return;
        }
        let Some(model) = self.model().cloned() else {
            return;
        };
        let Some(snapshot) = model.read(cx).snapshot() else {
            return;
        };
        match find(snapshot).cloned() {
            Some(entry) => step(&entry, &model, window, cx),
            None => {
                notices::show_error(format!("{name} failed"), &Error::NothingToUndo, window, cx);
            }
        }
    }

    /// Pulls into the branch in the window, from the upstream in the window.
    fn pull(&self, cx: &mut Context<Self>) {
        let mode = Settings::get(cx).pull.mode();
        let snapshot = self.model().and_then(|model| model.read(cx).snapshot());
        if let Some(pull) = snapshot.map(|snapshot| snapshot.pull(mode)) {
            self.perform(pull, cx);
        }
    }

    fn stage_all(&mut self, _: &StageAll, _: &mut Window, cx: &mut Context<Self>) {
        let paths = self.paths(cx, |snapshot| {
            let changes = snapshot.status.changes.iter();
            changes
                .filter(|change| change.unstaged.is_some() && change.conflict.is_none())
                .map(|change| change.path.clone())
                .collect()
        });
        if !paths.is_empty() {
            self.perform(Operation::Stage { paths }, cx);
        }
    }

    fn unstage_all(&mut self, _: &UnstageAll, _: &mut Window, cx: &mut Context<Self>) {
        let paths = self.paths(cx, |snapshot| {
            let changes = snapshot.status.changes.iter();
            changes
                .filter(|change| change.staged.is_some())
                .flat_map(|change| [Some(change.path.clone()), change.old_path.clone()])
                .flatten()
                .collect()
        });
        if !paths.is_empty() {
            self.perform(Operation::Unstage { paths }, cx);
        }
    }

    fn paths(&self, cx: &App, select: impl FnOnce(&Snapshot) -> Vec<PathBuf>) -> Vec<PathBuf> {
        let snapshot = self.model().and_then(|model| model.read(cx).snapshot());
        snapshot
            .map(|snapshot| select(snapshot))
            .unwrap_or_default()
    }

    fn open_on_server(&mut self, _: &OpenOnServer, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = self.model().and_then(|model| model.read(cx).snapshot());
        match snapshot.and_then(|snapshot| snapshot.web_pages()) {
            Some(pages) => cx.open_url(&pages.repository()),
            None => notices::inform(
                "This repository has no website",
                "No remote has an address with a website that Nenrin knows.",
                window,
                cx,
            ),
        }
    }

    /// Opens the folder of the repository in another app.
    fn open_in(
        &mut self,
        kind: &str,
        select: impl FnOnce(&Values) -> Option<nenrin_macos::App>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(model) = self.model() else {
            return;
        };
        let folder = model.read(cx).repository().root().to_owned();
        dialogs::worktrees::open_in(&folder, kind, select, window, cx);
    }

    /// Runs `show` with the open repository.
    fn with_model(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        show: impl FnOnce(&Entity<RepositoryModel>, &mut Window, &mut App),
    ) {
        if let Some(model) = self.model().cloned() {
            show(&model, window, cx);
        }
    }

    /// Adds the commands that work without a repository.
    fn add_app_commands<E: gpui_kit::InteractiveElement>(element: E, cx: &mut Context<Self>) -> E {
        element
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| this.close(window, cx)))
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .on_action(|_: &Zoom, window, _| window.zoom_window())
            .on_action(|_: &About, window, cx| dialogs::settings::about(window, cx))
            .on_action(|_: &ShowSettings, window, cx| dialogs::settings::open(window, cx))
            .on_action(|_: &LargerText, _, cx| {
                Settings::update(cx, |values| values.change_text_size(true));
            })
            .on_action(|_: &SmallerText, _, cx| {
                Settings::update(cx, |values| values.change_text_size(false));
            })
            .on_action(|_: &ResetTextSize, _, cx| {
                Settings::update(cx, Values::reset_text_size);
            })
    }

    /// Adds the commands that need Git.
    fn add_git_commands<E: gpui_kit::InteractiveElement>(element: E, cx: &mut Context<Self>) -> E {
        element
            .on_action(cx.listener(|this, _: &ShowCommands, window, cx| {
                this.show_commands(window, cx);
            }))
            .on_action(cx.listener(|this, _: &SwitchRepository, window, cx| {
                this.show_repositories(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenRepository, window, cx| {
                this.select_folder(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloneRepository, window, cx| {
                if let GitState::Found(git) = &this.git {
                    dialogs::repositories::clone(git, &cx.entity(), window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CreateRepository, window, cx| {
                if let GitState::Found(git) = &this.git {
                    dialogs::repositories::create(git, &cx.entity(), window, cx);
                }
            }))
    }

    /// Adds the commands that need an open repository. macOS disables their
    /// menu items in a window without a repository.
    fn add_repository_commands<E: gpui_kit::InteractiveElement>(
        element: E,
        cx: &mut Context<Self>,
    ) -> E {
        element
            .on_action(cx.listener(|this, _: &ShowChanges, window, cx| {
                this.show_page(Page::Changes, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowHistory, window, cx| {
                this.show_page(Page::History, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowWorktrees, window, cx| {
                this.show_page(Page::Worktrees, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowStashes, window, cx| {
                this.show_page(Page::Stashes, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowUndoHistory, window, cx| {
                this.show_page(Page::Undo, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Find, window, cx| {
                if let Some(open) = &this.open {
                    open.find(window, cx);
                }
            }))
            .on_action(|_: &ToggleSidebar, _, cx| {
                Settings::update(cx, |values| values.hides_sidebar = !values.hides_sidebar);
            })
            .on_action(|_: &ToggleDiffLayout, _, cx| {
                Settings::update(cx, |values| {
                    values.diff_layout = match values.diff_layout {
                        DiffLayout::Unified => DiffLayout::Split,
                        DiffLayout::Split => DiffLayout::Unified,
                    };
                });
            })
            .on_action(|_: &ToggleLineWrap, _, cx| {
                Settings::update(cx, |values| values.wraps_lines = !values.wraps_lines);
            })
            .on_action(|_: &ToggleSpaces, _, cx| {
                Settings::update(cx, |values| values.ignores_spaces = !values.ignores_spaces);
            })
            .on_action(cx.listener(|this, _: &Refresh, _, cx| {
                if let Some(model) = this.model().cloned() {
                    model.update(cx, |model, cx| model.refresh(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &SwitchBranch, window, cx| {
                this.show_branches(window, cx);
            }))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(|this, _: &input::Undo, window, cx| {
                if this.can_undo_with_keys(window, cx) {
                    this.undo(&UndoOperation, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &input::Redo, window, cx| {
                if this.can_undo_with_keys(window, cx) {
                    this.redo(&RedoOperation, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Commit, window, cx| {
                if let Some(open) = &this.open {
                    let changes = open.changes.clone();
                    this.show_page(Page::Changes, window, cx);
                    changes.update(cx, |changes, cx| changes.commit(window, cx));
                }
            }))
            .on_action(cx.listener(Self::stage_all))
            .on_action(cx.listener(Self::unstage_all))
            .on_action(cx.listener(|this, _: &Fetch, _, cx| this.perform(Operation::Fetch, cx)))
            .on_action(cx.listener(|this, _: &Pull, _, cx| this.pull(cx)))
            .on_action(cx.listener(|this, _: &Push, window, cx| {
                this.with_model(window, cx, dialogs::remotes::push);
            }))
            .on_action(cx.listener(|this, _: &ManageRemotes, window, cx| {
                this.with_model(window, cx, dialogs::remotes::manage);
            }))
            .on_action(cx.listener(|this, _: &CreateBranch, window, cx| {
                this.with_model(window, cx, |model, window, cx| {
                    dialogs::branches::create(model, "HEAD", window, cx);
                });
            }))
            .on_action(cx.listener(|this, _: &Merge, window, cx| {
                this.with_model(window, cx, dialogs::branches::merge);
            }))
            .on_action(cx.listener(|this, _: &Rebase, window, cx| {
                this.with_model(window, cx, dialogs::branches::rebase);
            }))
            .on_action(cx.listener(|this, _: &SaveStash, window, cx| {
                this.with_model(window, cx, dialogs::stashes::save);
            }))
            .on_action(cx.listener(|this, _: &CreateTag, window, cx| {
                this.with_model(window, cx, |model, window, cx| {
                    dialogs::tags::create(model, "HEAD", window, cx);
                });
            }))
            .on_action(cx.listener(|this, _: &AddWorktree, window, cx| {
                this.with_model(window, cx, |model, window, cx| {
                    dialogs::worktrees::add(model, None, window, cx);
                });
            }))
            .on_action(cx.listener(|this, _: &OpenInTerminal, window, cx| {
                this.open_in("terminal", Values::terminal, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenInEditor, window, cx| {
                this.open_in("editor", Values::editor, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowInFinder, _, cx| {
                if let Some(model) = this.model() {
                    nenrin_macos::reveal_in_finder(model.read(cx).repository().root());
                }
            }))
            .on_action(cx.listener(Self::open_on_server))
    }

    fn render_content(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(open) = &self.open else {
            return self.render_welcome(window, cx).into_any_element();
        };
        let page = div()
            .size_full()
            .min_w_0()
            .bg(cx.theme().background)
            .child(open.view());
        if Settings::get(cx).hides_sidebar {
            return page.into_any_element();
        }
        h_resizable("columns")
            .child(
                resizable_panel()
                    .size(px(SIDEBAR_WIDTH))
                    .size_range(px(SIDEBAR_WIDTHS.0)..px(SIDEBAR_WIDTHS.1))
                    .child(open.sidebar.clone()),
            )
            .child(
                resizable_panel()
                    .size_range(open.min_width(window, cx)..Pixels::MAX)
                    .child(page),
            )
            .into_any_element()
    }
}

impl Open {
    fn view(&self) -> AnyView {
        match self.page {
            Page::Changes => self.changes.clone().into(),
            Page::History => self.history.clone().into(),
            Page::Worktrees => self.worktrees.clone().into(),
            Page::Stashes => self.stashes.clone().into(),
            Page::Undo => self.undo.clone().into(),
        }
    }

    /// Returns the smallest width for a page, so a wide sidebar does not push the buttons of the
    /// page out of the window. The changes page needs the most space. The other pages use the same
    /// width, so the sidebar does not change when the user opens another page.
    fn min_width(&self, window: &Window, cx: &App) -> Pixels {
        self.changes.read(cx).min_width(window)
    }

    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.page {
            Page::Changes => self.changes.focus_handle(cx),
            Page::History => self.history.focus_handle(cx),
            Page::Worktrees => self.worktrees.focus_handle(cx),
            Page::Stashes => self.stashes.focus_handle(cx),
            Page::Undo => self.undo.focus_handle(cx),
        }
    }

    /// Moves the focus to the search field of the page.
    fn find(&self, window: &mut Window, cx: &mut App) {
        match self.page {
            Page::Changes => self.changes.update(cx, |page, cx| page.find(window, cx)),
            Page::History => self.history.update(cx, |page, cx| page.find(window, cx)),
            // The other pages have short lists.
            Page::Worktrees | Page::Stashes | Page::Undo => {}
        }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (background, foreground, accent) = (theme.background, theme.foreground, theme.primary);
        let radius = theme.radius_lg;
        let has_git = matches!(self.git, GitState::Found(_));
        let has_repository = self.open.is_some();
        let content = v_flex()
            .id("window")
            .group(DROP_GROUP)
            .key_context(WINDOW_CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .bg(background)
            .text_color(foreground)
            .on_key_down(cx.listener(Self::return_to_page))
            .on_drop(cx.listener(Self::open_dropped));
        let content = Self::add_app_commands(content, cx);
        let content = if has_git {
            Self::add_git_commands(content, cx)
        } else {
            content
        };
        let content = if has_repository {
            Self::add_repository_commands(content, cx)
        } else {
            content
        };
        let status_bar = self
            .model()
            .cloned()
            .map(|model| self.render_status_bar(&model, cx));
        content
            .child(self.render_title_bar(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_content(window, cx)),
            )
            .children(status_bar)
            .child(
                div()
                    .absolute()
                    .inset_2()
                    .invisible()
                    .rounded(radius)
                    .border_2()
                    .border_color(accent)
                    .bg(accent.opacity(0.12))
                    .group_drag_over::<ExternalPaths>(DROP_GROUP, |style| style.visible()),
            )
            .when(self.is_closing, |this| {
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .bg(background.opacity(0.85))
                        .child(super::elements::reading(CLOSING, cx)),
                )
            })
    }
}

/// Returns the rebase with steps of the user if it failed without a change. Its dialog
/// has closed already, and the user must not lose the steps in it.
fn refused_rebase(report: &Report) -> Option<&Operation> {
    match (&report.request, &report.result) {
        (_, Ok(_) | Err(Error::Stopped(_))) => None,
        (Request::Perform(rebase @ Operation::RebaseCommits { .. }), Err(_)) => {
            report.entry.is_none().then_some(rebase)
        }
        _ => None,
    }
}

fn open_rebase_again(
    model: &Entity<RepositoryModel>,
    rebase: &Operation,
    window: &mut Window,
    cx: &mut App,
) {
    if let Operation::RebaseCommits { base, steps, head } = rebase {
        let (steps, head) = (steps.clone(), head.clone());
        dialogs::commits::rebase::open_again(model, *base, steps, head, window, cx);
    }
}

/// Lets Git and SSH ask for a password with a dialog of macOS. The app has no
/// terminal that could ask.
fn ask_with_dialogs(git: Git) -> Git {
    match std::env::current_exe() {
        Ok(program) => git
            .with_askpass(&program)
            .with_env(crate::ASKPASS_VARIABLE, "1"),
        Err(error) => {
            log::warn!("Git cannot ask for passwords: {error}");
            git
        }
    }
}

#[cfg(test)]
impl Shell {
    pub(super) fn sidebar(&self) -> Entity<Sidebar> {
        self.open.as_ref().unwrap().sidebar.clone()
    }

    pub(super) fn stashes(&self) -> Entity<StashesPage> {
        self.open.as_ref().unwrap().stashes.clone()
    }

    pub(super) fn undo_history(&self) -> Entity<UndoPage> {
        self.open.as_ref().unwrap().undo.clone()
    }

    pub(super) fn worktrees(&self) -> Entity<WorktreesPage> {
        self.open.as_ref().unwrap().worktrees.clone()
    }
}

#[cfg(test)]
mod focus_tests;

#[cfg(test)]
mod small_tests;

#[cfg(test)]
mod voiceover_tests;

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt as _};

    use gpui_kit::TestAppContext;
    use nenrin_git::{Control, MergeMode, testing::TestRepository};

    use super::*;
    use crate::ui::dialogs::testing::TestWindow;

    /// Creates a repository with a staged file.
    fn repository() -> TestRepository {
        let test = TestRepository::new();
        test.commit("Start");
        test.write("new.txt", "text");
        test.git(&["add", "new.txt"]);
        test
    }

    fn show(window: &mut TestWindow, test: &TestRepository) {
        let (shell, repository) = (window.shell.clone(), test.repository().clone());
        window.update(|window, cx| {
            shell.update(cx, |shell, cx| shell.install(repository, window, cx));
        });
    }

    fn draft(window: &TestWindow) -> SharedString {
        window.shell.read_with(&window.cx, |shell, cx| {
            let open = shell.open.as_ref().unwrap();
            open.changes.read(cx).form().read(cx).text(cx)
        })
    }

    /// Starts a commit, and shows another repository before the commit ends.
    fn commit_and_leave(window: &mut TestWindow, other: &TestRepository) {
        let (shell, repository) = (window.shell.clone(), other.repository().clone());
        window.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                let page = shell.open.as_ref().unwrap().changes.clone();
                page.update(cx, |page, cx| page.commit(window, cx));
                shell.install(repository, window, cx);
            });
        });
    }

    #[gpui_kit::test]
    fn each_repository_keeps_its_message(cx: &mut TestAppContext) {
        let (first, second) = (repository(), repository());
        let mut window = TestWindow::new(first.repository(), cx);
        window.write_to("Commit message", "Add a file");
        show(&mut window, &second);
        assert_eq!(draft(&window), "");
        window.write_to("Commit message", "Something else");
        show(&mut window, &first);
        assert_eq!(draft(&window), "Add a file");
        show(&mut window, &second);
        assert_eq!(draft(&window), "Something else");
    }

    /// Opens a window that keeps the messages in a file.
    fn window_with_drafts(
        file: &Path,
        test: &TestRepository,
        cx: &mut TestAppContext,
    ) -> TestWindow {
        let mut window = TestWindow::empty(cx);
        let (shell, file) = (window.shell.clone(), file.to_owned());
        window.update(|_, cx| shell.update(cx, |shell, _| shell.keep_drafts(file)));
        show(&mut window, test);
        window
    }

    fn close(window: &mut TestWindow) -> bool {
        let shell = window.shell.clone();
        let close = |window: &mut Window, cx: &mut App| {
            shell.update(cx, |shell, cx| shell.can_close(window, cx))
        };
        window.cx.update(close)
    }

    #[gpui_kit::test]
    fn the_next_start_has_the_message(cx: &mut TestAppContext) {
        let test = repository();
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("drafts.json");
        let saved = |test: &TestRepository| {
            let drafts = Drafts::open(file.clone());
            let draft = drafts.get(test.repository().root());
            draft.map(|draft| draft.message.clone())
        };

        let mut window = window_with_drafts(&file, &test, cx);
        window.write_to("Commit message", "Add a");
        assert!(close(&mut window));
        assert_eq!(saved(&test).unwrap(), "Add a");
        // The app also saves the message without a request to quit.
        window.write_to("Commit message", "Add a file");
        window.cx.executor().advance_clock(DRAFT_PAUSE);
        window.settle();
        assert_eq!(saved(&test).unwrap(), "Add a file");

        let mut window = window_with_drafts(&file, &test, cx);
        assert_eq!(draft(&window), "Add a file");
        window.press("cmd-enter");
        assert_eq!(draft(&window), "");
        assert!(close(&mut window));
        assert_eq!(saved(&test), None, "the commit has the message");
    }

    fn notices(window: &mut TestWindow) -> usize {
        window
            .cx
            .update(|window, cx| window.notifications(cx).len())
    }

    #[gpui_kit::test]
    fn the_app_does_not_quit_before_the_user_knows_about_an_unsaved_message(
        cx: &mut TestAppContext,
    ) {
        let test = repository();
        let folder = tempfile::tempdir().unwrap();
        // A file is in the place of the folder.
        let block = folder.path().join("Nenrin");
        fs::write(&block, "").unwrap();
        let file = block.join("drafts.json");
        let mut window = window_with_drafts(&file, &test, cx);
        assert!(close(&mut window), "there is no message");

        window.write_to("Commit message", "Add a");
        assert!(!close(&mut window));
        assert_eq!(notices(&mut window), 1);
        assert!(close(&mut window), "the user knows the consequence");
        // The answer applies only to the text that the user saw.
        window.write_to("Commit message", "Add a file");
        assert!(!close(&mut window));

        fs::remove_file(&block).unwrap();
        assert!(close(&mut window));
        let drafts = Drafts::open(file);
        let saved = drafts.get(test.repository().root()).unwrap();
        assert_eq!(saved.message, "Add a file");
    }

    #[gpui_kit::test]
    fn the_end_of_an_operation_does_not_discard_an_unsaved_message(cx: &mut TestAppContext) {
        let test = repository();
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("Nenrin"), "").unwrap();
        let file = folder.path().join("Nenrin/drafts.json");
        let mut window = window_with_drafts(&file, &test, cx);
        window.write_to("Commit message", "Add a file");
        let model = window.model();
        window.cx.update(|_, cx| {
            let paths = vec!["new.txt".into()];
            model.update(cx, |model, cx| {
                model.perform(Operation::Unstage { paths }, cx)
            });
        });
        assert!(!close(&mut window), "the operation runs");
        window.settle();
        assert_eq!(window.cx.windows().len(), 1);
        assert_eq!(notices(&mut window), 1);
        assert_eq!(draft(&window), "Add a file");
        assert!(close(&mut window));
    }

    /// Returns a repository that waits for the user, because `a.txt` has a conflict.
    fn conflict() -> TestRepository {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Start");
        test.git(&["switch", "--create", "feature"]);
        test.commit_file("a.txt", "two\n", "Write two");
        test.git(&["switch", "main"]);
        test.commit_file("a.txt", "three\n", "Write three");
        let merge = Operation::Merge {
            source: "feature".to_owned(),
            mode: MergeMode::Automatic,
            head: test.repository().head().unwrap(),
        };
        let execution = test.repository().perform(&merge, &Control::default());
        execution.result.unwrap();
        test
    }

    #[gpui_kit::test]
    fn the_edited_result_of_a_conflict_survives(cx: &mut TestAppContext) {
        let (test, other) = (conflict(), repository());
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("drafts.json");
        let result = |window: &mut TestWindow| {
            window.settle();
            window.shell.read_with(&window.cx, |shell, cx| {
                let draft = shell.draft(cx).unwrap().1;
                draft
                    .results
                    .get(Path::new("a.txt"))
                    .map(|it| it.text.clone())
            })
        };
        let mut window = window_with_drafts(&file, &test, cx);
        window.click("Edit result");
        assert_eq!(result(&mut window), None, "the text has no change");
        window.write_to("Result", "two and three\n");
        // The app saves the text without a request to quit.
        window.cx.executor().advance_clock(DRAFT_PAUSE);
        window.settle();
        let content = fs::read_to_string(&file).unwrap();
        assert!(content.contains("two and three"), "{content}");
        show(&mut window, &other);
        show(&mut window, &test);
        assert_eq!(result(&mut window).as_deref(), Some("two and three\n"));
        assert!(close(&mut window));

        let mut window = window_with_drafts(&file, &test, cx);
        assert_eq!(result(&mut window).as_deref(), Some("two and three\n"));
        window.click("Save");
        assert_eq!(test.read("a.txt").unwrap(), "two and three\n");
        assert_eq!(result(&mut window), None);
        assert!(close(&mut window));
        let drafts = Drafts::open(file);
        assert!(drafts.is_empty(), "the file on the disk has the text");
    }

    #[gpui_kit::test]
    fn a_text_of_an_ended_conflict_survives(cx: &mut TestAppContext) {
        let test = conflict();
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("drafts.json");
        let mut window = window_with_drafts(&file, &test, cx);
        window.click("Edit result");
        window.write_to("Result", "two and three\n");
        assert!(close(&mut window));
        test.git(&["merge", "--abort"]);

        for _ in 0..2 {
            let mut window = window_with_drafts(&file, &test, cx);
            assert!(window.has("Copy the text"));
            assert!(close(&mut window));
            let content = fs::read_to_string(&file).unwrap();
            assert!(content.contains("two and three"), "{content}");
        }
        let mut window = window_with_drafts(&file, &test, cx);
        window.click("Discard");
        window.click("Discard text");
        assert!(!window.has("Copy the text"));
        assert!(close(&mut window));
        assert!(Drafts::open(file).is_empty());
    }

    #[gpui_kit::test]
    fn a_text_without_a_known_conflict_enters_no_editor(cx: &mut TestAppContext) {
        let test = conflict();
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("drafts.json");
        let mut window = window_with_drafts(&file, &test, cx);
        window.click("Edit result");
        window.write_to("Result", "two and three\n");
        assert!(close(&mut window));
        // An older version of the app did not write the versions of the conflict.
        let content = fs::read(&file).unwrap();
        let mut drafts: serde_json::Value = serde_json::from_slice(&content).unwrap();
        for draft in drafts.as_object_mut().unwrap().values_mut() {
            let result = draft["results"]["a.txt"].as_object_mut().unwrap();
            result.remove("conflict");
        }
        fs::write(&file, drafts.to_string()).unwrap();

        let mut window = window_with_drafts(&file, &test, cx);
        assert!(window.has("Copy the text"));
        assert!(window.has("Edit result"), "the editor is closed");
    }

    #[gpui_kit::test]
    fn an_abort_in_the_background_discards_the_text(cx: &mut TestAppContext) {
        let (test, other) = (conflict(), repository());
        let mut window = TestWindow::new(test.repository(), cx);
        window.click("Edit result");
        window.write_to("Result", "two and three\n");
        let step = test.repository().status().unwrap().step;
        let (shell, repository) = (window.shell.clone(), other.repository().clone());
        window.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                shell.perform(Operation::Abort { step }, cx);
                shell.install(repository, window, cx);
            });
        });
        window.settle();
        assert_eq!(test.read("a.txt").unwrap(), "three\n");
        show(&mut window, &test);
        assert!(!window.has("Copy the text"));
    }

    #[gpui_kit::test]
    fn the_app_does_not_quit_before_the_user_knows_about_an_unsaved_result(
        cx: &mut TestAppContext,
    ) {
        let test = conflict();
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("Nenrin"), "").unwrap();
        let file = folder.path().join("Nenrin/drafts.json");
        let mut window = window_with_drafts(&file, &test, cx);
        window.click("Edit result");
        assert!(close(&mut window), "there is no text");
        window.write_to("Result", "two and three\n");
        assert!(!close(&mut window));
        assert!(close(&mut window), "the user knows the consequence");
    }

    #[gpui_kit::test]
    fn the_changed_message_of_a_commit_survives(cx: &mut TestAppContext) {
        let (test, other) = (repository(), repository());
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("drafts.json");
        let mut window = window_with_drafts(&file, &test, cx);
        window.write_to("Commit message", "A draft");
        window.click("Amend");
        assert_eq!(draft(&window), "Start");
        window.write_to("Commit message", "Start again");
        show(&mut window, &other);
        show(&mut window, &test);
        assert_eq!(draft(&window), "A draft");
        window.click("Amend");
        assert_eq!(draft(&window), "Start again");
        assert!(close(&mut window));

        let mut window = window_with_drafts(&file, &test, cx);
        assert_eq!(draft(&window), "A draft");
        window.click("Amend");
        assert_eq!(draft(&window), "Start again");
        window.press("cmd-enter");
        assert_eq!(subjects(&test, "main"), "Start again");
        assert_eq!(draft(&window), "A draft");
        // The commit has the text now.
        window.click("Amend");
        assert_eq!(draft(&window), "Start again");
        assert!(close(&mut window));
        let content = fs::read_to_string(&file).unwrap();
        assert!(!content.contains("Start again"), "{content}");
    }

    #[gpui_kit::test]
    fn a_refused_commit_keeps_the_window_and_its_message(cx: &mut TestAppContext) {
        let test = repository();
        refuse_commits(&test);
        let mut window = TestWindow::new(test.repository(), cx);
        window.write_to("Commit message", "Add a file");
        start_commit(&mut window);
        assert!(!close(&mut window), "the commit runs");
        window.settle();
        assert_eq!(window.cx.windows().len(), 1);
        assert_eq!(draft(&window), "Add a file");
        assert!(window.has("Show details"), "the window shows the reason");
    }

    fn subjects(test: &TestRepository, branch: &str) -> String {
        let log = test.git(&["log", "--format=%s", branch]);
        log.lines().collect::<Vec<_>>().join(", ")
    }

    #[gpui_kit::test]
    fn a_commit_enters_only_the_branch_in_the_window(cx: &mut TestAppContext) {
        let test = repository();
        test.git(&["branch", "feature"]);
        let mut window = TestWindow::new(test.repository(), cx);
        window.write_to("Commit message", "Add a file");
        test.git(&["switch", "feature"]);
        window.press("cmd-enter");
        assert_eq!(subjects(&test, "feature"), "Start");
        assert_eq!(draft(&window), "Add a file");
        // The button names the other branch now, so the user has seen it.
        let head = window.model().read_with(&window.cx, |model, _| {
            model.snapshot().unwrap().status.head.clone()
        });
        assert_eq!(head.branch(), Some("feature"));
        window.press("cmd-enter");
        assert_eq!(subjects(&test, "feature"), "Add a file, Start");
        assert_eq!(subjects(&test, "main"), "Start");
    }

    #[gpui_kit::test]
    fn a_commit_can_follow_an_unknown_commit(cx: &mut TestAppContext) {
        let test = repository();
        let mut window = TestWindow::new(test.repository(), cx);
        window.write_to("Commit message", "Add a file");
        test.git(&["commit", "--allow-empty", "--only", "--message", "Unknown"]);
        window.press("cmd-enter");
        assert_eq!(subjects(&test, "main"), "Add a file, Unknown, Start");
    }

    #[gpui_kit::test]
    fn an_amended_commit_does_not_replace_an_unknown_commit(cx: &mut TestAppContext) {
        let test = repository();
        let mut window = TestWindow::new(test.repository(), cx);
        window.click("Amend");
        test.git(&["commit", "--allow-empty", "--only", "--message", "Unknown"]);
        window.press("cmd-enter");
        assert_eq!(subjects(&test, "main"), "Unknown, Start");
    }

    #[gpui_kit::test]
    fn an_undo_needs_the_operation_and_the_position_in_the_window(cx: &mut TestAppContext) {
        let test = repository();
        let create = |name: &str| {
            let operation = Operation::CreateBranch {
                name: name.to_owned(),
                start: "HEAD".to_owned(),
                switches: false,
            };
            let execution = test.repository().perform(&operation, &Control::default());
            execution.result.unwrap();
        };
        let undone = || -> Vec<bool> {
            let journal = test.repository().journal().unwrap();
            journal.iter().map(|entry| entry.is_undone).collect()
        };
        create("first");
        let mut window = TestWindow::new(test.repository(), cx);
        // A second window creates another branch.
        create("second");
        window.press("cmd-z");
        assert_eq!(undone(), [false, false]);
        window.press("cmd-z");
        assert_eq!(
            undone(),
            [true, false],
            "the window shows the new operation now"
        );

        test.commit("Unknown");
        for keys in ["cmd-z", "shift-cmd-z"] {
            window.press(keys);
            assert_eq!(undone(), [true, false], "{keys}");
            test.commit("Unknown");
        }
    }

    #[gpui_kit::test]
    fn the_undo_keys_after_a_commit_reverse_the_commit(cx: &mut TestAppContext) {
        let test = repository();
        let mut window = TestWindow::new(test.repository(), cx);
        window.write_to("Commit message", "Add a file");
        window.press("cmd-enter");
        assert_eq!(window.is_focused("Commit message"), Some(true));
        window.press("cmd-z");
        assert_eq!(subjects(&test, "main"), "Start");
        window.press("shift-cmd-z");
        assert_eq!(subjects(&test, "main"), "Add a file, Start");
        window.update(|window, cx| window.dispatch_action(Box::new(input::Undo), cx));
        assert_eq!(subjects(&test, "main"), "Start");
    }

    #[gpui_kit::test]
    fn the_undo_keys_in_an_edited_message_reverse_no_operation(cx: &mut TestAppContext) {
        let test = repository();
        let mut window = TestWindow::new(test.repository(), cx);
        window.write_to("Commit message", "Add a file");
        window.press("cmd-enter");
        window.insert("Next");
        for _ in 0..3 {
            window.press("cmd-z");
        }
        assert_eq!(draft(&window), "");
        // The menu Edit sends the action without a key.
        window.update(|window, cx| window.dispatch_action(Box::new(input::Undo), cx));
        assert_eq!(subjects(&test, "main"), "Add a file, Start");
        for _ in 0..3 {
            window.press("shift-cmd-z");
        }
        assert_eq!(draft(&window), "Next");

        // The command of the title bar names the operation, so it always works.
        window.click("Undo: Commit “Add a file”");
        assert_eq!(subjects(&test, "main"), "Start");
        window.click("Commit message");
        for _ in 0..3 {
            window.press("shift-cmd-z");
        }
        assert_eq!(subjects(&test, "main"), "Start");
    }

    #[gpui_kit::test]
    fn the_undo_keys_in_a_search_field_reverse_no_operation(cx: &mut TestAppContext) {
        let test = repository();
        let mut window = TestWindow::new(test.repository(), cx);
        window.write_to("Commit message", "Add a file");
        window.press("cmd-enter");
        window.press("cmd-f");
        window.press("cmd-z");
        assert_eq!(subjects(&test, "main"), "Add a file, Start");
        window.press("escape");
        window.press("cmd-1");
        window.press("cmd-z");
        assert_eq!(subjects(&test, "main"), "Start");
    }

    #[gpui_kit::test]
    fn no_commit_follows_a_failed_stage(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        test.write("first.txt", "text");
        test.write("second.txt", "text");
        let mut window = TestWindow::new(test.repository(), cx);
        window.write_to("Commit message", "Add both files");
        // Another app stages one file and deletes the other one.
        test.git(&["add", "first.txt"]);
        fs::remove_file(test.repository().root().join("second.txt")).unwrap();
        start_commit(&mut window);
        window.settle();
        assert_eq!(test.git(&["log", "-1", "--format=%s"]).trim(), "Start");
        assert_eq!(draft(&window), "Add both files");
    }

    /// Starts a commit, and returns before it ends.
    fn start_commit(window: &mut TestWindow) {
        let shell = window.shell.clone();
        window.cx.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                let page = shell.open.as_ref().unwrap().changes.clone();
                page.update(cx, |page, cx| page.commit(window, cx));
            });
        });
    }

    /// Adds a hook that refuses every commit.
    fn refuse_commits(test: &TestRepository) -> PathBuf {
        let hook = test.repository().git_folder().join("hooks/pre-commit");
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        hook
    }

    #[gpui_kit::test]
    fn no_message_offers_an_undo_in_another_repository(cx: &mut TestAppContext) {
        let (first, second) = (repository(), repository());
        let mut window = TestWindow::new(first.repository(), cx);
        window.write_to("Commit message", "Add a file");
        window.press("cmd-enter");
        assert!(window.has("Undo"));
        show(&mut window, &second);
        assert!(!window.has("Undo"));

        // The commit ends after the window shows the other repository.
        window.write_to("Commit message", "Add a file");
        commit_and_leave(&mut window, &first);
        window.settle();
        assert_eq!(subjects(&second, "main"), "Add a file, Start");
        assert_eq!(notices(&mut window), 1);
        assert!(!window.has("Undo"));
    }

    #[gpui_kit::test]
    fn an_error_stays_in_another_repository(cx: &mut TestAppContext) {
        let (first, second) = (repository(), repository());
        refuse_commits(&first);
        let mut window = TestWindow::new(first.repository(), cx);
        window.write_to("Commit message", "Add a file");
        window.press("cmd-enter");
        show(&mut window, &second);
        assert!(window.has("Show details"));
    }

    #[gpui_kit::test]
    fn an_amended_commit_in_the_background_uses_its_message(cx: &mut TestAppContext) {
        let (first, second) = (repository(), repository());
        let mut window = TestWindow::new(first.repository(), cx);
        window.write_to("Commit message", "A draft");
        window.click("Amend");
        window.write_to("Commit message", "Start again");
        commit_and_leave(&mut window, &second);
        window.settle();
        assert_eq!(subjects(&first, "main"), "Start again");
        let draft = window.shell.read_with(&window.cx, |shell, _| {
            shell.drafts.get(first.repository().root()).cloned()
        });
        let draft = draft.unwrap();
        assert_eq!((&*draft.message, draft.amended), ("A draft", None));
    }

    #[gpui_kit::test]
    fn a_commit_in_the_background_uses_its_message(cx: &mut TestAppContext) {
        let (first, second) = (repository(), repository());
        let hook = refuse_commits(&first);
        let mut window = TestWindow::new(first.repository(), cx);
        window.write_to("Commit message", "Add a file");

        // A refused commit keeps the message for the next attempt.
        commit_and_leave(&mut window, &second);
        show(&mut window, &first);
        assert_eq!(draft(&window), "Add a file");

        fs::remove_file(&hook).unwrap();
        commit_and_leave(&mut window, &second);
        show(&mut window, &first);
        assert_eq!(draft(&window), "");
        let subject = first.git(&["log", "-1", "--format=%s"]);
        assert_eq!(subject.trim(), "Add a file");
    }
}
