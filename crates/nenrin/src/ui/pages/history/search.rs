//! The bar that selects the commits of the list.

use std::{path::PathBuf, time::Duration};

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Rems, Render, SharedString,
    Styled as _, Subscription, Task, Window,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{self, Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    },
    div,
    prelude::FluentBuilder as _,
    rems, text,
};
use nenrin_git::{Filter, LogQuery, Scope, short_name};

use super::list::CommitList;
use crate::{
    assets::IconName,
    format,
    model::{RepositoryModel, Snapshot},
    theme::BODY,
    ui::{
        elements::{caption, one_line, quiet_icon},
        palette::{self, Entry},
    },
};

/// The time without a key press after which the search starts. A search reads
/// the complete history, so it does not start after every letter.
const SEARCH_DELAY: Duration = Duration::from_millis(250);
/// The number of commits from which the bar shows the progress. Git reads a
/// shorter history before the user can notice the number.
const COUNT_FOR_PROGRESS: usize = 2_000;

/// The part of a commit that a search compares.
/// The smallest width of the search.
const FIELD_WIDTH: Rems = rems(7.5);
/// The smallest width for the name of the file whose history the list shows.
const FOLLOWED_WIDTH: Rems = rems(11.);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Target {
    #[default]
    Message,
    Path,
    Content,
}

impl Target {
    const ALL: [Self; 3] = [Self::Message, Self::Path, Self::Content];

    const fn label(self) -> &'static str {
        match self {
            Self::Message => "Message and author",
            Self::Path => "File path",
            Self::Content => "Changed text",
        }
    }

    const fn placeholder(self) -> &'static str {
        match self {
            Self::Message => "Search messages and authors",
            Self::Path => "Path, such as src/main.rs",
            Self::Content => "Text that a commit adds or removes",
        }
    }
}

/// What the user did in the bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchEvent {
    /// The list must show the commits of another query.
    Changed,
    /// The user wants to work with the list.
    Left,
}

