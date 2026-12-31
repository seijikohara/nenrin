//! The commands for branches.

use std::{path::Path, sync::Arc};

use gpui_kit::{
    App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Window,
    component::{
        checkbox::Checkbox,
        input::{Input, InputState},
        menu::{PopupMenu, PopupMenuItem},
    },
    div,
};
use nenrin_git::{Operation, RemoteBranchName, WebPages, short_name};

pub use super::merges::{merge, rebase};
use super::{
    Form, Style,
    branch_picker::{BranchPicker, remote_branches},
    check_name, confirm, field, fields, merges, open_form,
    remotes::{self, split_upstream},
    unlabeled,
};
use crate::{
    assets::IconName,
    model::{Destination, RepositoryModel, Snapshot},
    ui::elements::copy,
};

/// The remote branch that belongs to a menu, and its web pages.
struct OnServer<'a> {
    remote: &'a str,
    branch: &'a str,
}

/// Adds the commands for a local branch.
pub fn branch_menu(
    menu: PopupMenu,
    model: &Entity<RepositoryModel>,
    snapshot: &Arc<Snapshot>,
    index: usize,
) -> PopupMenu {
    let Some(branch) = snapshot.refs.branches.get(index) else {
        return menu;
    };
    let name = branch.name.as_str();
    // A tag can have the same name as the branch.
    let full_name = branch.full_name();
    let head = &snapshot.status.head;
    let is_current = head.branch() == Some(name);
    let upstream = branch.upstream.as_ref();
    let on_server = upstream
        .filter(|upstream| !upstream.is_gone)
        .and_then(|upstream| split_upstream(snapshot, &upstream.name))
        .map(|(remote, branch)| OnServer { remote, branch });

    // Git refuses to check out a branch in two worktrees.
    let other_worktree = branch.worktree.as_ref().filter(|_| !is_current);
    let menu = match other_worktree {
        Some(path) => menu.item(open_worktree_item(model, path)),
        None => menu
            .item(switch_item(model, &full_name).disabled(is_current))
            .item(worktree_item(model, &full_name).disabled(is_current)),
    };
    let menu = menu
        .item(show_item(model, &full_name))
        .item(create_item(model, &full_name))
        .separator();
    let menu = if is_current {
        menu
    } else {
        combine_items(menu, model, snapshot, &full_name)
    };
    let menu = menu
        .separator()
        .item(rename_item(model, name))
        .item(upstream_item(model, name).disabled(snapshot.refs.remote_branches.is_empty()))
        .item(push_item(model, name));
    web_items(menu, snapshot, on_server.as_ref())
        .separator()
        .item(copy_item(name))
        .item(
            PopupMenuItem::new("Delete")
                .icon(IconName::Trash)
                .danger()
                .disabled(branch.worktree.is_some() || is_current)
                .on_click(perform(
                    model,
                    Operation::DeleteBranches {
                        names: vec![name.to_owned()],
                    },
                )),
        )
}

/// Adds the commands for a branch of a remote.
pub fn remote_branch_menu(
    menu: PopupMenu,
    model: &Entity<RepositoryModel>,
    snapshot: &Arc<Snapshot>,
    index: usize,
) -> PopupMenu {
    let Some(branch) = snapshot.refs.remote_branches.get(index) else {
        return menu;
    };
    let full_name = branch.full_name();
    let on_server = OnServer {
        remote: &branch.remote,
        branch: &branch.name,
    };
    let destination = RemoteBranchName {
        remote: branch.remote.clone(),
        branch: branch.name.clone(),
    };
    let menu = menu
        .item(switch_item(model, &full_name))
        .item(show_item(model, &full_name))
        .item(create_item(model, &full_name))
        .separator();
    let menu = combine_items(menu, model, snapshot, &full_name);
    web_items(menu, snapshot, Some(&on_server))
        .separator()
        .item(copy_item(short_name(&full_name)))
        .item(
            PopupMenuItem::new("Delete…")
                .icon(IconName::Trash)
                .danger()
                .on_click({
                    let model = model.clone();
                    move |_, window, cx| delete_remote_branch(&model, &destination, window, cx)
                }),
        )
}

