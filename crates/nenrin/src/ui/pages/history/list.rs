//! The list of the commits.

use std::{collections::HashMap, ops::Range};

use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, Modifiers, MouseButton, OngoingScroll,
    ParentElement as _, Pixels, Rems, Render, Role, ScrollEvent, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, UniformListScrollHandle, Window,
    bounds,
    component::{
        ActiveTheme as _, button::Button, h_flex, menu::ContextMenuExt as _, scroll::Scrollbar,
        tooltip::Tooltip,
    },
    div, point,
    prelude::FluentBuilder as _,
    px, rems, size, uniform_list,
};
use nenrin_git::{Commit, Error, Filter, GraphRow, Half, LogQuery, Oid, Scope};

use super::{
    details::Subject,
    graph::{self, GraphScroll, Node, graph},
    labels::{self, Label},
    rows::{Reading, Rows},
};
use crate::{
    actions::{
        Confirm, CopyRow, ExtendNext, ExtendPrevious, LIST_CONTEXT, SelectAllRows, SelectFirst,
        SelectLast, SelectNext, SelectPrevious,
    },
    assets::IconName,
    format,
    model::{Destination, Page, RepositoryEvent, RepositoryModel, Snapshot},
    theme::{BODY, CAPTION},
    ui::{
        dialogs::commits::commit_menu,
        elements::{
            button_caption, button_code, button_line, button_line_caption, copy, empty_actions,
            explained, item_row, list_item, reading,
        },
        selection::Selection,
    },
};

const ROW_HEIGHT: f32 = 30.;
const AUTHOR_WIDTH: Rems = rems(7.);
const AGE_WIDTH: Rems = rems(5.);
const ID_WIDTH: Rems = rems(4.25);
/// The widths of the list from which a row has space for more information.
const WIDTH_FOR_AGE: Rems = rems(22.);
const WIDTH_FOR_AUTHOR: Rems = rems(33.);
const WIDTH_FOR_ID: Rems = rems(46.);
/// The largest part of the list that the lines of the history can take.
const GRAPH_SHARE: f32 = 0.3;
/// The largest width of the lines until the width of the list is known.
const FIRST_GRAPH_WIDTH: Pixels = px(140.);
/// The space before the lines of the history.
const GRAPH_MARGIN: Pixels = px(8.);
/// The space before the text of a row without lines.
const TEXT_MARGIN: Pixels = px(16.);
/// The number of names beside a commit in a narrow and in a wide list.
const LABEL_LIMITS: (usize, usize) = (1, 2);

/// The columns that a row has space for, beside the subject.
#[derive(Clone, Copy, Debug)]
struct Columns {
    age: bool,
    author: bool,
    id: bool,
}

/// What the user did in the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListEvent {
    /// The selection contains other commits.
    Selected,
    /// The user wants to work with the details of the commit.
    Opened,
}

pub struct CommitList {
    model: Entity<RepositoryModel>,
    query: LogQuery,
    pub(super) rows: Rows,
    /// The newer version of the rows, until it reaches the visible part.
    next: Option<Rows>,
    /// The order of the rows before the running refresh.
    previous: Option<Vec<Oid>>,
    reading: Option<Reading>,
    end: End,
    /// The commits at which the history of `rows` starts. The value is `None`
    /// before the page appears for the first time.
    tips: Option<Vec<Oid>>,
    labels: HashMap<Oid, Vec<Label>>,
    /// The commit that is checked out.
    head: Option<Oid>,
    /// The number of files with changes that are not in a commit.
    changes: usize,
    selection: Selection<Oid>,
    /// The commit that the list shows as soon as it arrives.
    wanted: Option<Oid>,
    /// The rows that the last frame contained.
    visible: Range<usize>,
    scroll: UniformListScrollHandle,
    /// The visible lanes of a graph that needs more space than the list has.
    pub(super) graph_scroll: GraphScroll,
    /// The direction of the running gesture on the trackpad.
    gesture: OngoingScroll,
    focus: FocusHandle,
    _refresh: Subscription,
}

/// How the latest reading ended.
#[derive(Clone, Debug, PartialEq, Eq)]
enum End {
    Complete,
    Stopped,
    Failed(SharedString),
}