pub struct SearchBar {
    model: Entity<RepositoryModel>,
    list: Entity<CommitList>,
    scope: Scope,
    target: Target,
    input: Entity<InputState>,
    /// The file whose history the list shows, instead of a search.
    followed: Option<PathBuf>,
    /// The search that starts after the last key press.
    waiting: Task<()>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<SearchEvent> for SearchBar {}

impl SearchBar {
    pub fn new(
        model: Entity<RepositoryModel>,
        list: Entity<CommitList>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let target = Target::default();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(target.placeholder())
                .clean_on_escape()
        });
        let subscriptions = [
            cx.observe(&list, |_, _, cx| cx.notify()),
            cx.subscribe(&input, |this, _, event, cx| match event {
                InputEvent::Change => this.search_later(cx),
                InputEvent::PressEnter { .. } => {
                    this.waiting = Task::ready(());
                    this.change(cx);
                    cx.emit(SearchEvent::Left);
                }
                InputEvent::Focus | InputEvent::Blur => {}
            }),
        ];
        Self {
            model,
            list,
            scope: Scope::All,
            target,
            input,
            followed: None,
            waiting: Task::ready(()),
            _subscriptions: subscriptions,
        }
    }

    /// Returns the commits that the user selected.
    pub fn query(&self, cx: &App) -> LogQuery {
        let text = self.input.read(cx).value().trim().to_owned();
        let filter = match (&self.followed, self.target) {
            (Some(path), _) => Filter::Path(path.clone()),
            _ if text.is_empty() => Filter::None,
            (None, Target::Message) => Filter::Text(text),
            (None, Target::Path) => Filter::Path(text.into()),
            (None, Target::Content) => Filter::Content(text),
        };
        LogQuery {
            scope: self.scope.clone(),
            filter,
            limit: None,
        }
    }

    /// Shows the commits of a scope or of a file, and removes the search.
    pub fn reset(
        &mut self,
        scope: Scope,
        followed: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.scope = scope;
        self.followed = followed;
        self.waiting = Task::ready(());
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.change(cx);
    }

    /// Moves the focus to the field, and selects its text.
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.followed.is_some() {
            self.reset(Scope::All, None, window, cx);
        }
        self.input.focus_handle(cx).focus(window, cx);
        window.dispatch_action(Box::new(input::SelectAll), cx);
    }

    fn change(&mut self, cx: &mut Context<Self>) {
        cx.emit(SearchEvent::Changed);
        cx.notify();
    }

    fn search_later(&mut self, cx: &mut Context<Self>) {
        let delay = if self.input.read(cx).value().is_empty() {
            // The complete history needs no search.
            Duration::ZERO
        } else {
            SEARCH_DELAY
        };
        let timer = cx.background_executor().timer(delay);
        self.waiting = cx.spawn(async move |this, cx| {
            timer.await;
            // The window can be closed.
            let _ = this.update(cx, Self::change);
        });
    }

    fn set_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if self.scope != scope {
            self.scope = scope;
            self.change(cx);
        }
    }

    pub fn set_target(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        self.target = target;
        self.input.update(cx, |input, cx| {
            input.set_placeholder(target.placeholder(), window, cx);
        });
        self.input.focus_handle(cx).focus(window, cx);
        if !self.input.read(cx).value().trim().is_empty() {
            self.change(cx);
        }
        cx.notify();
    }

    /// Lets the user select a branch or a tag.
    fn select_name(this: &Entity<Self>, window: &mut Window, cx: &mut App) {
        let snapshot = this.read(cx).model.read(cx).snapshot().cloned();
        let entries = snapshot.map(|snapshot| names(&snapshot));
        let current = this.read(cx).scope.clone();
        let entries = entries
            .into_iter()
            .flatten()
            .map(|(group, icon, name)| {
                let is_checked = current == Scope::Name(name.clone());
                let this = this.clone();
                Entry::call(group, icon, short_name(&name).to_owned(), move |_, cx| {
                    let scope = Scope::Name(name.clone());
                    this.update(cx, |this, cx| this.set_scope(scope, cx));
                })
                .checked(is_checked)
            })
            .collect();
        palette::open("Show the history of a branch or a tag", entries, window, cx);
    }

    fn scope_menu(this: &Entity<Self>, menu: PopupMenu, cx: &App) -> PopupMenu {
        let bar = this.read(cx);
        let snapshot = bar.model.read(cx).snapshot();
        let head = snapshot.map(|snapshot| snapshot.status.head.label());
        let item = |label: String, scope: Scope| {
            let is_checked = bar.scope == scope;
            let this = this.clone();
            PopupMenuItem::new(label)
                .checked(is_checked)
                .on_click(move |_, _, cx| {
                    let scope = scope.clone();
                    this.update(cx, |this, cx| this.set_scope(scope, cx));
                })
        };
        let current = match head {
            Some(head) => format!("Current branch ({head})"),
            None => "Current branch".to_owned(),
        };
        let menu = menu
            .item(item("All branches".to_owned(), Scope::All))
            .item(item(current, Scope::Head));
        let menu = match &bar.scope {
            Scope::Name(name) => menu.item(item(short_name(name).to_owned(), bar.scope.clone())),
            _ => menu,
        };
        let this = this.clone();
        menu.separator()
            .item(
                PopupMenuItem::new("Select a branch or a tag…").on_click(move |_, window, cx| {
                    Self::select_name(&this, window, cx);
                }),
            )
    }

    fn target_menu(this: &Entity<Self>, menu: PopupMenu, cx: &App) -> PopupMenu {
        let current = this.read(cx).target;
        Target::ALL.into_iter().fold(menu, |menu, target| {
            let this = this.clone();
            menu.item(
                PopupMenuItem::new(target.label())
                    .checked(target == current)
                    .on_click(move |_, window, cx| {
                        this.update(cx, |this, cx| this.set_target(target, window, cx));
                    }),
            )
        })
    }

    /// Selects the commits of the list. A menu replaces the radio buttons of GPUI Kit
    /// because the number of branches has no limit.
    fn render_scope(&self, cx: &mut Context<Self>) -> AnyElement {
        let label: SharedString = match &self.scope {
            Scope::All => "All branches".into(),
            Scope::Head => "Current branch".into(),
            Scope::Name(name) => short_name(name).to_owned().into(),
        };
        let this = cx.entity();
        Button::new("scope")
            .ghost()
            .small()
            .flex_none()
            .icon(Icon::new(IconName::GitBranch))
            .child(div().max_w(rems(10.)).truncate().child(label.clone()))
            .tooltip(format!("Commits of: {label}"))
            .dropdown_caret(true)
            .accessibility_label(format!("Commits of: {label}"))
            .dropdown_menu(move |menu, _, cx| Self::scope_menu(&this, menu, cx))
            .into_any_element()
    }

    /// Shows the search. The field has no space for the radio buttons of GPUI Kit, so a menu
    /// selects what the search compares.
    fn render_field(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity();
        let target = Button::new("target")
            .ghost()
            .xsmall()
            .px_1()
            .child(
                h_flex()
                    .gap_0p5()
                    .child(quiet_icon(IconName::Search, cx))
                    .child(quiet_icon(IconName::ChevronDown, cx).xsmall()),
            )
            .accessibility_label(format!("Search in: {}", self.target.label()))
            .tooltip("Select what the search compares")
            .dropdown_menu(move |menu, _, cx| Self::target_menu(&this, menu, cx));
        div()
            .flex_1()
            .min_w(FIELD_WIDTH)
            .child(
                Input::new(&self.input)
                    .small()
                    .aria_label(self.target.placeholder())
                    .prefix(target)
                    .cleanable(true),
            )
            .into_any_element()
    }

    /// Names the file whose history the list shows.
    fn render_followed(&self, path: &str, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .flex_1()
            .flex_wrap()
            .min_w_0()
            .gap_x_2()
            .gap_y_1()
            .pl_2()
            .text_size(BODY)
            .child(
                h_flex()
                    .flex_1()
                    .min_w(FOLLOWED_WIDTH)
                    .gap_2()
                    .child(quiet_icon(IconName::RotateCcwClock, cx).flex_none())
                    .child(div().flex_none().child(text!("History of")))
                    .child(one_line("path", path.to_owned()).flex_1().font_medium()),
            )
            .children(self.render_progress(cx))
            .child(
                Button::new("show-all")
                    .outline()
                    .small()
                    .label("Show all commits")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.reset(Scope::All, None, window, cx);
                        cx.emit(SearchEvent::Left);
                    })),
            )
            .into_any_element()
    }

    /// Shows the number of commits, and a button that ends the reading.
    fn render_progress(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let list = self.list.read(cx);
        let progress = list.progress();
        let is_filtered = list.query().filter != Filter::None;
        let is_long = progress.is_reading && progress.count >= COUNT_FOR_PROGRESS;
        if !is_filtered && !is_long && !progress.is_stopped {
            return None;
        }
        let count = format::count(progress.count, "commit");
        let text = if progress.is_stopped {
            format!("First {count}")
        } else {
            count
        };
        let progress = h_flex().flex_none().gap_2().child(caption(text, cx)).when(
            progress.is_reading,
            |this| {
                this.child(
                    Button::new("stop")
                        .outline()
                        .small()
                        .label("Stop")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.list.update(cx, |list, _| list.stop());
                        })),
                )
            },
        );
        Some(progress.into_any_element())
    }
}

/// Returns the group, the icon, and the full name of each branch and each tag.
fn names(snapshot: &Snapshot) -> Vec<(&'static str, IconName, String)> {
    let refs = &snapshot.refs;
    let branches = refs
        .branches
        .iter()
        .map(|branch| ("Branches", IconName::GitBranch, branch.full_name()));
    let remote = refs
        .remote_branches
        .iter()
        .map(|branch| ("Remote branches", IconName::Cloud, branch.full_name()));
    let tags = refs
        .tags
        .iter()
        .map(|tag| ("Tags", IconName::Tag, tag.full_name()));
    branches.chain(remote).chain(tags).collect()
}

impl Render for SearchBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = h_flex()
            .flex_none()
            // A narrow page moves the search to another line.
            .flex_wrap()
            .min_h_10()
            .gap_x_2()
            .gap_y_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            // The first Escape removes the text, and the second one arrives here.
            .on_action(cx.listener(|_, _: &input::Escape, _, cx| cx.emit(SearchEvent::Left)));
        match &self.followed {
            Some(path) => bar.child(self.render_followed(&path.display().to_string(), cx)),
            None => bar
                .child(self.render_scope(cx))
                .child(self.render_field(cx))
                .children(self.render_progress(cx)),
        }
    }
}