/// Returns a handler that performs an operation without a question.
pub(super) fn perform(
    model: &Entity<RepositoryModel>,
    operation: Operation,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let model = model.clone();
    move |_, _, cx| model.update(cx, |model, cx| model.perform(operation.clone(), cx))
}

fn switch_item(model: &Entity<RepositoryModel>, full_name: &str) -> PopupMenuItem {
    let name = full_name.to_owned();
    PopupMenuItem::new("Switch to this branch")
        .icon(IconName::Check)
        .on_click(perform(model, Operation::SwitchBranch { name }))
}

fn open_worktree_item(model: &Entity<RepositoryModel>, path: &Path) -> PopupMenuItem {
    let (model, path) = (model.clone(), path.to_owned());
    PopupMenuItem::new("Open its worktree")
        .icon(IconName::FolderGit2)
        .on_click(move |_, _, cx| {
            let destination = Destination::Repository(path.clone());
            model.update(cx, |model, cx| model.show(destination, cx));
        })
}

fn worktree_item(model: &Entity<RepositoryModel>, full_name: &str) -> PopupMenuItem {
    let (model, name) = (model.clone(), full_name.to_owned());
    PopupMenuItem::new("New worktree…")
        .icon(IconName::FolderPlus)
        .on_click(move |_, window, cx| super::worktrees::add(&model, Some(&name), window, cx))
}

fn show_item(model: &Entity<RepositoryModel>, full_name: &str) -> PopupMenuItem {
    let (model, name) = (model.clone(), full_name.to_owned());
    PopupMenuItem::new("Show only its commits")
        .icon(IconName::ListFilter)
        .on_click(move |_, _, cx| {
            let destination = Destination::Name(name.clone());
            model.update(cx, |model, cx| model.show(destination, cx));
        })
}

pub(super) fn create_item(model: &Entity<RepositoryModel>, start: &str) -> PopupMenuItem {
    let (model, start) = (model.clone(), start.to_owned());
    PopupMenuItem::new("New branch here…")
        .icon(IconName::GitBranchPlus)
        .on_click(move |_, window, cx| create(&model, &start, window, cx))
}

/// Adds the commands that combine another branch with the current branch.
fn combine_items(
    menu: PopupMenu,
    model: &Entity<RepositoryModel>,
    snapshot: &Snapshot,
    full_name: &str,
) -> PopupMenu {
    let Some(current) = snapshot.status.head.branch() else {
        return menu;
    };
    let item =
        |label: String, icon, open: fn(&Entity<RepositoryModel>, &str, &mut Window, &mut App)| {
            let (model, name) = (model.clone(), full_name.to_owned());
            PopupMenuItem::new(label)
                .icon(icon)
                .on_click(move |_, window, cx| open(&model, &name, window, cx))
        };
    menu.item(item(
        format!("Merge into {current}…"),
        IconName::GitMerge,
        merges::merge_from,
    ))
    .item(item(
        format!("Rebase {current} onto this…"),
        IconName::GitPullRequestArrow,
        merges::rebase_onto,
    ))
}

fn rename_item(model: &Entity<RepositoryModel>, name: &str) -> PopupMenuItem {
    let (model, name) = (model.clone(), name.to_owned());
    PopupMenuItem::new("Rename…")
        .icon(IconName::Pencil)
        .on_click(move |_, window, cx| rename(&model, &name, window, cx))
}

fn upstream_item(model: &Entity<RepositoryModel>, name: &str) -> PopupMenuItem {
    let (model, name) = (model.clone(), name.to_owned());
    PopupMenuItem::new("Set upstream…")
        .icon(IconName::Link)
        .on_click(move |_, window, cx| set_upstream(&model, &name, window, cx))
}

fn push_item(model: &Entity<RepositoryModel>, name: &str) -> PopupMenuItem {
    let (model, name) = (model.clone(), name.to_owned());
    PopupMenuItem::new("Push")
        .icon(IconName::ArrowUpFromLine)
        .on_click(move |_, window, cx| remotes::push_branch(&model, &name, window, cx))
}