/// The number of commits, and whether more commits can follow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub count: usize,
    pub is_reading: bool,
    pub is_stopped: bool,
}

impl EventEmitter<ListEvent> for CommitList {}

impl Focusable for CommitList {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl CommitList {
    /// Creates a list without commits. [`Self::set_query`] fills it.
    pub fn new(model: Entity<RepositoryModel>, cx: &mut Context<Self>) -> Self {
        let refresh = cx.subscribe(&model, |this, _, event, cx| {
            if matches!(event, RepositoryEvent::Refreshed) {
                this.refresh(cx);
            }
        });
        Self {
            model,
            query: LogQuery::default(),
            rows: Rows::default(),
            next: None,
            previous: None,
            reading: None,
            end: End::Complete,
            tips: None,
            labels: HashMap::new(),
            head: None,
            changes: 0,
            selection: Selection::default(),
            wanted: None,
            visible: 0..0,
            scroll: UniformListScrollHandle::new(),
            graph_scroll: GraphScroll::default(),
            gesture: OngoingScroll::default(),
            focus: cx.focus_handle().tab_stop(true),
            _refresh: refresh,
        }
    }

    pub fn query(&self) -> &LogQuery {
        &self.query
    }

    /// Returns whether the list contains the commits of a query, or reads them.
    pub fn is_showing(&self, query: &LogQuery) -> bool {
        self.tips.is_some() && self.query == *query
    }

    pub fn progress(&self) -> Progress {
        Progress {
            count: self.rows.len(),
            is_reading: self.reading.is_some(),
            is_stopped: self.end == End::Stopped,
        }
    }

    /// Shows another history.
    pub fn set_query(&mut self, query: LogQuery, cx: &mut Context<Self>) {
        self.query = query;
        self.rows = Rows::default();
        self.selection.clear();
        self.wanted = None;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.graph_scroll.reset();
        self.read(false, cx);
        cx.emit(ListEvent::Selected);
    }

    /// Selects a commit. The list scrolls to it when the commit arrives.
    pub fn reveal(&mut self, id: Oid, cx: &mut Context<Self>) {
        self.selection.select(id);
        self.wanted = Some(id);
        self.show_wanted();
        if self.reading.is_none() {
            self.wanted = None;
        }
        cx.emit(ListEvent::Selected);
        cx.notify();
    }

    /// Returns whether the list contains a commit, or can still receive it.
    pub fn can_contain(&self, id: Oid) -> bool {
        let is_reading_all = self.reading.is_some()
            && self.query.scope == Scope::All
            && self.query.filter == Filter::None;
        is_reading_all || self.rows.position(id).is_some()
    }

    /// Ends the reading of a long history.
    pub fn stop(&mut self) {
        if let Some(reading) = &self.reading {
            reading.stop();
        }
    }

    /// Describes the selected commits.
    pub fn subject(&self) -> Subject {
        match &*self.selection.in_order(&self.rows.ids) {
            [] => match self.wanted {
                Some(id) => Subject::Commit(id),
                None => Subject::Nothing,
            },
            [id] => Subject::Commit(*id),
            // The newest commit is the first one in the list.
            [to, from] => Subject::Range {
                from: *from,
                to: *to,
            },
            ids => Subject::Many(ids.len()),
        }
    }

