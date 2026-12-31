//! The pages of the window, and the worktrees, branches, and tags.

use std::{collections::HashSet, path::PathBuf};

use gpui_kit::{
    App, ClickEvent, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, ScrollStrategy, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _,
    UniformListScrollHandle, Window,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex,
        menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem},
        scroll::Scrollbar,
        sidebar::{SidebarItem as _, SidebarMenu, SidebarMenuItem},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, transparent_black, uniform_list,
};
use nenrin_git::{Operation, Upstream, Worktree};

use super::{
    dialogs,
    elements::{caption, copy, icon_button, item_row, quiet_icon},
    selection::Selection,
};
use crate::{
    actions::{self, CopyRow, LIST_CONTEXT, SelectNext, SelectPrevious},
    assets::IconName,
    format,
    model::{Destination, Page, RepositoryEvent, RepositoryModel, Snapshot, TreeRowKind, tree},
    theme::BODY,
};

const ROW_HEIGHT: f32 = 28.;
/// The distance between the levels of the tree.
const INDENT: f32 = 14.;

/// Adds the commands of a row to a menu.
type BuildMenu = Box<dyn FnOnce(PopupMenu, &mut Window) -> PopupMenu>;

/// A group of names in the sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Section {
    Worktrees,
    Branches,
    Remotes,
    Tags,
}

/// A row below the pages.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Row {
    Section {
        section: Section,
        count: usize,
        is_open: bool,
    },
    Worktree(usize),
    /// The beginning that several names share, or the name of a remote.
    Folder {
        key: String,
        label: SharedString,
        depth: usize,
        is_open: bool,
        count: usize,
    },
    /// A branch, a remote branch, or a tag. The number is its position in the
    /// list of the section.
    Name {
        section: Section,
        index: usize,
        label: SharedString,
        depth: usize,
    },
}

/// The identity of a row. The positions of the rows change with the repository.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
    Section(Section),
    /// The name in the set of closed folders.
    Folder(String),
    Worktree(PathBuf),
    /// The full name of a branch, a remote branch, or a tag.
    Name(String),
}

pub struct Sidebar {
    model: Entity<RepositoryModel>,
    page: Page,
    /// The page that the user selected in the sidebar, until the window shows it.
    selected: Option<Page>,
    /// Whether the user selected the page with a key, so the sidebar keeps the focus.
    keeps_focus: bool,
    /// The number of the pages that the window showed without the sidebar.
    visits: usize,
    /// The closed sections and folders.
    closed: HashSet<String>,
    rows: Vec<Row>,
    /// The identities of the rows, in the same order.
    keys: Vec<Key>,
    /// The row that the keyboard moves.
    selection: Selection<Key>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _refresh: Subscription,
}

impl Row {
    /// Returns the level of the row in the tree. The sections have the level 0.
    fn depth(&self) -> usize {
        match self {
            Self::Section { .. } => 0,
            Self::Worktree(_) => 1,
            Self::Folder { depth, .. } | Self::Name { depth, .. } => *depth,
        }
    }

    /// Returns the identity of the row. `snapshot` contains its worktree or its name.
    fn key(&self, snapshot: &Snapshot) -> Option<Key> {
        let refs = &snapshot.refs;
        Some(match self {
            Self::Section { section, .. } => Key::Section(*section),
            Self::Folder { key, .. } => Key::Folder(key.clone()),
            Self::Worktree(index) => Key::Worktree(snapshot.worktrees.get(*index)?.path.clone()),
            Self::Name { section, index, .. } => Key::Name(match section {
                Section::Branches => refs.branches.get(*index)?.full_name(),
                Section::Remotes => refs.remote_branches.get(*index)?.full_name(),
                Section::Tags => refs.tags.get(*index)?.full_name(),
                Section::Worktrees => return None,
            }),
        })
    }

    /// Returns whether the rows below a section or a folder are visible.
    fn is_open(&self) -> Option<bool> {
        match self {
            Self::Section { is_open, .. } | Self::Folder { is_open, .. } => Some(*is_open),
            Self::Worktree(_) | Self::Name { .. } => None,
        }
    }
}

impl Section {
    const fn label(self) -> &'static str {
        match self {
            Self::Worktrees => "Worktrees",
            Self::Branches => "Branches",
            Self::Remotes => "Remotes",
            Self::Tags => "Tags",
        }
    }

    /// Returns the name of a folder in the set of closed folders.
    fn key(self, prefix: &str) -> String {
        format!("{}:{prefix}", self.label())
    }
}

