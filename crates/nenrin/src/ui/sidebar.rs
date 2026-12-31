//! The pages of the window, and the worktrees, branches, and tags.

use std::collections::HashSet;

use gpui_kit::{
    App, ClickEvent, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, ScrollStrategy, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _,
    UniformListScrollHandle, Window,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex,
        menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem},
        scroll::Scrollbar,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, uniform_list,
};
use nenrin_git::{Operation, Upstream, Worktree};

use super::{
    dialogs,
    elements::{caption, copy, icon_button, quiet_icon},
};
use crate::{
    actions::{self, CopyRow, LIST_CONTEXT, SelectNext, SelectPrevious},
    assets::IconName,
    format,
    model::{Destination, Page, RepositoryEvent, RepositoryModel, Snapshot, TreeRowKind, tree},
    theme::{BODY, CAPTION},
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

pub struct Sidebar {
    model: Entity<RepositoryModel>,
    page: Page,
    /// The closed sections and folders.
    closed: HashSet<String>,
    rows: Vec<Row>,
    /// The row that the keyboard moves.
    cursor: Option<usize>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _refresh: Subscription,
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
            closed: HashSet::from([Section::Tags.key("")]),
            rows: Vec::new(),
            cursor: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
            _refresh: refresh,
        };
        sidebar.update_rows(cx);
        sidebar
    }

    /// Marks the page that the window shows.
    pub fn set_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        cx.notify();
    }

    fn update_rows(&mut self, cx: &mut Context<Self>) {
        self.rows = match self.model.read(cx).snapshot() {
            Some(snapshot) => rows(snapshot, &self.closed),
            None => Vec::new(),
        };
        self.cursor = self.cursor.filter(|&cursor| cursor < self.rows.len());
        cx.notify();
    }

    fn toggle(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.closed.remove(&key) {
            self.closed.insert(key);
        }
        self.update_rows(cx);
    }

    fn step(&mut self, distance: isize, cx: &mut Context<Self>) {
        let Some(last) = self.rows.len().checked_sub(1) else {
            return;
        };
        let target = self
            .cursor
            .map_or(0, |cursor| cursor.saturating_add_signed(distance).min(last));
        self.cursor = Some(target);
        self.scroll.scroll_to_item(target, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Opens or closes a folder, or shows a name.
    fn activate(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(index).cloned() else {
            return;
        };
        self.cursor = Some(index);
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

    /// Returns the full name of a branch or a tag.
    fn name(&self, row: &Row, cx: &App) -> Option<String> {
        let snapshot = self.model.read(cx).snapshot()?;
        let refs = &snapshot.refs;
        let Row::Name { section, index, .. } = row else {
            return None;
        };
        Some(match section {
            Section::Branches => refs.branches.get(*index)?.full_name(),
            Section::Remotes => refs.remote_branches.get(*index)?.full_name(),
            Section::Tags => refs.tags.get(*index)?.full_name(),
            Section::Worktrees => return None,
        })
    }

    /// Checks out the branch of a row.
    fn switch(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(index).cloned() else {
            return;
        };
        let Some(name) = self.name(&row, cx) else {
            return;
        };
        let operation = match row {
            Row::Name {
                section: Section::Tags,
                ..
            } => Operation::SwitchCommit { target: name },
            _ => Operation::SwitchBranch { name },
        };
        self.model
            .update(cx, |model, cx| model.perform(operation, cx));
    }

    fn render_pages(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let snapshot = self.model.read(cx).snapshot().cloned();
        let rows = Page::ALL.map(|page| {
            let is_selected = page == self.page;
            let count = snapshot.as_ref().map_or(0, |snapshot| page.count(snapshot));
            let has_conflict = page == Page::Changes
                && snapshot
                    .as_ref()
                    .is_some_and(|snapshot| snapshot.conflicts() > 0);
            let theme = cx.theme();
            h_flex()
                .id(page.label())
                .role(Role::Tab)
                .aria_label(page.label())
                .aria_selected(is_selected)
                .h(px(30.))
                .mx_2()
                .px_2()
                .gap_2()
                .rounded(theme.radius)
                .text_size(BODY)
                .cursor_default()
                .when(is_selected, |this| {
                    this.bg(theme.sidebar_accent).font_medium()
                })
                .when(!is_selected, |this| {
                    this.hover(|this| this.bg(theme.sidebar_accent.opacity(0.5)))
                })
                .child(Icon::new(page.icon()).small().text_color(if is_selected {
                    theme.primary
                } else {
                    theme.muted_foreground
                }))
                .child(div().flex_1().child(page.label()))
                .when(has_conflict, |this| {
                    this.child(
                        Icon::new(IconName::TriangleAlert)
                            .xsmall()
                            .text_color(theme.red),
                    )
                })
                .when(count > 0, |this| {
                    this.child(
                        div()
                            .text_size(CAPTION)
                            .text_color(theme.muted_foreground)
                            .child(format::digits(count)),
                    )
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.model
                        .update(cx, |model, cx| model.show(Destination::Page(page), cx));
                }))
        });
        v_flex()
            .id("pages")
            .flex_none()
            .role(Role::TabList)
            .aria_label("Pages")
            .py_2()
            .gap_px()
            .children(rows)
    }

    fn render_row(
        &self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let row = self.rows[index].clone();
        let is_focused = self.focus.is_focused(window) && self.cursor == Some(index);
        let theme = cx.theme().clone();
        let base = h_flex()
            .id(("row", index))
            .test_support()
            .role(Role::ListItem)
            .h(px(ROW_HEIGHT))
            .w_full()
            .px_2()
            .child(
                div()
                    .size_full()
                    .rounded(theme.radius)
                    .hover(|this| this.bg(theme.sidebar_accent.opacity(0.5)))
                    .when(is_focused, |this| this.bg(theme.sidebar_accent))
                    .child(self.render_row_content(index, &row, cx)),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.focus.focus(window, cx);
                if event.click_count() > 1 {
                    this.switch(index, cx);
                } else {
                    this.activate(index, cx);
                }
            }));
        let this = cx.weak_entity();
        base.context_menu(move |menu, window, cx| {
            this.upgrade()
                .map(|this| this.read(cx).menu(&row, cx))
                .into_iter()
                .fold(menu, |menu, build| build(menu, window))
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let count = self.rows.len();
        v_flex()
            .size_full()
            .min_h_0()
            .bg(theme.sidebar)
            .text_color(theme.sidebar_foreground)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .child(self.render_pages(cx))
            .child(
                div()
                    .id("names")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .track_focus(&self.focus)
                    .key_context(LIST_CONTEXT)
                    .role(Role::List)
                    .aria_label("Branches and tags")
                    .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, cx)))
                    .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(-1, cx)))
                    .on_action(cx.listener(|this, _: &actions::Confirm, _, cx| {
                        if let Some(cursor) = this.cursor {
                            this.activate(cursor, cx);
                        }
                    }))
                    .on_action(cx.listener(|this, _: &CopyRow, window, cx| {
                        let row = this.cursor.and_then(|cursor| this.rows.get(cursor));
                        if let Some(name) = row.and_then(|row| this.name(row, cx)) {
                            copy(name, "the name", window, cx);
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
    use nenrin_git::testing::TestRepository;

    use super::*;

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