    /// Reads the history again if it starts at other commits.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.model.read(cx).snapshot().cloned() else {
            return;
        };
        self.install_snapshot(&snapshot);
        if self
            .tips
            .as_ref()
            .is_some_and(|current| *current != tips(&snapshot))
        {
            self.read(true, cx);
        }
        cx.notify();
    }

    fn install_snapshot(&mut self, snapshot: &Snapshot) {
        self.labels = labels::labels(snapshot);
        self.head = snapshot.status.head.commit();
        self.changes = snapshot.status.changes.len();
    }

    fn read(&mut self, keeps_rows: bool, cx: &mut Context<Self>) {
        self.tips = Some(Vec::new());
        if let Some(snapshot) = self.model.read(cx).snapshot().cloned() {
            self.tips = Some(tips(&snapshot));
            self.install_snapshot(&snapshot);
        }
        let repository = self.model.read(cx).repository().clone();
        self.next = keeps_rows.then(Rows::default);
        self.previous = keeps_rows.then(|| self.rows.ids.clone());
        self.end = End::Complete;
        self.reading = Some(Reading::start(
            repository,
            self.query.clone(),
            cx,
            Self::add,
            Self::finish,
        ));
        cx.notify();
    }

    fn add(&mut self, part: Rows, cx: &mut Context<Self>) {
        if let Some(next) = &mut self.next {
            next.append(part);
            if next.len() > self.visible.end {
                self.install_next();
            }
        } else {
            self.rows.append(part);
        }
        if self.next.is_none() {
            self.show_wanted();
            if self.selection.is_empty() && self.previous.is_none() {
                self.select_first(cx);
            }
        }
        cx.notify();
    }

    fn finish(&mut self, result: Result<(), Error>, cx: &mut Context<Self>) {
        self.install_next();
        self.reading = None;
        self.wanted = None;
        self.end = match result {
            Ok(()) => End::Complete,
            Err(Error::Canceled) => End::Stopped,
            Err(error) => {
                log::warn!("the history is not readable: {error}");
                End::Failed(error.to_string().into())
            }
        };
        if let Some(previous) = self.previous.take() {
            let before = self.selection.clone();
            self.selection.update(&previous, &self.rows.ids);
            // The user can select a commit before the list contains it.
            if previous.is_empty() && self.selection.is_empty() {
                self.select_first(cx);
            } else if self.selection != before {
                cx.emit(ListEvent::Selected);
            }
        }
        cx.notify();
    }

    fn install_next(&mut self) {
        if let Some(next) = self.next.take() {
            self.rows = next;
        }
    }

    fn select_first(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.rows.ids.first() {
            self.selection.select(*id);
            cx.emit(ListEvent::Selected);
        }
    }

    fn show_wanted(&mut self) {
        let Some(position) = self.wanted.and_then(|id| self.rows.position(id)) else {
            return;
        };
        self.wanted = None;
        let row = position + usize::from(self.has_changes_row());
        self.scroll.scroll_to_item(row, ScrollStrategy::Center);
        self.show_lane(position);
    }

    /// Moves the graph so that it shows the circle of a commit.
    fn show_lane(&self, position: usize) {
        if let Some(row) = self.rows.graph.get(position) {
            self.update_graph_scroll();
            self.graph_scroll.show(row.lane);
        }
    }

    /// Tells the graph the number of its lanes and its place in the window.
    fn update_graph_scroll(&self) {
        let Some(width) = self.graph_width() else {
            return;
        };
        let list = self.scroll.0.borrow().base_handle.bounds();
        let origin = point(list.left() + GRAPH_MARGIN, list.top());
        let column = bounds(origin, size(width, list.size.height));
        self.graph_scroll.set_size(self.rows.lanes, column);
    }

    /// Moves the graph during a horizontal gesture. The list handles the other gestures.
    fn scroll_graph(&mut self, event: &ScrollEvent, window: &Window, cx: &mut Context<Self>) {
        let mut delta = event.delta.pixel_delta(window.line_height());
        self.gesture.filter(&mut delta, event.touch_phase);
        if delta.x == px(0.) {
            return;
        }
        // The list would interpret the movement as a vertical one.
        cx.stop_propagation();
        if self.graph_scroll.move_by(delta.x) {
            cx.notify();
        }
    }

    /// Returns whether the first row stands for the changes without a commit.
    fn has_changes_row(&self) -> bool {
        self.changes > 0
            && self.query.filter == Filter::None
            && !matches!(self.query.scope, Scope::Name(_))
    }

    fn step(&mut self, distance: isize, extends: bool, cx: &mut Context<Self>) {
        self.selection.step(distance, extends, &self.rows.ids);
        self.follow_cursor(cx);
    }

    /// Moves to the first or the last commit.
    fn jump(&mut self, id: Option<Oid>, cx: &mut Context<Self>) {
        if let Some(id) = id {
            self.selection.select(id);
            self.follow_cursor(cx);
        }
    }

    fn follow_cursor(&mut self, cx: &mut Context<Self>) {
        let cursor = self.selection.cursor();
        if let Some(position) = cursor.and_then(|id| self.rows.position(*id)) {
            let row = position + usize::from(self.has_changes_row());
            self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        }
        self.change_selection(cx);
    }

    fn change_selection(&mut self, cx: &mut Context<Self>) {
        self.wanted = None;
        let cursor = self.selection.cursor();
        if let Some(position) = cursor.and_then(|id| self.rows.position(*id)) {
            self.show_lane(position);
        }
        cx.emit(ListEvent::Selected);
        cx.notify();
    }

    fn click(&mut self, id: Oid, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let modifiers = event.modifiers();
        self.selection.click(id, modifiers, &self.rows.ids);
        self.change_selection(cx);
        if event.click_count() > 1 && modifiers == Modifiers::none() {
            cx.emit(ListEvent::Opened);
        }
    }

    /// Returns the selected commits, or the commit of the row if the selection
    /// does not contain it.
    fn commits_for_menu(&self, id: Oid) -> Vec<Commit> {
        let is_included = |other: &Oid| {
            if self.selection.contains(&id) {
                self.selection.contains(other)
            } else {
                *other == id
            }
        };
        let commits = self.rows.commits.iter();
        commits
            .filter(|commit| is_included(&commit.id))
            .cloned()
            .collect()
    }

    fn copy_ids(&self, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.selection.in_order(&self.rows.ids);
        let name = if ids.len() == 1 { "the ID" } else { "the IDs" };
        if !ids.is_empty() {
            let ids: Vec<String> = ids.iter().map(Oid::to_string).collect();
            copy(ids.join("\n"), name, window, cx);
        }
    }

    /// Returns the width of the lines, or `None` for a search. Its commits are
    /// not connected.
    fn graph_width(&self) -> Option<Pixels> {
        (self.query.filter == Filter::None).then(|| {
            let width = self.width();
            let limit = if width > px(0.) {
                width * GRAPH_SHARE
            } else {
                FIRST_GRAPH_WIDTH
            };
            graph::width(self.rows.lanes, limit)
        })
    }

    fn width(&self) -> Pixels {
        self.scroll.0.borrow().base_handle.bounds().size.width
    }

    /// Returns the number of the first visible row.
    #[cfg(test)]
    pub fn first_row(&self) -> usize {
        self.visible.start
    }

    /// Returns whether a line connects the changes with the first commit.
    fn connects_changes(&self) -> bool {
        self.has_changes_row() && self.head.is_some() && self.head.as_ref() == self.rows.ids.first()
    }

    fn render_changes(&self, cx: &mut Context<Self>) -> AnyElement {
        let connection = self.connects_changes().then_some(Half::Lower);
        let files = format::count(self.changes, "file");
        list_item("changes", format!("Uncommitted changes in {files}"), false)
            .w_full()
            .h(px(ROW_HEIGHT))
            .py_0()
            .pl(if self.graph_width().is_some() {
                GRAPH_MARGIN
            } else {
                TEXT_MARGIN
            })
            // The scrollbar covers the end of the row.
            .pr_4()
            .text_size(BODY)
            .child(
                line()
                    .children(self.graph_width().map(|width| {
                        div()
                            .flex_none()
                            .h_full()
                            .w(width)
                            .overflow_hidden()
                            .child(graph(
                                &GraphRow::default(),
                                Node::Changes,
                                connection,
                                &self.graph_scroll,
                                cx,
                            ))
                    }))
                    .child(div().flex_none().child("Uncommitted changes"))
                    .child(button_line_caption("files", files, cx)),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let page = Destination::Page(Page::Changes);
                this.model.update(cx, |model, cx| model.show(page, cx));
            }))
            .into_any_element()
    }

    /// Shows a commit. No component of GPUI Kit draws a graph beside its rows, and a uniform list
    /// draws only the visible rows of a long history.
    fn render_commit(
        &self,
        index: usize,
        columns: Columns,
        now: i64,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let commit = &self.rows.commits[index];
        let id = commit.id;
        let author = SharedString::from(commit.author.name.clone());
        let age = format::age(commit.authored_at, now);
        let time = format::date_time(commit.authored_at);
        let node = if commit.parents.len() > 1 {
            Node::Merge
        } else {
            Node::Commit
        };
        let connection = (index == 0 && self.connects_changes()).then_some(Half::Upper);
        let labels = self.labels.get(&id).map(Vec::as_slice).unwrap_or_default();
        let limit = if columns.id {
            LABEL_LIMITS.1
        } else {
            LABEL_LIMITS.0
        };
        // VoiceOver reads the kind of the commit that the graph shows, and the visible columns
        // that are not in the name of the row.
        let is_merge = self.graph_width().is_some() && node == Node::Merge;
        let mut description: Vec<String> = Vec::new();
        description.extend(is_merge.then(|| "Merge commit".to_owned()));
        description.extend(labels::spoken(labels, limit));
        description.extend(columns.id.then(|| id.short()));
        let content = line()
            .children(
                self.graph_width()
                    .zip(self.rows.graph.get(index))
                    .map(|(width, row)| {
                        div()
                            .flex_none()
                            .h_full()
                            .w(width)
                            .overflow_hidden()
                            .child(graph(row, node, connection, &self.graph_scroll, cx))
                    }),
            )
            .when(!labels.is_empty(), |this| {
                this.child(labels::row(labels, limit))
            })
            .child(button_line("subject", SharedString::from(commit.subject.clone())).flex_1())
            .when(columns.author, |this| {
                this.child(
                    button_line_caption("author", author.clone(), cx)
                        .flex_none()
                        .w(AUTHOR_WIDTH),
                )
            })
            .when(columns.age, |this| {
                this.child(
                    button_caption(age.clone(), cx)
                        .id("age")
                        .flex_none()
                        .w(AGE_WIDTH)
                        .text_right()
                        .tooltip(move |window, cx| Tooltip::new(time.clone()).build(window, cx)),
                )
            })
            .when(columns.id, |this| {
                this.child(
                    button_code(id.short(), cx)
                        .flex_none()
                        .w(ID_WIDTH)
                        .text_right()
                        .text_size(CAPTION)
                        .text_color(cx.theme().muted_foreground),
                )
            });
        let this = cx.weak_entity();
        let label = format!("{}, {author}, {age}", commit.subject);
        // VoiceOver follows only one of the selected rows.
        let is_current = self.focus.is_focused(window) && self.selection.cursor() == Some(&id);
        let row = list_item(("commit", index), label, self.selection.contains(&id))
            .when(!description.is_empty(), |this| {
                this.aria_description(description.join(", "))
            })
            .when(is_current, |this| this.aria_active_descendant())
            .w_full()
            .h(px(ROW_HEIGHT))
            .py_0()
            .pl(if self.graph_width().is_some() {
                GRAPH_MARGIN
            } else {
                TEXT_MARGIN
            })
            // The scrollbar covers the end of the row.
            .pr_4()
            .text_size(BODY)
            .child(content)
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.click(id, event, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| {
                    this.selection.select_for_menu(id);
                    this.change_selection(cx);
                }),
            );
        item_row(index, id, row)
            .context_menu(move |menu, _, cx| {
                let Some(this) = this.upgrade() else {
                    return menu;
                };
                let this = this.read(cx);
                let commits = this.commits_for_menu(id);
                match this.model.read(cx).snapshot() {
                    Some(snapshot) => commit_menu(menu, &this.model, snapshot, &commits),
                    None => menu,
                }
            })
            .into_any_element()
    }

    fn columns(&self, window: &Window) -> Columns {
        let width = self.width();
        let has_space = |limit: Rems| width >= limit.to_pixels(window.rem_size());
        Columns {
            age: has_space(WIDTH_FOR_AGE),
            author: has_space(WIDTH_FOR_AUTHOR),
            id: has_space(WIDTH_FOR_ID),
        }
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        // The library also asks for the first row alone to measure it.
        if range.len() > 1 {
            self.visible = range.clone();
        }
        let offset = usize::from(self.has_changes_row());
        let columns = self.columns(window);
        let now = format::now();
        range
            .map(|row| match row.checked_sub(offset) {
                Some(index) => self.render_commit(index, columns, now, window, cx),
                None => self.render_changes(cx),
            })
            .collect()
    }

    /// Explains why the list has no commits.
    fn render_empty(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.reading.is_some() {
            let text = match self.query.filter {
                Filter::None => "Reading the commits…",
                _ => "Searching the commits…",
            };
            return reading(text, cx).into_any_element();
        }
        let content = match (&self.end, &self.query.filter) {
            (End::Failed(error), _) => {
                let title = "Git cannot show the commits";
                explained(IconName::CircleAlert, title, error.clone())
            }
            (End::Stopped, _) => explained(
                IconName::Search,
                "You stopped the search",
                "Nenrin found no commit until then.",
            ),
            (End::Complete, Filter::None) => {
                let show = Button::new("show-changes")
                    .outline()
                    .label("Show the changes")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let page = Destination::Page(Page::Changes);
                        this.model.update(cx, |model, cx| model.show(page, cx));
                    }));
                explained(
                    IconName::GitGraph,
                    "There are no commits",
                    "The first commit of your changes starts the history.",
                )
                .content(empty_actions([show]))
            }
            (End::Complete, Filter::Text(_)) => explained(
                IconName::Search,
                "No commit matches",
                "The search compares the message, the author, and the start of the ID.",
            ),
            (End::Complete, Filter::Path(_)) => explained(
                IconName::Search,
                "No commit changes this file",
                "Write the complete path from the folder of the repository.",
            ),
            (End::Complete, Filter::Content(_)) => explained(
                IconName::Search,
                "No commit adds or removes this text",
                "The search distinguishes upper case and lower case.",
            ),
        };
        content.into_any_element()
    }
}