impl Page {
    /// The pages in the order of the sidebar.
    pub const ALL: [Self; 5] = [
        Self::Changes,
        Self::History,
        Self::Worktrees,
        Self::Stashes,
        Self::Undo,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Changes => "Changes",
            Self::History => "History",
            Self::Worktrees => "Worktrees",
            Self::Stashes => "Stashes",
            Self::Undo => "Undo history",
        }
    }

    pub const fn icon(self) -> IconName {
        match self {
            Self::Changes => IconName::FileDiff,
            Self::History => IconName::GitGraph,
            Self::Worktrees => IconName::FolderGit2,
            Self::Stashes => IconName::Archive,
            Self::Undo => IconName::RotateCcwClock,
        }
    }

    /// Returns the number beside the page. Zero hides the number.
    fn count(self, snapshot: &Snapshot) -> usize {
        match self {
            Self::Changes => snapshot.status.changes.len(),
            Self::Stashes => snapshot.stashes.len(),
            Self::Worktrees if snapshot.worktrees.len() > 1 => snapshot.worktrees.len(),
            Self::History | Self::Worktrees | Self::Undo => 0,
        }
    }
}

impl Focusable for Sidebar {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Sidebar {
    pub fn new(model: Entity<RepositoryModel>, cx: &mut Context<Self>) -> Self {
        let refresh = cx.subscribe(&model, |this, _, event, cx| {
            if matches!(event, RepositoryEvent::Refreshed) {
                this.update_rows(cx);
            }
        });
        let mut sidebar = Self {
            model,
            page: Page::default(),
            selected: None,
            keeps_focus: false,
            visits: 0,
            closed: HashSet::from([Section::Tags.key("")]),
            rows: Vec::new(),
            keys: Vec::new(),
            selection: Selection::default(),
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
            _refresh: refresh,
        };
        sidebar.update_rows(cx);
        sidebar
    }

    /// Marks the page that the window shows.
    pub fn set_page(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.selected.take() != Some(page) {
            self.visits += 1;
        }
        self.page = page;
        cx.notify();
    }

    /// Returns whether the sidebar keeps the focus after the present change of the page.
    pub fn take_keeps_focus(&mut self) -> bool {
        std::mem::take(&mut self.keeps_focus)
    }

    fn update_rows(&mut self, cx: &mut Context<Self>) {
        let (rows, keys) = match self.model.read(cx).snapshot() {
            Some(snapshot) => rows(snapshot, &self.closed)
                .into_iter()
                .filter_map(|row| Some((row.key(snapshot)?, row)))
                .map(|(key, row)| (row, key))
                .unzip(),
            None => (Vec::new(), Vec::new()),
        };
        self.rows = rows;
        let previous = std::mem::replace(&mut self.keys, keys);
        self.selection.update(&previous, &self.keys);
        cx.notify();
    }

    /// Returns the present position of a row.
    fn position(&self, key: &Key) -> Option<usize> {
        self.keys.iter().position(|other| other == key)
    }

    fn toggle(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.closed.remove(&key) {
            self.closed.insert(key);
        }
        self.update_rows(cx);
    }

