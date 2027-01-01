//! The page with the state of all worktrees.

use std::{
    cmp::Reverse,
    collections::VecDeque,
    ops::Range,
    path::{Path, PathBuf},
};

use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Div, Entity, FocusHandle, Focusable,
    Hsla, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Rems, Render,
    Role, ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Task, UniformListScrollHandle, Window,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::ContextMenuExt as _,
        radio::{Radio, RadioGroup},
        scroll::Scrollbar,
        spinner::Spinner,
        tag::Tag,
        tooltip::Tooltip,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    rems, uniform_list,
};
use nenrin_git::{
    Error, Head, InProgress, Merged, Operation, Worktree, WorktreeOverview, short_name,
};

use crate::{
    actions::{
        AddWorktree, Confirm, CopyRow, LIST_CONTEXT, Refresh, Remove, SelectFirst, SelectLast,
        SelectNext, SelectPrevious, dispatch,
    },
    assets::IconName,
    format,
    model::{Destination, RepositoryEvent, RepositoryModel, Request},
    theme::{BODY, CAPTION},
    ui::{
        dialogs::worktrees as commands,
        elements::{
            button_caption, button_line, button_line_caption, copy, empty_actions, explained,
            header, icon_button, item_row, list_item, quiet_icon, reading, state_tag,
        },
        notices,
        selection::Selection,
        sidebar::{distance, worktree_name},
    },
};

/// Three lines of text with space around them.
const ROW_HEIGHT: Rems = rems(5.25);
/// The name for the elements that appear while the pointer is over a row.
const ROW_GROUP: &str = "worktree";
const IN_THIS_WINDOW: &str = "In this window";
const REMOVING: &str = "Removing…";

/// The order of the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Order {
    /// The worktree with the newest commit is the first.
    #[default]
    LatestCommit,
    Name,
}

/// The state of the worktrees, as far as the page knows it.
enum Content {
    Reading,
    Failed(SharedString),
    /// The worktrees in the order of the list.
    Worktrees(Vec<WorktreeOverview>),
}

pub struct WorktreesPage {
    model: Entity<RepositoryModel>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    content: Content,
    order: Order,
    selection: Selection<PathBuf>,
    /// Whether the worktrees can have another state than the list shows. Only a
    /// visible page reads them, because the reading takes time.
    is_outdated: bool,
    is_reading: bool,
    /// The finished worktrees that the page still has to remove.
    removals: VecDeque<Operation>,
    /// The number of worktrees that the user wanted to remove together.
    removal_count: usize,
    /// The preparation of the question before these removals. A second click starts
    /// it again.
    question: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for WorktreesPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Order {
    const ALL: [Self; 2] = [Self::LatestCommit, Self::Name];

    const fn label(self) -> &'static str {
        match self {
            Self::LatestCommit => "Newest first",
            Self::Name => "By name",
        }
    }

    fn sort(self, worktrees: &mut [WorktreeOverview]) {
        let name = |overview: &WorktreeOverview| worktree_name(&overview.worktree).to_lowercase();
        match self {
            // Worktrees with the same commit keep a fixed order.
            Self::LatestCommit => worktrees
                .sort_by_cached_key(|overview| (Reverse(overview.committed_at), name(overview))),
            Self::Name => worktrees.sort_by_cached_key(name),
        }
    }
}