/// Returns the container for the content of a row.
fn line() -> gpui_kit::Div {
    h_flex()
        .h(px(ROW_HEIGHT))
        .w_full()
        .min_w_0()
        .gap_2()
        .overflow_hidden()
}

/// Returns the commits at which the histories start.
fn tips(snapshot: &Snapshot) -> Vec<Oid> {
    let refs = &snapshot.refs;
    let branches = refs.branches.iter().map(|branch| branch.tip);
    let remote = refs.remote_branches.iter().map(|branch| branch.tip);
    let tags = refs.tags.iter().map(|tag| tag.target);
    let heads = snapshot
        .worktrees
        .iter()
        .filter_map(|worktree| worktree.head.commit());
    let head = snapshot.status.head.commit();
    branches
        .chain(remote)
        .chain(tags)
        .chain(heads)
        .chain(head)
        .collect()
}

impl Render for CommitList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.rows.len() + usize::from(self.has_changes_row());
        let list = div()
            .id("commits")
            .relative()
            .size_full()
            .min_h_0()
            .track_focus(&self.focus)
            .key_context(LIST_CONTEXT)
            .role(Role::List)
            .aria_label("Commits")
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, false, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(-1, false, cx)))
            .on_action(cx.listener(|this, _: &ExtendNext, _, cx| this.step(1, true, cx)))
            .on_action(cx.listener(|this, _: &ExtendPrevious, _, cx| this.step(-1, true, cx)))
            .on_action(cx.listener(|this, _: &SelectFirst, _, cx| {
                this.jump(this.rows.ids.first().copied(), cx);
            }))
            .on_action(cx.listener(|this, _: &SelectLast, _, cx| {
                this.jump(this.rows.ids.last().copied(), cx);
            }))
            .on_action(cx.listener(|this, _: &SelectAllRows, _, cx| {
                this.selection.select_all(&this.rows.ids);
                this.change_selection(cx);
            }))
            .on_action(cx.listener(|_, _: &Confirm, _, cx| cx.emit(ListEvent::Opened)))
            .on_action(cx.listener(|this, _: &CopyRow, window, cx| this.copy_ids(window, cx)));
        if count == 0 {
            return list.child(self.render_empty(cx)).into_any_element();
        }
        self.update_graph_scroll();
        let scrolls = self.graph_width().is_some() && self.graph_scroll.is_needed();
        list.child(
            uniform_list("rows", count, cx.processor(Self::render_rows))
                .size_full()
                .track_scroll(&self.scroll),
        )
        .when(scrolls, |this| {
            let events = div().absolute().inset_0();
            this.child(events.on_scroll(cx.listener(|this, event, window, cx| {
                this.scroll_graph(event, window, cx);
            })))
            .child(Scrollbar::horizontal(&self.graph_scroll))
        })
        .child(Scrollbar::vertical(&self.scroll))
        .into_any_element()
    }
}