    fn step(&mut self, distance: isize, cx: &mut Context<Self>) {
        self.selection.step(distance, false, &self.keys);
        let cursor = self.selection.cursor();
        if let Some(position) = cursor.and_then(|key| self.position(key)) {
            self.scroll
                .scroll_to_item(position, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    /// Opens or closes a folder, or shows a name. A row that disappeared before the click
    /// does nothing.
    fn activate(&mut self, key: &Key, cx: &mut Context<Self>) {
        let Some(row) = self.position(key).map(|index| self.rows[index].clone()) else {
            return;
        };
        self.selection.select(key.clone());
        match row {
            Row::Section { section, .. } => self.toggle(section.key(""), cx),
            Row::Folder { key, .. } => self.toggle(key, cx),
            Row::Worktree(_) | Row::Name { .. } => {
                if let Some(destination) = self.destination(&row, cx) {
                    self.model
                        .update(cx, |model, cx| model.show(destination, cx));
                }
            }
        }
        cx.notify();
    }

    /// Returns the place that a click on a row shows.
    fn destination(&self, row: &Row, cx: &App) -> Option<Destination> {
        let snapshot = self.model.read(cx).snapshot()?;
        let refs = &snapshot.refs;
        Some(match row {
            Row::Worktree(index) => {
                Destination::Repository(snapshot.worktrees.get(*index)?.path.clone())
            }
            Row::Name { section, index, .. } => Destination::Commit(match section {
                Section::Branches => refs.branches.get(*index)?.tip,
                Section::Remotes => refs.remote_branches.get(*index)?.tip,
                Section::Tags => refs.tags.get(*index)?.target,
                Section::Worktrees => return None,
            }),
            Row::Section { .. } | Row::Folder { .. } => return None,
        })
    }

    /// Checks out the branch of a row.
    fn switch(&mut self, key: &Key, cx: &mut Context<Self>) {
        let Key::Name(name) = key else {
            return;
        };
        let name = name.clone();
        let operation = match self.position(key).map(|index| &self.rows[index]) {
            None => return,
            Some(Row::Name {
                section: Section::Tags,
                ..
            }) => Operation::SwitchCommit { target: name },
            Some(_) => Operation::SwitchBranch { name },
        };
        self.model
            .update(cx, |model, cx| model.perform(operation, cx));
    }

    /// Shows the pages. The component `Sidebar` of GPUI Kit scrolls all its content together,
    /// so the menu of the component is here without the component.
    fn render_pages(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let snapshot = self.model.read(cx).snapshot().cloned();
        let items = Page::ALL.map(|page| self.page_item(page, snapshot.as_deref(), cx));
        // The menu returns the focus to the item that had the focus last. A new ID removes the
        // memory, so the Tab key leads to the open page.
        let menu = SidebarMenu::new().gap_px().children(items).render(
            ("page-list", self.visits),
            window,
            cx,
        );
        div()
            .id("pages")
            .flex_none()
            .role(Role::Navigation)
            .aria_label("Pages")
            .p_2()
            .child(menu)
    }

    fn page_item(
        &self,
        page: Page,
        snapshot: Option<&Snapshot>,
        cx: &Context<Self>,
    ) -> SidebarMenuItem {
        let is_selected = page == self.page;
        let count = snapshot.map_or(0, |snapshot| page.count(snapshot));
        let conflicts = snapshot
            .filter(|_| page == Page::Changes)
            .map_or(0, Snapshot::conflicts);
        let theme = cx.theme();
        let icon = Icon::new(page.icon()).small().text_color(if is_selected {
            theme.primary
        } else {
            theme.muted_foreground
        });
        let name = [
            Some(page.label().to_owned()),
            (count > 0).then(|| match page {
                Page::Changes => format::count(count, "file"),
                _ => format::digits(count),
            }),
            (conflicts > 0).then(|| format::count(conflicts, "conflict")),
        ];
        let name: Vec<String> = name.into_iter().flatten().collect();
        SidebarMenuItem::new(page.label())
            .id(page.label())
            .icon(icon)
            .active(is_selected)
            .accessibility_label(name.join(", "))
            .text_size(BODY)
            // The item clips the ring of the focus around its edge. The border shows the focus
            // inside the edge.
            .border_1()
            .border_color(transparent_black())
            .suffix(move |_, cx| {
                h_flex()
                    .gap_2()
                    .when(conflicts > 0, |this| {
                        let color = cx.theme().red;
                        this.child(
                            Icon::new(IconName::TriangleAlert)
                                .xsmall()
                                .text_color(color),
                        )
                    })
                    .when(count > 0, |this| {
                        this.child(caption(format::digits(count), cx))
                    })
            })
            .on_click(cx.listener(move |this, event, _, cx| {
                this.selected = Some(page);
                this.keeps_focus = matches!(event, ClickEvent::Keyboard(_));
                this.model
                    .update(cx, |model, cx| model.show(Destination::Page(page), cx));
            }))
    }

    /// Returns the text and the state of a row for VoiceOver.
    fn row_name(&self, row: &Row, cx: &App) -> Option<String> {
        let model = self.model.read(cx);
        let snapshot = model.snapshot()?;
        let current = |is_current: bool, text: &'static str| is_current.then(|| text.to_owned());
        let parts = match row {
            Row::Section { section, count, .. } => {
                vec![
                    Some(section.label().to_owned()),
                    Some(format::digits(*count)),
                ]
            }
            Row::Folder { label, count, .. } => {
                vec![Some(label.to_string()), Some(format::digits(*count))]
            }
            Row::Worktree(index) => {
                let worktree = snapshot.worktrees.get(*index)?;
                let is_open = worktree.path == model.repository().root();
                vec![
                    Some(worktree_name(worktree).to_string()),
                    Some(worktree.head.label()),
                    current(is_open, "in this window"),
                ]
            }
            Row::Name {
                section: Section::Branches,
                index,
                label,
                ..
            } => {
                let branch = snapshot.refs.branches.get(*index)?;
                let is_current = snapshot.status.head.branch() == Some(branch.name.as_str());
                vec![
                    Some(label.to_string()),
                    current(is_current, "current branch"),
                    branch.upstream.as_ref().and_then(distance),
                ]
            }
            Row::Name { label, .. } => vec![Some(label.to_string())],
        };
        let parts: Vec<String> = parts.into_iter().flatten().collect();
        Some(parts.join(", "))
    }

    /// Shows a row. The menu of GPUI Kit draws all its rows, and a repository can have
    /// thousands of branches and tags, so a uniform list draws only the visible rows.
    fn render_row(
        &self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (row, key) = (self.rows[index].clone(), self.keys[index].clone());
        let (item_key, menu_key) = (format!("{key:?}"), key.clone());
        let is_selected = self.selection.contains(&key);
        let is_focused = self.focus.is_focused(window) && is_selected;
        let theme = cx.theme().clone();
        let content = self.render_row_content(index, &row, cx);
        let row = h_flex()
            .id(("row", index))
            .test_support()
            .role(Role::TreeItem)
            .aria_label(self.row_name(&row, cx).unwrap_or_default())
            .aria_level(row.depth() + 1)
            .aria_selected(is_selected)
            .when_some(row.is_open(), |this, is_open| this.aria_expanded(is_open))
            .when(is_focused, |this| this.aria_active_descendant())
            .h(px(ROW_HEIGHT))
            .w_full()
            .px_2()
            .child(
                div()
                    .size_full()
                    .rounded(theme.radius)
                    .hover(|this| this.bg(theme.sidebar_accent.opacity(0.5)))
                    .when(is_focused, |this| this.bg(theme.sidebar_accent))
                    .child(content),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.focus.focus(window, cx);
                if event.click_count() > 1 {
                    this.switch(&key, cx);
                } else {
                    this.activate(&key, cx);
                }
            }));
        let this = cx.weak_entity();
        item_row(index, item_key, row).context_menu(move |menu, window, cx| {
            let this = this.upgrade();
            // The numbers in the row belong to the state of the repository that it shows.
            let build = this.and_then(|this| {
                let this = this.read(cx);
                Some(this.menu(&this.rows[this.position(&menu_key)?], cx))
            });
            match build {
                Some(build) => build(menu, window),
                None => menu,
            }
        })
    }

    fn render_row_content(&self, index: usize, row: &Row, cx: &mut Context<Self>) -> Div {
        let line = |depth: usize| {
            h_flex()
                .size_full()
                .min_w_0()
                .gap_1p5()
                .pr_2()
                .pl(px(6. + INDENT * depth as f32))
                .text_size(BODY)
        };
        let chevron = |is_open: bool, cx: &App| {
            quiet_icon(
                if is_open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                },
                cx,
            )
            .xsmall()
        };
        let snapshot = self.model.read(cx).snapshot().cloned();
        let Some(snapshot) = snapshot else {
            return div();
        };
        match row {
            Row::Section {
                section,
                count,
                is_open,
            } => line(0)
                .child(chevron(*is_open, cx))
                .child(caption(section.label(), cx).flex_1().font_semibold())
                .child(match section {
                    Section::Worktrees => {
                        section_button(index, IconName::Plus, "New worktree", actions::AddWorktree)
                    }
                    Section::Branches => {
                        section_button(index, IconName::Plus, "New branch", actions::CreateBranch)
                    }
                    Section::Tags => {
                        section_button(index, IconName::Plus, "New tag", actions::CreateTag)
                    }
                    Section::Remotes => section_button(
                        index,
                        IconName::Settings,
                        "Manage remotes",
                        actions::ManageRemotes,
                    ),
                })
                .child(caption(format::digits(*count), cx)),
            Row::Folder {
                label,
                depth,
                is_open,
                count,
                ..
            } => line(*depth)
                .child(chevron(*is_open, cx))
                .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                .when(!is_open, |this| {
                    this.child(caption(format::digits(*count), cx))
                }),
            Row::Worktree(index) => match snapshot.worktrees.get(*index) {
                Some(worktree) => {
                    let is_current = worktree.path == self.model.read(cx).repository().root();
                    line(1)
                        .child(state_icon(IconName::FolderGit2, is_current, cx))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .when(is_current, |this| this.font_semibold())
                                .child(worktree_name(worktree)),
                        )
                        .child(
                            caption(worktree.head.label(), cx)
                                .flex_1()
                                .min_w_0()
                                .truncate(),
                        )
                }
                None => div(),
            },
            Row::Name {
                section,
                index,
                label,
                depth,
            } => {
                let line = line(*depth);
                match section {
                    Section::Branches => match snapshot.refs.branches.get(*index) {
                        Some(branch) => {
                            let is_current =
                                snapshot.status.head.branch() == Some(branch.name.as_str());
                            line.child(state_icon(IconName::GitBranch, is_current, cx))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .when(is_current, |this| this.font_semibold())
                                        .child(label.clone()),
                                )
                                .children(branch.upstream.as_ref().and_then(|upstream| {
                                    distance(upstream).map(|text| caption(text, cx))
                                }))
                        }
                        None => line,
                    },
                    Section::Remotes => line
                        .child(quiet_icon(IconName::GitBranch, cx))
                        .child(div().flex_1().min_w_0().truncate().child(label.clone())),
                    Section::Tags | Section::Worktrees => line
                        .child(quiet_icon(IconName::Tag, cx))
                        .child(div().flex_1().min_w_0().truncate().child(label.clone())),
                }
            }
        }
    }

    /// Returns the commands for a row.
    fn menu(&self, row: &Row, cx: &App) -> BuildMenu {
        let model = self.model.clone();
        let Some(snapshot) = model.read(cx).snapshot().cloned() else {
            return Box::new(|menu, _| menu);
        };
        match row {
            Row::Name { section, index, .. } => {
                let index = *index;
                match section {
                    Section::Branches => Box::new(move |menu, _| {
                        dialogs::branches::branch_menu(menu, &model, &snapshot, index)
                    }),
                    Section::Remotes => Box::new(move |menu, _| {
                        dialogs::branches::remote_branch_menu(menu, &model, &snapshot, index)
                    }),
                    Section::Tags => Box::new(move |menu, _| {
                        dialogs::tags::tag_menu(menu, &model, &snapshot, index)
                    }),
                    Section::Worktrees => Box::new(|menu, _| menu),
                }
            }
            Row::Worktree(index) => {
                let Some(worktree) = snapshot.worktrees.get(*index).cloned() else {
                    return Box::new(|menu, _| menu);
                };
                Box::new(move |menu, _| dialogs::worktrees::worktree_menu(menu, &model, &worktree))
            }
            Row::Folder { key, label, .. } if *key == remote_key(label) => {
                let name = label.clone();
                Box::new(move |menu, _| dialogs::remotes::remote_menu(menu, &model, &name))
            }
            Row::Section { .. } | Row::Folder { .. } => {
                let key = match row {
                    Row::Section { section, .. } => section.label().to_owned(),
                    Row::Folder { label, .. } => label.to_string(),
                    Row::Worktree(_) | Row::Name { .. } => String::new(),
                };
                Box::new(move |menu, _| {
                    menu.item(
                        PopupMenuItem::new("Copy name").on_click(move |_, window, cx| {
                            copy(key.clone(), "the name", window, cx);
                        }),
                    )
                })
            }
        }
    }
}