/// Adds the commands that open web pages. A branch that is not on a known
/// server has no pages.
fn web_items(menu: PopupMenu, snapshot: &Snapshot, branch: Option<&OnServer<'_>>) -> PopupMenu {
    let Some((pages, branch)) = branch.and_then(|OnServer { remote, branch }| {
        let mut remotes = snapshot.remotes.iter();
        let remote = remotes.find(|other| other.name == *remote)?;
        Some((WebPages::from_remote(&remote.url)?, *branch))
    }) else {
        return menu;
    };
    let open = |label: String, icon, url: String| {
        PopupMenuItem::new(label)
            .icon(icon)
            .on_click(move |_, _, cx| cx.open_url(&url))
    };
    let menu = menu.separator();
    // The default branch can have the name of its remote, such as `origin/main`.
    let default = snapshot
        .default_branch
        .as_deref()
        .map(short_name)
        .map(|default| split_upstream(snapshot, default).map_or(default, |(_, branch)| branch));
    match default {
        // The page compares two different branches.
        Some(default) if default != branch => menu
            .item(open(
                format!("Compare on {}", pages.service()),
                IconName::GitCompareArrows,
                pages.compare(default, branch),
            ))
            .item(open(
                "Create a pull request".to_owned(),
                IconName::GitPullRequestArrow,
                pages.new_request(branch),
            )),
        _ => menu.item(open(
            format!("Open on {}", pages.service()),
            IconName::ExternalLink,
            pages.branch(branch),
        )),
    }
}

pub(super) fn copy_item(name: &str) -> PopupMenuItem {
    let name = name.to_owned();
    PopupMenuItem::new("Copy name")
        .icon(IconName::Copy)
        .on_click(move |_, window, cx| copy(name.clone(), "the name", window, cx))
}

fn delete_remote_branch(
    model: &Entity<RepositoryModel>,
    branch: &RemoteBranchName,
    window: &mut Window,
    cx: &mut App,
) {
    let RemoteBranchName {
        remote,
        branch: name,
    } = branch;
    confirm(
        Style::new(format!("Delete {name} on {remote}?"), "Delete branch").dangerous(),
        format!(
            "The branch {name} disappears from {remote} for everyone. Commits that no other \
             branch contains are lost. Nenrin cannot undo this."
        ),
        Operation::DeleteRemoteBranch(branch.clone()),
        model,
        window,
        cx,
    );
}

/// Asks for the name of a new branch that starts at `start`. This text is the full
/// name of a branch or a tag, or another name of a commit.
pub fn create(model: &Entity<RepositoryModel>, start: &str, window: &mut Window, cx: &mut App) {
    let snapshot = model.read(cx).snapshot().cloned();
    let start = snapshot.as_ref().map_or(start, |snapshot| {
        // The user reads the short name.
        snapshot.refs.unambiguous_name(start)
    });
    let form = cx.new(|cx| CreateBranch::new(start, snapshot.clone(), window, cx));
    let style = Style::new("New branch", "Create branch");
    open_form(style, form, model, window, cx);
}

/// Asks for another name of a branch.
fn rename(model: &Entity<RepositoryModel>, name: &str, window: &mut Window, cx: &mut App) {
    let snapshot = model.read(cx).snapshot().cloned();
    let form = cx.new(|cx| RenameBranch {
        snapshot,
        from: name.to_owned(),
        to: cx.new(|cx| InputState::new(window, cx).default_value(name.to_owned())),
    });
    let style = Style::new(format!("Rename {name}"), "Rename branch");
    open_form(style, form, model, window, cx);
}

/// Asks for the remote branch that belongs to a branch.
fn set_upstream(model: &Entity<RepositoryModel>, name: &str, window: &mut Window, cx: &mut App) {
    let state = model.read(cx);
    let Some(snapshot) = state.snapshot().cloned() else {
        return;
    };
    let repository = state.repository().clone();
    let branch = snapshot
        .refs
        .branches
        .iter()
        .find(|branch| branch.name == name);
    let upstream = branch.and_then(|branch| branch.upstream.as_ref());
    let upstream = upstream.map(|upstream| format!("refs/remotes/{}", upstream.name));
    // A remote branch with the same name is the most likely one.
    let proposed = upstream.clone().or_else(|| {
        let mut branches = snapshot.refs.remote_branches.iter();
        Some(branches.find(|branch| branch.name == name)?.full_name())
    });
    let form = cx.new(|cx| SetUpstream {
        branch: name.to_owned(),
        current: upstream,
        upstream: cx.new(|cx| {
            let groups = [("Remote branches", remote_branches(&snapshot))];
            BranchPicker::new(repository, groups, proposed.as_deref(), window, cx)
        }),
        removes: false,
        focus: cx.focus_handle(),
    });
    let style = Style::new(format!("Upstream of {name}"), "Set upstream");
    open_form(style, form, model, window, cx);
}