impl WorktreesPage {
    pub fn new(
        model: Entity<RepositoryModel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let subscriptions = vec![
            cx.subscribe_in(&model, window, Self::handle),
            cx.observe(&model, |_, _, cx| cx.notify()),
            // The model does not see the files of other worktrees. The page reads
            // them again when the user returns to the page or to the app.
            cx.on_focus_in(&focus, window, |this, _, cx| this.set_outdated(cx)),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.set_outdated(cx);
                }
            }),
        ];
        Self {
            model,
            focus,
            scroll: UniformListScrollHandle::new(),
            content: Content::Reading,
            order: Order::default(),
            selection: Selection::default(),
            is_outdated: true,
            is_reading: false,
            removals: VecDeque::new(),
            removal_count: 0,
            question: Task::ready(()),
            _subscriptions: subscriptions,
        }
    }

    fn handle(
        &mut self,
        _: &Entity<RepositoryModel>,
        event: &RepositoryEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            RepositoryEvent::Refreshed => {
                self.forget_removed(cx);
                self.set_outdated(cx);
            }
            RepositoryEvent::Performed(report) => {
                if let Request::Perform(operation) = &report.request
                    && self.removals.front() == Some(operation)
                {
                    self.continue_removal(&report.result.as_ref().err(), window, cx);
                }
            }
            RepositoryEvent::Show(_) => {}
        }
    }

    fn set_outdated(&mut self, cx: &mut Context<Self>) {
        self.is_outdated = true;
        cx.notify();
    }

    fn worktrees(&self) -> &[WorktreeOverview] {
        match &self.content {
            Content::Worktrees(worktrees) => worktrees,
            Content::Reading | Content::Failed(_) => &[],
        }
    }

    fn paths(&self) -> Vec<PathBuf> {
        self.worktrees()
            .iter()
            .map(|overview| overview.worktree.path.clone())
            .collect()
    }

    /// Shows other worktrees, and keeps the selection.
    fn set_worktrees(&mut self, mut worktrees: Vec<WorktreeOverview>, cx: &mut Context<Self>) {
        let previous = self.paths();
        self.order.sort(&mut worktrees);
        self.content = Content::Worktrees(worktrees);
        self.selection.update(&previous, &self.paths());
        cx.notify();
    }

    /// Removes the rows whose worktrees do not exist any more. The page does not
    /// need to read the other worktrees for this.
    fn forget_removed(&mut self, cx: &mut Context<Self>) {
        let Content::Worktrees(worktrees) = &self.content else {
            return;
        };
        let Some(snapshot) = self.model.read(cx).snapshot().cloned() else {
            return;
        };
        let exists = |overview: &&WorktreeOverview| {
            let mut known = snapshot.worktrees.iter();
            known.any(|worktree| worktree.path == overview.worktree.path)
        };
        let worktrees = worktrees.iter().filter(exists).cloned().collect();
        self.set_worktrees(worktrees, cx);
    }

    /// Reads all worktrees in the background.
    fn read(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.is_outdated = false;
        self.is_reading = true;
        let repository = self.model.read(cx).repository().clone();
        let reading = cx.background_spawn(async move { repository.worktree_overview() });
        cx.spawn_in(window, async move |this, cx| {
            let result = reading.await;
            // The window can show another repository.
            let _ = this.update_in(cx, |this, window, cx| {
                this.is_reading = false;
                this.install(result, window, cx);
            });
        })
        .detach();
    }

    fn install(
        &mut self,
        result: Result<Vec<WorktreeOverview>, Error>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(worktrees) => {
                // The list is also empty after an error.
                let was_empty = self.worktrees().is_empty();
                self.set_worktrees(worktrees, cx);
                if was_empty
                    && self.selection.is_free(&self.focus, window)
                    && let Some(first) = self.paths().first()
                {
                    self.selection.select(first.clone());
                }
            }
            Err(error) => {
                log::warn!("the worktrees are not readable: {error}");
                self.content = Content::Failed(error.to_string().into());
                cx.notify();
            }
        }
    }

    fn set_order(&mut self, order: Order, cx: &mut Context<Self>) {
        self.order = order;
        if let Content::Worktrees(worktrees) = &mut self.content {
            order.sort(worktrees);
        }
        cx.notify();
    }

    fn step(&mut self, distance: isize, cx: &mut Context<Self>) {
        let paths = self.paths();
        self.selection.step(distance, false, &paths);
        let cursor = self.selection.cursor();
        if let Some(index) = paths.iter().position(|path| Some(path) == cursor) {
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    fn find(&self, path: &Path) -> Option<&WorktreeOverview> {
        let mut worktrees = self.worktrees().iter();
        worktrees.find(|overview| overview.worktree.path == path)
    }

    fn selected(&self) -> Option<&WorktreeOverview> {
        self.find(self.selection.cursor()?)
    }

    /// Shows a worktree in this window.
    fn open(&self, worktree: &Worktree, cx: &mut Context<Self>) {
        if !worktree.is_missing {
            let destination = Destination::Repository(worktree.path.clone());
            self.model
                .update(cx, |model, cx| model.show(destination, cx));
        }
    }

    fn remove(&self, overview: &WorktreeOverview, window: &mut Window, cx: &mut Context<Self>) {
        if commands::can_prune(&overview.worktree) {
            commands::prune(&self.model, &overview.worktree, window, cx);
        } else {
            let is_merged = is_merged(overview);
            commands::remove(&self.model, &overview.worktree, is_merged, window, cx);
        }
    }

    /// Forgets all worktrees whose folders are missing.
    fn prune_all(&self, window: &mut Window, cx: &mut Context<Self>) {
        let worktrees = self.worktrees().iter().map(|overview| &overview.worktree);
        let missing: Vec<_> = worktrees
            .filter(|worktree| commands::can_prune(worktree))
            .cloned()
            .collect();
        commands::prune_all(&self.model, &missing, window, cx);
    }

    /// Returns the worktrees whose work is complete.
    fn finished(&self, cx: &App) -> Vec<Worktree> {
        let root = self.model.read(cx).repository().root();
        self.worktrees()
            .iter()
            .filter(|overview| {
                is_finished(overview)
                    && commands::removal_obstacle(&overview.worktree, root).is_none()
            })
            .map(|overview| overview.worktree.clone())
            .collect()
    }

    fn remove_finished(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let start = move |operations: Vec<Operation>, cx: &mut App| {
            // The window can show another repository.
            let _ = this.update(cx, |this, cx| {
                this.removal_count = operations.len();
                this.removals = operations.into();
                this.remove_next(cx);
            });
        };
        self.question =
            commands::remove_finished(&self.model, self.finished(cx), start, window, cx);
    }

    fn remove_next(&mut self, cx: &mut Context<Self>) {
        if let Some(operation) = self.removals.front().cloned() {
            self.model
                .update(cx, |model, cx| model.perform(operation, cx));
        }
    }

    /// Removes the next worktree. An error ends the removal, because its message
    /// would disappear behind the message about the next worktree.
    fn continue_removal(
        &mut self,
        error: &Option<&Error>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(error) = error {
            let count = self.removal_count - self.removals.len();
            self.removals.clear();
            let total = format::count(self.removal_count, "worktree");
            let title = format!("Nenrin removed {count} of {total}");
            notices::show_error(title, error, window, cx);
            return;
        }
        self.removals.pop_front();
        if self.removals.is_empty() {
            let count = format::count(self.removal_count, "worktree");
            notices::inform(format!("Removed {count}"), "The branches stay.", window, cx);
        }
        self.remove_next(cx);
    }
}

/// Returns whether the default branch has the commits or the changes of a
/// worktree.
fn is_merged(overview: &WorktreeOverview) -> bool {
    matches!(overview.merged, Merged::Commits | Merged::Changes)
}

/// Returns whether a worktree served its purpose. A new branch without commits
/// is not finished, although the default branch contains all its commits.
fn is_finished(overview: &WorktreeOverview) -> bool {
    is_merged(overview)
        && overview.has_own_commits
        && overview.changes == 0
        && overview.in_progress.is_none()
        && !overview.worktree.is_missing
}

/// A fact about a worktree with its icon and color.
struct State {
    icon: Option<IconName>,
    text: String,
    color: Hsla,
}

/// Describes the work in a worktree. The most urgent fact is the first.
/// `default_branch` is a full name.
fn states(overview: &WorktreeOverview, default_branch: Option<&str>, cx: &App) -> Vec<State> {
    let theme = cx.theme();
    let quiet = theme.muted_foreground;
    let mut states = Vec::new();
    let mut add = |icon: Option<IconName>, text: String, color: Hsla| {
        states.push(State { icon, text, color });
    };
    if let Some(reason) = &overview.worktree.lock {
        let text = if reason.trim().is_empty() {
            "Locked".to_owned()
        } else {
            format!("Locked: {}", reason.lines().next().unwrap_or_default())
        };
        add(Some(IconName::Lock), text, quiet);
    }
    if overview.worktree.is_missing {
        let text = "The folder is missing".to_owned();
        add(Some(IconName::TriangleAlert), text, theme.red);
        return states;
    }
    if overview.conflicts > 0 {
        let text = format::count(overview.conflicts, "conflict");
        add(Some(IconName::GitMergeConflict), text, theme.red);
    }
    if let Some(operation) = &overview.in_progress {
        add(None, progress(operation), theme.yellow);
    }
    if overview.changes > 0 {
        let text = format::count(overview.changes, "changed file");
        add(Some(IconName::FileDiff), text, theme.yellow);
    } else {
        add(None, "No changes".to_owned(), quiet);
    }
    if let Some(upstream) = &overview.upstream {
        if upstream.is_gone {
            add(None, "The remote branch is gone".to_owned(), quiet);
        } else if let Some(distance) = distance(upstream) {
            add(None, distance, theme.foreground);
        }
    }
    // During an operation, HEAD is not at the commits of the branch.
    if is_merged(overview) && overview.in_progress.is_none() {
        if overview.has_own_commits {
            let branch = default_branch.map_or("the default branch", short_name);
            let text = format!("All changes are in {branch}");
            add(Some(IconName::CircleCheck), text, theme.green);
        } else {
            add(None, "No commits of its own".to_owned(), quiet);
        }
    }
    states
}

/// Describes an operation that waits for the user.
fn progress(operation: &InProgress) -> String {
    match operation {
        InProgress::Merge => "Merge in progress".to_owned(),
        InProgress::Rebase { step, total, .. } => format!("Rebase at step {step} of {total}"),
        InProgress::CherryPick => "Cherry-pick in progress".to_owned(),
        InProgress::Revert => "Revert in progress".to_owned(),
        InProgress::Patches { step, total } => format!("Patch {step} of {total}"),
        InProgress::Bisect => "Bisect in progress".to_owned(),
    }
}

impl WorktreesPage {
    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let finished = self.finished(cx).len();
        let is_removing = !self.removals.is_empty();
        let selected = Order::ALL.iter().position(|order| *order == self.order);
        header("Worktrees", cx)
            .child(div().flex_1())
            .when(finished > 1 || is_removing, |this| {
                let count = format::count(finished, "finished worktree");
                let label = SharedString::from(format!("Remove {count}…"));
                this.child(
                    Button::new("remove-finished")
                        .ghost()
                        .small()
                        .icon(IconName::Trash)
                        // A narrow window cuts the text and keeps the other controls.
                        .min_w_0()
                        .flex_shrink(1.)
                        .accessibility_label(label.clone())
                        .tooltip(label.clone())
                        .child(div().min_w_0().truncate().child(label))
                        .loading(is_removing)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.remove_finished(window, cx);
                        })),
                )
            })
            .when(self.worktrees().len() > 1, |this| {
                this.child(
                    RadioGroup::horizontal("order")
                        .flex_none()
                        .px_1()
                        .selected_index(selected)
                        .children(Order::ALL.map(|order| Radio::from(order.label()).xsmall()))
                        .on_change(cx.listener(|this, index: &usize, _, cx| {
                            this.set_order(Order::ALL[*index], cx);
                        })),
                )
            })
            .child(
                Button::new("new-worktree")
                    .outline()
                    .small()
                    .icon(IconName::Plus)
                    .label("New worktree…")
                    .on_click(dispatch(AddWorktree)),
            )
    }

    /// Shows a worktree. The list of GPUI Kit knows its selected row only by its position, so a
    /// uniform list draws only the visible rows, and [`Selection`] keeps the selected worktree.
    fn render_row(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(overview) = self.worktrees().get(index) else {
            return div().into_any_element();
        };
        let worktree = &overview.worktree;
        let model = self.model.read(cx);
        let is_open = worktree.path == model.repository().root();
        let default_branch = model
            .snapshot()
            .and_then(|snapshot| snapshot.default_branch.as_deref());
        let states = states(overview, default_branch, cx);
        let is_removing = model.is_performing(|request| {
            matches!(request, Request::Perform(Operation::RemoveWorktree { path, .. })
                if *path == worktree.path)
        });
        let theme = cx.theme();
        let name = worktree_name(worktree);
        let texts = states.iter().map(|state| state.text.clone());
        let label: Vec<String> = [name.to_string(), worktree.head.label()]
            .into_iter()
            .chain(texts)
            .collect();
        let is_selected = self.selection.contains(&worktree.path);
        let is_current = self.focus.is_focused(window) && is_selected;
        let (_, location) = format::name_and_location(&worktree.path);
        let age = overview
            .committed_at
            .map(|time| (time, format::age(time, format::now())));
        let description = [
            is_open.then_some(IN_THIS_WINDOW),
            is_removing.then_some(REMOVING),
            Some(&overview.subject),
            age.as_ref().map(|(_, age)| age.as_str()),
            Some(&location),
        ];
        let description: Vec<&str> = description
            .into_iter()
            .flatten()
            .filter(|text| !text.is_empty())
            .collect();
        let description = description.join(", ");

        let icon = if is_open {
            Icon::new(IconName::Check).small().text_color(theme.primary)
        } else {
            quiet_icon(IconName::FolderGit2, cx)
        };
        let head_icon = match worktree.head {
            Head::Detached(_) => IconName::GitCommitHorizontal,
            _ => IconName::GitBranch,
        };
        let title = h_flex()
            .min_w_0()
            .gap_2()
            .child(button_line("name", name).font_semibold())
            .child(
                h_flex()
                    .min_w_0()
                    .gap_1()
                    .text_color(theme.muted_foreground)
                    .child(quiet_icon(head_icon, cx).xsmall())
                    .child(button_line("head", worktree.head.label())),
            )
            .when(is_open, |this| {
                this.child(state_tag(Tag::primary().outline(), IN_THIS_WINDOW))
            });
        let facts = h_flex()
            .min_w_0()
            .gap_4()
            .overflow_hidden()
            .text_size(CAPTION)
            .children(states.into_iter().enumerate().map(|(index, state)| {
                h_flex()
                    .min_w_0()
                    .gap_1()
                    .text_color(state.color)
                    .children(
                        state
                            .icon
                            .map(|icon| Icon::new(icon).xsmall().text_color(state.color)),
                    )
                    .child(button_line(("state", index), state.text))
            }));
        let commit = h_flex()
            .min_w_0()
            .gap_2()
            .child(button_line_caption("subject", overview.subject.clone(), cx))
            .children(age.map(|(time, age)| {
                button_caption(age, cx)
                    .id("age")
                    .flex_none()
                    .tooltip(move |window, cx| {
                        Tooltip::new(format::date_time(time)).build(window, cx)
                    })
            }));

        let row = list_item(("worktree", index), label.join(", "), is_selected)
            .aria_description(description)
            .when(is_current, |this| this.aria_active_descendant())
            .group(ROW_GROUP)
            .w_full()
            .h(ROW_HEIGHT)
            .px_4()
            .py_0()
            .text_size(BODY)
            .child(
                h_flex()
                    .h(ROW_HEIGHT)
                    .w_full()
                    .py_2()
                    .items_start()
                    .gap_3()
                    .child(div().pt_1().child(icon))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(title)
                            .child(facts)
                            .child(commit),
                    )
                    .child(
                        v_flex()
                            .flex_none()
                            .h_full()
                            .max_w_1_2()
                            .items_end()
                            .justify_between()
                            .child(if is_removing {
                                h_flex()
                                    .gap_1p5()
                                    .child(Spinner::new().xsmall())
                                    .child(button_caption(REMOVING, cx))
                            } else {
                                self.render_commands(overview, is_open, is_selected, cx)
                            })
                            .child(button_line_caption("location", location, cx).max_w_full()),
                    ),
            )
            .on_click(cx.listener({
                let worktree = worktree.clone();
                move |this, event: &ClickEvent, window, cx| {
                    this.click(&worktree.path, window, cx);
                    if event.click_count() > 1 {
                        this.open(&worktree, cx);
                    }
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener({
                    let path = worktree.path.clone();
                    move |this, _, window, cx| this.click(&path, window, cx)
                }),
            );
        item_row(index, worktree.path.display(), row)
            .context_menu({
                let (model, worktree) = (self.model.clone(), worktree.clone());
                move |menu, _, _| commands::worktree_menu(menu, &model, &worktree)
            })
            .into_any_element()
    }

    /// Selects a worktree. It can be gone since the latest drawing.
    fn click(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        if self.find(path).is_some() {
            self.selection.select(path.to_owned());
        }
        cx.notify();
    }

    /// Shows the commands while the pointer is over the row, and always in the
    /// selected row.
    fn render_commands(
        &self,
        overview: &WorktreeOverview,
        is_open: bool,
        is_selected: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let worktree = &overview.worktree;
        let is_missing = worktree.is_missing;
        let root = self.model.read(cx).repository().root();
        let obstacle = commands::removal_obstacle(worktree, root);
        let path = || worktree.path.clone();
        let remove = {
            let path = path();
            cx.listener(move |this, _: &ClickEvent, window, cx| {
                if let Some(overview) = this.find(&path).cloned() {
                    this.remove(&overview, window, cx);
                }
            })
        };
        let open = {
            let worktree = worktree.clone();
            cx.listener(move |this, _: &ClickEvent, _, cx| this.open(&worktree, cx))
        };
        let buttons = h_flex()
            .id("commands")
            .gap_0p5()
            // A click on a button must not select or open the row.
            .on_click(|_, _, cx| cx.stop_propagation())
            .when(!is_missing, |this| {
                this.child(
                    icon_button("terminal", IconName::SquareTerminal, "Open in the terminal")
                        .tab_stop(false)
                        .on_click({
                            let path = path();
                            move |_, window, cx| commands::open_in_terminal(&path, window, cx)
                        }),
                )
                .child(
                    icon_button("editor", IconName::Code, "Open in the editor")
                        .tab_stop(false)
                        .on_click({
                            let path = path();
                            move |_, window, cx| commands::open_in_editor(&path, window, cx)
                        }),
                )
                .child(
                    icon_button("finder", IconName::FolderSearch, "Show in Finder")
                        .tab_stop(false)
                        .on_click({
                            let path = path();
                            move |_, _, _| nenrin_macos::reveal_in_finder(&path)
                        }),
                )
            })
            .map(|this| {
                if commands::can_prune(worktree) {
                    this.child(
                        Button::new("remove")
                            .outline()
                            .small()
                            .label("Prune all…")
                            .tab_stop(false)
                            .tooltip("Remove the information about all missing folders")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.prune_all(window, cx);
                            })),
                    )
                } else {
                    this.child(
                        icon_button("remove", IconName::Trash, obstacle.unwrap_or("Remove"))
                            .tab_stop(false)
                            .disabled(obstacle.is_some())
                            .on_click(remove),
                    )
                }
            })
            .when(!is_open && !is_missing, |this| {
                this.child(
                    Button::new("open")
                        .outline()
                        .small()
                        .label("Open")
                        .tab_stop(false)
                        .tooltip("Show this worktree in the window")
                        .on_click(open),
                )
            });
        div()
            .when(!is_selected && !is_missing, |this| {
                this.invisible()
                    .group_hover(ROW_GROUP, |style| style.visible())
            })
            .child(buttons)
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("worktrees")
            .relative()
            .flex_1()
            .min_h_0()
            .track_focus(&self.focus)
            .key_context(LIST_CONTEXT)
            .role(Role::List)
            .aria_label("Worktrees")
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &SelectFirst, _, cx| this.step(isize::MIN, cx)))
            .on_action(cx.listener(|this, _: &SelectLast, _, cx| this.step(isize::MAX, cx)))
            .on_action(cx.listener(|this, _: &Confirm, _, cx| {
                if let Some(overview) = this.selected() {
                    this.open(&overview.worktree.clone(), cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Remove, window, cx| {
                if let Some(overview) = this.selected().cloned() {
                    this.remove(&overview, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CopyRow, window, cx| {
                if let Some(overview) = this.selected() {
                    let path = overview.worktree.path.display().to_string();
                    copy(path, "the path", window, cx);
                }
            }))
            .child(
                uniform_list(
                    "rows",
                    self.worktrees().len(),
                    cx.processor(|this, range: Range<usize>, window, cx| {
                        range
                            .map(|index| this.render_row(index, window, cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .size_full()
                .track_scroll(&self.scroll),
            )
            .child(Scrollbar::vertical(&self.scroll))
            .into_any_element()
    }
}

impl Render for WorktreesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The window calls this function only while the page is visible.
        if self.is_outdated && !self.is_reading {
            self.read(window, cx);
        }
        let content = match &self.content {
            Content::Reading => reading("Reading the worktrees…", cx).into_any_element(),
            Content::Failed(error) => {
                let title = "Git cannot read the worktrees";
                explained(IconName::CircleAlert, title, error.clone()).into_any_element()
            }
            Content::Worktrees(worktrees) if worktrees.len() < 2 => {
                let add = Button::new("add-first")
                    .primary()
                    .label("New worktree…")
                    .on_click(dispatch(AddWorktree));
                explained(
                    IconName::FolderGit2,
                    "There is one worktree",
                    "A worktree is another folder with its own branch. You can work on several \
                     branches at the same time, and this page shows the state of all.",
                )
                .content(empty_actions([add]))
                .into_any_element()
            }
            Content::Worktrees(_) => self.render_list(cx),
        };
        v_flex()
            .size_full()
            // The list has the focus if the page shows one.
            .when(self.worktrees().len() < 2, |this| {
                this.track_focus(&self.focus)
            })
            // The window reads only its own worktree again.
            .on_action(cx.listener(|this, _: &Refresh, _, cx| {
                this.set_outdated(cx);
                cx.propagate();
            }))
            .child(self.render_header(cx))
            .child(content)
    }
}

#[cfg(test)]
mod tests;