/// Returns the button that changes the names of a section.
fn section_button(
    index: usize,
    icon: IconName,
    label: &'static str,
    action: impl gpui_kit::Action + Clone,
) -> Stateful<Div> {
    let run = actions::dispatch(action);
    // The click must not open or close the section.
    div().id(("add", index)).child(
        icon_button(("add-button", index), icon, label)
            .xsmall()
            .on_click(move |event, window, cx| {
                cx.stop_propagation();
                run(event, window, cx);
            }),
    )
}

/// Returns the name of the folder of a worktree.
pub fn worktree_name(worktree: &Worktree) -> SharedString {
    format::folder_and_name(&worktree.path).1.into()
}

/// Shows how many commits a branch is ahead of and behind its upstream.
pub fn distance(upstream: &Upstream) -> Option<String> {
    if upstream.is_gone {
        return Some("gone".to_owned());
    }
    let parts: Vec<String> = [('↑', upstream.ahead), ('↓', upstream.behind)]
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .map(|(arrow, count)| format!("{arrow}{}", format::digits(count)))
        .collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

fn state_icon(icon: IconName, is_current: bool, cx: &App) -> Icon {
    if is_current {
        Icon::new(IconName::Check)
            .small()
            .text_color(cx.theme().primary)
    } else {
        quiet_icon(icon, cx)
    }
}

/// Returns the name of the folder of a remote in the set of closed folders.
fn remote_key(name: &str) -> String {
    Section::Remotes.key(&format!("{name}/"))
}

/// Returns the visible rows below the pages.
fn rows(snapshot: &Snapshot, closed: &HashSet<String>) -> Vec<Row> {
    let refs = &snapshot.refs;
    let mut rows = Vec::new();
    let add_section = |rows: &mut Vec<Row>, section: Section, count: usize| {
        let is_open = !closed.contains(&section.key(""));
        rows.push(Row::Section {
            section,
            count,
            is_open,
        });
        is_open
    };

    if snapshot.worktrees.len() > 1
        && add_section(&mut rows, Section::Worktrees, snapshot.worktrees.len())
    {
        rows.extend((0..snapshot.worktrees.len()).map(Row::Worktree));
    }

    let branches: Vec<&str> = refs.branches.iter().map(|branch| &*branch.name).collect();
    if add_section(&mut rows, Section::Branches, branches.len()) {
        let positions: Vec<usize> = (0..branches.len()).collect();
        add_names(
            &mut rows,
            Section::Branches,
            "",
            &branches,
            &positions,
            1,
            closed,
        );
    }

    if !snapshot.remotes.is_empty()
        && add_section(&mut rows, Section::Remotes, refs.remote_branches.len())
    {
        for remote in &snapshot.remotes {
            let key = remote_key(&remote.name);
            let is_open = !closed.contains(&key);
            let positions: Vec<usize> = refs
                .remote_branches
                .iter()
                .enumerate()
                .filter(|(_, branch)| branch.remote == remote.name)
                .map(|(index, _)| index)
                .collect();
            rows.push(Row::Folder {
                key,
                label: remote.name.clone().into(),
                depth: 1,
                is_open,
                count: positions.len(),
            });
            if is_open {
                let names: Vec<&str> = positions
                    .iter()
                    .map(|&index| &*refs.remote_branches[index].name)
                    .collect();
                let prefix = format!("{}/", remote.name);
                add_names(
                    &mut rows,
                    Section::Remotes,
                    &prefix,
                    &names,
                    &positions,
                    2,
                    closed,
                );
            }
        }
    }

    if !refs.tags.is_empty() && add_section(&mut rows, Section::Tags, refs.tags.len()) {
        // The newest tags are the most useful ones.
        let mut positions: Vec<usize> = (0..refs.tags.len()).collect();
        positions.sort_by_key(|&index| std::cmp::Reverse(refs.tags[index].committed_at));
        rows.extend(positions.into_iter().map(|index| Row::Name {
            section: Section::Tags,
            index,
            label: refs.tags[index].name.clone().into(),
            depth: 1,
        }));
    }
    rows
}

/// Adds the tree of names. `positions` are the positions of the names in the
/// list of the section.
fn add_names(
    rows: &mut Vec<Row>,
    section: Section,
    prefix: &str,
    names: &[&str],
    positions: &[usize],
    depth: usize,
    closed: &HashSet<String>,
) {
    let start = section.key(prefix);
    let closed_folders = closed
        .iter()
        .filter_map(|key| key.strip_prefix(&start))
        .map(str::to_owned)
        .collect();
    rows.extend(
        tree(names, &closed_folders)
            .into_iter()
            .map(|row| match row.kind {
                TreeRowKind::Folder {
                    prefix: folder,
                    is_open,
                    count,
                } => Row::Folder {
                    key: format!("{start}{folder}"),
                    label: row.label.into(),
                    depth: depth + row.depth,
                    is_open,
                    count,
                },
                TreeRowKind::Name(index) => Row::Name {
                    section,
                    index: positions[index],
                    label: row.label.into(),
                    depth: depth + row.depth,
                },
            }),
    );
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pages = self.render_pages(window, cx);
        let theme = cx.theme();
        let count = self.rows.len();
        v_flex()
            .size_full()
            .min_h_0()
            .bg(theme.sidebar)
            .text_color(theme.sidebar_foreground)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .child(pages)
            .child(
                div()
                    .id("names")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .track_focus(&self.focus)
                    .key_context(LIST_CONTEXT)
                    .role(Role::Tree)
                    .aria_label("Branches and tags")
                    .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, cx)))
                    .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(-1, cx)))
                    .on_action(cx.listener(|this, _: &actions::Confirm, _, cx| {
                        if let Some(cursor) = this.selection.cursor().cloned() {
                            this.activate(&cursor, cx);
                        }
                    }))
                    .on_action(cx.listener(|this, _: &CopyRow, window, cx| {
                        if let Some(Key::Name(name)) = this.selection.cursor() {
                            copy(name.clone(), "the name", window, cx);
                        }
                    }))
                    .child(
                        uniform_list(
                            "rows",
                            count,
                            cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                                range
                                    .map(|index| this.render_row(index, window, cx))
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .size_full()
                        .track_scroll(&self.scroll),
                    )
                    .child(Scrollbar::vertical(&self.scroll)),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{MouseButton, TestAppContext, base::test_support::snapshots};
    use nenrin_git::testing::TestRepository;

    use super::*;
    use crate::ui::{dialogs::testing::TestWindow, pages::harness::click};

    fn texts(snapshot: &Snapshot, closed: &[String]) -> Vec<String> {
        let closed = closed.iter().cloned().collect();
        rows(snapshot, &closed)
            .into_iter()
            .map(|row| match row {
                Row::Section { section, count, .. } => format!("[{}] {count}", section.label()),
                Row::Worktree(index) => format!("worktree {index}"),
                Row::Folder { label, depth, .. } => format!("{}{label}/", "  ".repeat(depth)),
                Row::Name { label, depth, .. } => format!("{}{label}", "  ".repeat(depth)),
            })
            .collect()
    }

    #[test]
    fn the_rows_are_a_tree() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Add a file");
        for name in ["feat/a", "feat/b", "fix/c"] {
            test.git(&["branch", name]);
        }
        test.git(&["tag", "v1.0"]);
        test.add_origin();
        test.git(&["push", "--quiet", "origin", "main"]);
        let snapshot = Snapshot::read(test.repository()).unwrap();
        assert_eq!(
            texts(&snapshot, &[]),
            [
                "[Branches] 4",
                "  feat/",
                "    a",
                "    b",
                "  fix/c",
                "  main",
                "[Remotes] 1",
                "  origin/",
                "    main",
                "[Tags] 1",
                "  v1.0",
            ]
        );
        let closed = [
            Section::Branches.key("feat/"),
            Section::Remotes.key(""),
            Section::Tags.key(""),
        ];
        assert_eq!(
            texts(&snapshot, &closed),
            [
                "[Branches] 4",
                "  feat/",
                "  fix/c",
                "  main",
                "[Remotes] 1",
                "[Tags] 1",
            ]
        );
    }

    /// Returns whether the list with the pages has the focus.
    fn pages_have_focus(window: &mut TestWindow) -> bool {
        let controls = window.update(|window, _| snapshots(window));
        let mut lists = controls.iter().filter(|it| it.role() == Some(Role::Tree));
        lists.any(|list| list.label().is_none() && list.focused() == Some(true))
    }

    /// Moves the focus from a page to the list with the pages.
    fn focus_pages(window: &mut TestWindow) {
        for _ in 0..10 {
            window.press("shift-tab");
            if pages_have_focus(window) {
                return;
            }
        }
        panic!("The Tab key does not reach the pages");
    }

    fn is_open(window: &mut TestWindow, page: &str) -> bool {
        window.find(page).and_then(|item| item.selected()) == Some(true)
    }

    #[gpui_kit::test]
    fn the_keyboard_selects_a_page(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Add a file");
        test.write("a.txt", "two\n");
        let mut window = TestWindow::new(test.repository(), cx);
        assert!(is_open(&mut window, "Changes, 1 file"));

        focus_pages(&mut window);
        for (key, page) in [
            ("down", "History"),
            ("down", "Worktrees"),
            ("end", "Undo history"),
        ] {
            window.press(key);
            window.press("enter");
            assert!(is_open(&mut window, page), "{page}");
            assert!(pages_have_focus(&mut window), "the keys can continue");
        }

        // Another way to a page starts at the new page again.
        window.press("cmd-1");
        assert!(is_open(&mut window, "Changes, 1 file"));
        assert!(!pages_have_focus(&mut window));
        focus_pages(&mut window);
        window.press("down");
        window.press("space");
        assert!(is_open(&mut window, "History"));

        window.click("Stashes");
        assert!(is_open(&mut window, "Stashes"));
        assert!(!pages_have_focus(&mut window), "the page has the focus");
    }

    #[gpui_kit::test]
    fn the_rows_report_their_state(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        test.git(&["branch", "feat/a"]);
        test.git(&["branch", "feat/b"]);
        let mut window = TestWindow::new(test.repository(), cx);
        let state = |window: &mut TestWindow, label: &str| {
            let row = window.find(label).unwrap();
            assert_eq!(row.role(), Some(Role::TreeItem), "{label}");
            (row.expanded(), row.selected())
        };
        assert_eq!(state(&mut window, "Branches, 3"), (Some(true), Some(false)));
        assert_eq!(state(&mut window, "feat, 2"), (Some(true), Some(false)));
        assert_eq!(
            state(&mut window, "main, current branch"),
            (None, Some(false))
        );
        window.click("feat, 2");
        assert_eq!(state(&mut window, "feat, 2"), (Some(false), Some(true)));
        assert!(!window.has("a"));
    }

    #[gpui_kit::test]
    fn the_selection_stays_with_its_branch(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        for name in ["b", "d"] {
            test.git(&["branch", name]);
        }
        let mut window = TestWindow::new(test.repository(), cx);
        window.click("d");
        // The selected row shows its commit, so the focus is on another page.
        let sidebar = window
            .shell
            .read_with(&window.cx, |shell, _| shell.sidebar());
        let focus = |window: &mut TestWindow| {
            window.update(|window, cx| sidebar.focus_handle(cx).focus(window, cx));
        };
        let selected = |window: &mut TestWindow| {
            let controls = window.update(|window, _| snapshots(window));
            let mut rows = controls
                .iter()
                .filter(|it| it.role() == Some(Role::TreeItem) && it.selected() == Some(true));
            // The other list contains the pages.
            rows.find(|row| row.label() != Some("History"))
                .and_then(|row| row.label().map(str::to_owned))
        };
        focus(&mut window);
        assert_eq!(selected(&mut window).as_deref(), Some("d"));
        // Another app adds and deletes branches.
        test.git(&["branch", "a"]);
        test.git(&["branch", "c"]);
        window.press("cmd-r");
        assert_eq!(selected(&mut window).as_deref(), Some("d"));
        test.git(&["branch", "--delete", "a"]);
        test.git(&["branch", "--delete", "d"]);
        window.press("cmd-r");
        assert_eq!(selected(&mut window), None);
        window.press("cmd-c enter");
        assert_eq!(window.cx.read_from_clipboard(), None);
        // The arrow keys continue at the same place.
        window.press("up");
        assert_eq!(selected(&mut window).as_deref(), Some("c"));
    }

    #[gpui_kit::test]
    fn a_click_reaches_the_branch_that_the_user_sees(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        test.git(&["branch", "b"]);
        let mut window = TestWindow::new(test.repository(), cx);
        let sidebar = window
            .shell
            .read_with(&window.cx, |shell, _| shell.sidebar());
        let position = window.find("b").unwrap().bounds().center();
        test.git(&["branch", "a"]);
        let (model, snapshot) = (window.model(), window.snapshot());
        window.update(|window, cx| {
            // The new branch is above the other one, but the window does not show it yet.
            model.update(cx, |model, _| model.set_snapshot(snapshot));
            sidebar.update(cx, |sidebar, cx| sidebar.update_rows(cx));
            click(position, MouseButton::Left, window, cx);
        });
        assert_eq!(window.find("b").unwrap().selected(), Some(true));
        assert_eq!(window.find("a").unwrap().selected(), Some(false));
    }

    #[test]
    fn the_distance_has_arrows() {
        let distance = |ahead, behind, is_gone| {
            distance(&Upstream {
                name: "origin/main".to_owned(),
                ahead,
                behind,
                is_gone,
            })
        };
        assert_eq!(distance(0, 0, false), None);
        assert_eq!(distance(2, 0, false).as_deref(), Some("↑2"));
        assert_eq!(distance(1_200, 3, false).as_deref(), Some("↑1,200 ↓3"));
        assert_eq!(distance(0, 0, true).as_deref(), Some("gone"));
    }
}