/// Returns whether a local branch has this name.
fn exists(snapshot: Option<&Arc<Snapshot>>, name: &str) -> bool {
    snapshot.is_some_and(|snapshot| {
        let mut branches = snapshot.refs.branches.iter();
        branches.any(|branch| branch.name == name)
    })
}

/// Reads a revision from a field. A branch wins against a tag with the same name.
/// Git would select the tag.
pub(super) fn read_revision(
    snapshot: Option<&Arc<Snapshot>>,
    text: &str,
) -> Result<String, SharedString> {
    let text = text.trim();
    if text.is_empty() {
        return Err(SharedString::default());
    }
    Ok(snapshot.map_or_else(|| text.to_owned(), |snapshot| snapshot.refs.full_name(text)))
}

struct RenameBranch {
    snapshot: Option<Arc<Snapshot>>,
    from: String,
    to: Entity<InputState>,
}

impl Focusable for RenameBranch {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.to.focus_handle(cx)
    }
}

impl Form for RenameBranch {
    fn operation(&self, cx: &App) -> Result<Operation, SharedString> {
        let to = self.to.read(cx).value().trim().to_owned();
        if to == self.from {
            return Err(SharedString::default());
        }
        check_name(&to)?;
        // The file system of most Macs ignores the case, and so does Git there.
        let changes_only_case = to.eq_ignore_ascii_case(&self.from);
        if !changes_only_case && exists(self.snapshot.as_ref(), &to) {
            return Err(format!("The branch {to} exists already").into());
        }
        Ok(Operation::RenameBranch {
            from: self.from.clone(),
            to,
        })
    }
}

impl Render for RenameBranch {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        fields().child(
            field("Name", Input::new(&self.to).aria_label("Name"))
                .description("The branch on the remote keeps its name."),
        )
    }
}

struct SetUpstream {
    branch: String,
    /// The full name of the current upstream.
    current: Option<String>,
    upstream: Entity<BranchPicker>,
    /// Whether the branch has no upstream afterwards.
    removes: bool,
    focus: FocusHandle,
}

impl Focusable for SetUpstream {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.upstream.read(cx).selected(cx).is_some() {
            self.focus.clone()
        } else {
            self.upstream.focus_handle(cx)
        }
    }
}

impl Form for SetUpstream {
    fn operation(&self, cx: &App) -> Result<Operation, SharedString> {
        let upstream = if self.removes {
            None
        } else {
            let selected = self.upstream.read(cx).selected(cx);
            Some(selected.ok_or_else(SharedString::default)?.to_string())
        };
        if upstream == self.current {
            return Err(SharedString::default());
        }
        Ok(Operation::SetUpstream {
            branch: self.branch.clone(),
            upstream,
        })
    }
}

impl Render for SetUpstream {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let removes = Checkbox::new("removes")
            .label("Remove the upstream")
            .checked(self.removes)
            .on_change(cx.listener(|this, is_checked, _, cx| {
                this.removes = *is_checked;
                cx.notify();
            }));
        div().id("upstream").track_focus(&self.focus).child(
            fields()
                .child(
                    field("Remote branch", self.upstream.clone())
                        .description("Pull and Push exchange commits with this branch."),
                )
                .child(unlabeled(removes).visible(self.current.is_some())),
        )
    }
}

struct CreateBranch {
    snapshot: Option<Arc<Snapshot>>,
    name: Entity<InputState>,
    start: Entity<InputState>,
    switches: bool,
}

impl CreateBranch {
    fn new(
        start: &str,
        snapshot: Option<Arc<Snapshot>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let start = start.to_owned();
        Self {
            snapshot,
            name: cx.new(|cx| InputState::new(window, cx).placeholder("feat/login")),
            start: cx.new(|cx| InputState::new(window, cx).default_value(start)),
            switches: true,
        }
    }
}

impl Focusable for CreateBranch {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl Form for CreateBranch {
    fn operation(&self, cx: &App) -> Result<Operation, SharedString> {
        let name = self.name.read(cx).value().trim().to_owned();
        check_name(&name)?;
        if exists(self.snapshot.as_ref(), &name) {
            return Err(format!("The branch {name} exists already").into());
        }
        Ok(Operation::CreateBranch {
            name,
            start: read_revision(self.snapshot.as_ref(), &self.start.read(cx).value())?,
            switches: self.switches,
        })
    }
}

impl Render for CreateBranch {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        fields()
            .child(field("Name", Input::new(&self.name).aria_label("Name")))
            .child(field(
                "Start at",
                Input::new(&self.start).aria_label("Start at"),
            ))
            .child(unlabeled(
                Checkbox::new("switches")
                    .label("Switch to the new branch")
                    .checked(self.switches)
                    .on_change(cx.listener(|this, is_checked, _, cx| {
                        this.switches = *is_checked;
                        cx.notify();
                    })),
            ))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use nenrin_git::testing::TestRepository;

    use crate::ui::dialogs::testing::TestWindow;

    /// Creates the branches `main` and `topic` with one commit of their own.
    fn two_branches() -> TestRepository {
        let test = TestRepository::new();
        test.commit("Start");
        test.git(&["checkout", "-b", "topic"]);
        test.commit_file("topic.txt", "topic\n", "Topic");
        test.git(&["checkout", "main"]);
        test.commit_file("main.txt", "main\n", "Main");
        test
    }

    /// The rows of the sidebar for [`two_branches`].
    const MAIN_ROW: usize = 1;
    const TOPIC_ROW: usize = 2;

    #[gpui_kit::test]
    fn a_new_branch_needs_a_free_name(cx: &mut TestAppContext) {
        let test = two_branches();
        let mut window = TestWindow::new(test.repository(), cx);
        window.press("shift-cmd-n");
        assert!(!window.is_enabled("Create branch"));
        window.write("topic");
        assert!(!window.is_enabled("Create branch"));
        window.write("feat/new");
        window.write_to("Start at", "topic");
        window.click("Switch to the new branch");
        window.click("Create branch");
        assert_eq!(test.tip("feat/new"), test.tip("topic"));
        assert_eq!(window.snapshot().status.head.branch(), Some("main"));
    }

    #[gpui_kit::test]
    fn the_menu_depends_on_the_branch(cx: &mut TestAppContext) {
        let test = two_branches();
        let mut window = TestWindow::new(test.repository(), cx);
        let commands = window.open_menu(TOPIC_ROW);
        assert_eq!(
            commands,
            [
                "Switch to this branch",
                "New worktree…",
                "Show only its commits",
                "New branch here…",
                "Merge into main…",
                "Rebase main onto this…",
                "Rename…",
                "Set upstream…",
                "Push",
                "Copy name",
                "Delete",
            ]
        );
        assert!(!window.is_enabled("Set upstream…"), "there is no remote");
        window.press("escape");
        let commands = window.open_menu(MAIN_ROW);
        assert!(!commands.contains(&"Merge into main…".to_owned()));
        for command in ["Switch to this branch", "New worktree…", "Delete"] {
            assert!(!window.is_enabled(command), "{command}");
        }
        window.press("escape");

        window.select(TOPIC_ROW, "Copy name");
        let copied = window.cx.read_from_clipboard();
        assert_eq!(copied.unwrap().text().unwrap(), "topic");
        window.select(TOPIC_ROW, "Switch to this branch");
        assert_eq!(window.snapshot().status.head.branch(), Some("topic"));
    }

    #[gpui_kit::test]
    fn a_branch_with_a_worktree_opens_it(cx: &mut TestAppContext) {
        let test = two_branches();
        let folder = test.beside("other");
        test.git(&["worktree", "add", &folder.to_string_lossy(), "topic"]);
        let mut window = TestWindow::new(test.repository(), cx);
        // The section of the worktrees has three rows.
        let row = 3 + TOPIC_ROW;
        window.open_menu(row);
        assert!(!window.has("Switch to this branch"));
        assert!(!window.is_enabled("Delete"));
        window.click("Open its worktree");
        let model = window.model();
        let root = model.read_with(&window.cx, |model, _| model.repository().root().to_owned());
        assert_eq!(root, folder);
    }

    #[gpui_kit::test]
    fn a_deleted_branch_can_return(cx: &mut TestAppContext) {
        let test = two_branches();
        let tip = test.tip("topic");
        let mut window = TestWindow::new(test.repository(), cx);
        window.select(TOPIC_ROW, "Delete");
        assert_eq!(window.snapshot().refs.branches.len(), 1);
        window.press("cmd-z");
        assert_eq!(test.tip("topic"), tip);
    }

    #[gpui_kit::test]
    fn renames_a_branch(cx: &mut TestAppContext) {
        let test = two_branches();
        let tip = test.tip("topic");
        let mut window = TestWindow::new(test.repository(), cx);
        window.select(TOPIC_ROW, "Rename…");
        assert!(!window.is_enabled("Rename branch"), "the name is the same");
        window.write("main");
        assert!(!window.is_enabled("Rename branch"));
        window.write("Topic");
        assert!(window.is_enabled("Rename branch"));
        window.write("subject");
        window.press("enter");
        assert_eq!(test.tip("subject"), tip);
        assert_eq!(window.snapshot().refs.branches.len(), 2);
    }

    #[gpui_kit::test]
    fn sets_and_removes_an_upstream(cx: &mut TestAppContext) {
        let test = two_branches();
        test.add_origin();
        test.git(&["push", "--quiet", "origin", "topic"]);
        let mut window = TestWindow::new(test.repository(), cx);
        let upstream = |window: &TestWindow| {
            let branches = window.snapshot().refs.branches;
            let topic = branches.into_iter().find(|branch| branch.name == "topic");
            topic.unwrap().upstream.map(|upstream| upstream.name)
        };
        // The dialog proposes the remote branch with the same name.
        window.select(TOPIC_ROW, "Set upstream…");
        window.press("enter");
        assert_eq!(upstream(&window).as_deref(), Some("origin/topic"));

        window.select(TOPIC_ROW, "Set upstream…");
        assert!(!window.is_enabled("Set upstream"), "nothing changes");
        window.click("Remove the upstream");
        window.click("Set upstream");
        assert_eq!(upstream(&window), None);
    }

    #[gpui_kit::test]
    fn merges_a_branch(cx: &mut TestAppContext) {
        let test = two_branches();
        let mut window = TestWindow::new(test.repository(), cx);
        window.select(TOPIC_ROW, "Merge into main…");
        window.click("Fast-forward only");
        assert!(!window.is_enabled("Merge"), "main has its own commit");
        window.click("Always create a merge commit");
        window.click("Merge");
        assert_eq!(test.git(&["rev-list", "--count", "HEAD"]).trim(), "4");
        assert!(test.read("topic.txt").is_some());

        // The branch has no new commits any more.
        window.select(TOPIC_ROW, "Merge into main…");
        assert!(!window.is_enabled("Merge"));
    }

    #[gpui_kit::test]
    fn a_tag_with_the_same_name_does_not_replace_a_branch(cx: &mut TestAppContext) {
        let test = two_branches();
        let [main, topic] = [test.tip("main"), test.tip("topic")];
        for name in ["main", "topic"] {
            test.git(&["tag", name, "refs/heads/main~1"]);
        }
        let mut window = TestWindow::new(test.repository(), cx);
        window.select(TOPIC_ROW, "Merge into main…");
        window.click("Merge");
        assert!(test.read("topic.txt").is_some());
        let subject = test.git(&["log", "-1", "--format=%s"]);
        assert_eq!(subject.trim(), "Merge branch 'topic'");
        window.press("cmd-z");
        window.select(TOPIC_ROW, "Rebase main onto this…");
        window.press("enter");
        assert_eq!(test.tip("refs/heads/main~1"), topic);
        window.press("cmd-z");
        assert_eq!(test.tip("refs/heads/main"), main);

        window.select(TOPIC_ROW, "New branch here…");
        window.write("topic-1");
        window.click("Create branch");
        assert_eq!(test.tip("refs/heads/topic-1"), topic);
        // The name in the field can come from the user.
        window.press("shift-cmd-n");
        window.write("topic-2");
        window.write_to("Start at", "main");
        window.click("Create branch");
        assert_eq!(test.tip("refs/heads/topic-2"), main);
        window.select(TOPIC_ROW, "Switch to this branch");
        assert_eq!(window.snapshot().status.head.branch(), Some("topic"));
    }

    #[gpui_kit::test]
    fn the_list_of_branches_has_a_search(cx: &mut TestAppContext) {
        let test = two_branches();
        test.git(&["branch", "other", "main~1"]);
        let mut window = TestWindow::new(test.repository(), cx);
        window.press("shift-cmd-m");
        assert!(!window.is_enabled("Merge"), "no branch is selected");
        // The Return key opens the list.
        window.press("enter");
        // The sidebar has a row with the same name.
        let is_in_list = |window: &mut TestWindow| {
            let branch = window.find("other").unwrap();
            branch.role() != Some(gpui_kit::Role::TreeItem)
        };
        assert!(is_in_list(&mut window));
        window.update(|window, cx| {
            gpui_kit::test::TestWindowExt::input(window, "top", cx);
        });
        assert!(!is_in_list(&mut window));
        window.press("enter");
        window.click("Squash");
        window.click("Merge");
        let staged = test.git(&["diff", "--cached", "--name-only"]);
        assert_eq!(staged.trim(), "topic.txt");
        assert_eq!(test.tip("HEAD"), test.tip("main"));
    }

    #[gpui_kit::test]
    fn rebases_the_current_branch(cx: &mut TestAppContext) {
        let test = two_branches();
        let mut window = TestWindow::new(test.repository(), cx);
        window.select(TOPIC_ROW, "Rebase main onto this…");
        // The Return key performs the operation.
        window.press("enter");
        assert_eq!(test.tip("main~1"), test.tip("topic"));
        // The keys have a target again after the dialog.
        window.press("cmd-z");
        assert_eq!(test.tip("main~1"), test.tip("topic~1"));
    }

    #[gpui_kit::test]
    fn a_remote_branch_disappears_only_after_a_question(cx: &mut TestAppContext) {
        let test = two_branches();
        let origin = test.add_origin();
        test.git(&["push", "--quiet", "origin", "topic"]);
        let mut window = TestWindow::new(test.repository(), cx);
        // The section and the folder of the remote are above its branch.
        let row = TOPIC_ROW + 3;
        let count = || test.git_in(&origin, &["branch"]).lines().count();
        window.select(row, "Delete…");
        assert_eq!(count(), 1);
        window.click("Cancel");
        assert_eq!(count(), 1);
        window.select(row, "Delete…");
        window.click("Delete branch");
        assert_eq!(count(), 0);
        assert!(window.snapshot().refs.remote_branches.is_empty());
    }

    #[gpui_kit::test]
    fn web_pages_belong_to_the_remote_branch(cx: &mut TestAppContext) {
        let test = two_branches();
        test.add_origin();
        test.git(&["push", "--quiet", "origin", "topic:subject", "main"]);
        test.git(&["branch", "--set-upstream-to", "origin/subject", "topic"]);
        test.git(&["branch", "--set-upstream-to", "origin/main", "main"]);
        let url = "https://github.com/harbor/tides.git";
        test.git(&["remote", "set-url", "origin", url]);
        test.git(&["remote", "set-head", "origin", "main"]);
        let mut window = TestWindow::new(test.repository(), cx);
        for (row, command, address) in [
            (TOPIC_ROW, "Compare on GitHub", "compare/main...subject"),
            (TOPIC_ROW, "Create a pull request", "pull/new/subject"),
            (MAIN_ROW, "Open on GitHub", "tree/main"),
        ] {
            window.select(row, command);
            let expected = format!("https://github.com/harbor/tides/{address}");
            assert_eq!(window.cx.opened_url(), Some(expected));
        }
    }
}
