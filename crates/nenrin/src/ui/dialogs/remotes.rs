//! The commands for remotes.

use std::sync::Arc;

use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, TestSupportExt as _, Window,
    component::{
        ActiveTheme as _, IndexPath, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::DialogEntrance,
        h_flex,
        input::{Input, InputState},
        menu::{PopupMenu, PopupMenuItem},
        select::{Select, SelectState},
        v_flex,
    },
    div, px,
};
use nenrin_git::{Error, Operation, Remote, RemoteBranchName};

pub use super::divergence::{resolve_pull, resolve_push};
use super::{Form, Style, WIDTH, check_name, close_button, confirm, field, hint, open_form};
use crate::{
    assets::IconName,
    format,
    model::{RepositoryModel, Snapshot},
    theme::BODY,
    ui::{
        elements::{caption, icon_button},
        notices,
    },
};

/// The usual name of the first remote.
const FIRST_REMOTE: &str = "origin";

/// Splits the name of an upstream, such as `origin/main`, into the remote and
/// the branch. Returns `None` for a branch of this repository.
pub fn split_upstream<'a>(snapshot: &'a Snapshot, upstream: &'a str) -> Option<(&'a str, &'a str)> {
    // The name of a remote can contain a slash.
    snapshot.remotes.iter().find_map(|remote| {
        let branch = upstream.strip_prefix(&remote.name)?.strip_prefix('/')?;
        Some((remote.name.as_str(), branch))
    })
}

/// Returns the remote branch that receives the commits of a branch without a
/// question. `None` means that only the user knows the answer.
pub fn destination(snapshot: &Snapshot, branch: &str) -> Option<RemoteBranchName> {
    let mut branches = snapshot.refs.branches.iter();
    let branch = branches.find(|other| other.name == branch)?;
    let (remote, name) = match &branch.upstream {
        Some(upstream) => split_upstream(snapshot, &upstream.name)?,
        None => match &*snapshot.remotes {
            [remote] => (remote.name.as_str(), branch.name.as_str()),
            _ => return None,
        },
    };
    Some(RemoteBranchName {
        remote: remote.to_owned(),
        branch: name.to_owned(),
    })
}

/// Sends the commits of the current branch to its remote.
pub fn push(model: &Entity<RepositoryModel>, window: &mut Window, cx: &mut App) {
    let Some(snapshot) = model.read(cx).snapshot() else {
        return;
    };
    match snapshot.branch().map(|branch| branch.name.clone()) {
        Some(branch) => push_branch(model, &branch, window, cx),
        None => {
            let explanation = match snapshot.status.head.branch() {
                Some(_) => "The branch has no commits yet.",
                None => "Switch to a branch, or create one.",
            };
            notices::inform("There is no branch to push", explanation, window, cx);
        }
    }
}

/// Sends the commits of a branch to its remote. The function asks for the remote
/// branch if the answer is not obvious.
pub fn push_branch(
    model: &Entity<RepositoryModel>,
    branch: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(snapshot) = model.read(cx).snapshot().cloned() else {
        return;
    };
    if let Some(destination) = destination(&snapshot, branch) {
        let operation = Operation::Push {
            branch: branch.to_owned(),
            destination,
            replaces: None,
        };
        model.update(cx, |model, cx| model.perform(operation, cx));
    } else if snapshot.remotes.is_empty() {
        add(model, window, cx);
    } else {
        let form = cx.new(|cx| PushBranch::new(branch, &snapshot, window, cx));
        let style = Style::new(format!("Push {branch}"), "Push");
        open_form(style, form, model, window, cx);
    }
}

/// Returns whether a server refused a push because it has other commits.
pub fn is_rejected(error: &Error) -> bool {
    let Error::Command { message, .. } = error else {
        return false;
    };
    ["non-fast-forward", "fetch first", "stale info"]
        .iter()
        .any(|reason| message.contains(reason))
}

/// Returns whether a pull stopped because both branches have new commits.
pub fn is_diverged(error: &Error) -> bool {
    matches!(error, Error::Command { message, .. } if message.contains("Not possible to fast-forward"))
}

/// Asks for the remote branch of a branch without an upstream.
struct PushBranch {
    branch: String,
    remote: Entity<SelectState<Vec<SharedString>>>,
    name: Entity<InputState>,
}

impl PushBranch {
    fn new(branch: &str, snapshot: &Snapshot, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let remotes: Vec<SharedString> = snapshot
            .remotes
            .iter()
            .map(|remote| remote.name.clone().into())
            .collect();
        let origin = remotes.iter().position(|name| *name == FIRST_REMOTE);
        let selected = Some(IndexPath::new(origin.unwrap_or_default()));
        Self {
            branch: branch.to_owned(),
            remote: cx.new(|cx| SelectState::new(remotes, selected, window, cx)),
            name: cx.new(|cx| InputState::new(window, cx).default_value(branch.to_owned())),
        }
    }
}

impl Focusable for PushBranch {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl Form for PushBranch {
    fn operation(&self, cx: &App) -> Result<Operation, SharedString> {
        let remote = self.remote.read(cx).selected_value();
        let remote = remote.ok_or_else(SharedString::default)?.to_string();
        let name = self.name.read(cx).value().trim().to_owned();
        check_name(&name)?;
        Ok(Operation::Push {
            branch: self.branch.clone(),
            destination: RemoteBranchName {
                remote,
                branch: name,
            },
            replaces: None,
        })
    }
}

impl Render for PushBranch {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_4()
            .child(field(
                "Remote",
                Select::new(&self.remote)
                    .id("remote")
                    .accessibility_label("Remote"),
            ))
            .child(
                v_flex()
                    .gap_1p5()
                    .child(field(
                        "Branch on the remote",
                        Input::new(&self.name).aria_label("Branch on the remote"),
                    ))
                    .child(hint("The next push uses the same branch.", cx)),
            )
    }
}

/// Shows the remotes, and the commands to change them.
pub fn manage(model: &Entity<RepositoryModel>, window: &mut Window, cx: &mut App) {
    let list = cx.new(|cx| RemoteList {
        model: model.clone(),
        _changes: cx.observe(model, |_, _, cx| cx.notify()),
    });
    let model = model.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let model = model.clone();
        dialog
            .title("Remotes")
            .w(px(WIDTH))
            .entrance(DialogEntrance::FadeSlide)
            .child(list.clone())
            .footer(
                h_flex()
                    .justify_between()
                    .child(
                        Button::new("add-remote")
                            .outline()
                            .icon(IconName::Plus)
                            .label("Add remote…")
                            .on_click(move |_, window, cx| add(&model, window, cx)),
                    )
                    .child(close_button("done", "Done").primary()),
            )
    });
}

struct RemoteList {
    model: Entity<RepositoryModel>,
    _changes: Subscription,
}

impl Render for RemoteList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.model.read(cx).snapshot().cloned();
        let remotes = snapshot.map(|snapshot| snapshot.remotes.clone());
        let remotes = remotes.unwrap_or_default();
        if remotes.is_empty() {
            return div()
                .text_size(BODY)
                .text_color(cx.theme().muted_foreground)
                .child("This repository has no remotes. Add one to exchange commits with a server.")
                .into_any_element();
        }
        let border = cx.theme().border;
        let mono = cx.theme().mono_font_family.clone();
        let rows = remotes.iter().enumerate().map(|(index, remote)| {
            let edit = {
                let (model, remote) = (self.model.clone(), remote.clone());
                move |_: &_, window: &mut Window, cx: &mut App| {
                    set_url(&model, &remote, window, cx);
                }
            };
            let remove = {
                let (model, name) = (self.model.clone(), remote.name.clone());
                move |_: &_, window: &mut Window, cx: &mut App| {
                    remove(&model, &name, window, cx);
                }
            };
            let address = format::address(&remote.url);
            let row = h_flex()
                .id(SharedString::from(remote.name.clone()))
                .test_support()
                .role(Role::ListItem)
                .aria_label(format!("{}, {address}", remote.name))
                .py_2()
                .gap_1()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            div()
                                .text_size(BODY)
                                .font_medium()
                                .truncate()
                                .child(remote.name.clone()),
                        )
                        .child(caption(address, cx).font_family(mono.clone()).truncate()),
                )
                .child(icon_button("edit", IconName::Pencil, "Change the address").on_click(edit))
                .child(icon_button("remove", IconName::Trash, "Remove").on_click(remove));
            if index == 0 {
                row
            } else {
                row.border_t_1().border_color(border)
            }
        });
        v_flex()
            .id("remotes")
            .role(Role::List)
            .aria_label("Remotes")
            .children(rows)
            .into_any_element()
    }
}

/// Adds the commands for a remote.
pub fn remote_menu(menu: PopupMenu, model: &Entity<RepositoryModel>, name: &str) -> PopupMenu {
    let item = |label, icon, run: fn(&Entity<RepositoryModel>, &Remote, &mut Window, &mut App)| {
        let (model, name) = (model.clone(), name.to_owned());
        PopupMenuItem::new(label)
            .icon(icon)
            .on_click(move |_, window, cx| {
                let snapshot = model.read(cx).snapshot().cloned();
                let remote = snapshot.as_deref().and_then(|snapshot| {
                    let mut remotes = snapshot.remotes.iter();
                    remotes.find(|remote| remote.name == name)
                });
                if let Some(remote) = remote {
                    run(&model, remote, window, cx);
                }
            })
    };
    menu.item(item("Change the address…", IconName::Pencil, set_url))
        .item(super::branches::copy_item(name))
        .separator()
        .item(
            item("Remove…", IconName::Trash, |model, remote, window, cx| {
                remove(model, &remote.name, window, cx);
            })
            .danger(),
        )
}

/// Asks for the name and the address of a new remote.
pub fn add(model: &Entity<RepositoryModel>, window: &mut Window, cx: &mut App) {
    let snapshot = model.read(cx).snapshot().cloned();
    let is_first = snapshot
        .as_ref()
        .is_some_and(|snapshot| snapshot.remotes.is_empty());
    let name = if is_first { FIRST_REMOTE } else { "" };
    let form = cx.new(|cx| EditRemote::new(None, name, "", snapshot, window, cx));
    let style = Style::new("Add a remote", "Add remote");
    open_form(style, form, model, window, cx);
}

/// Asks for another address of a remote.
fn set_url(model: &Entity<RepositoryModel>, remote: &Remote, window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| {
        EditRemote::new(
            Some(remote.clone()),
            &remote.name,
            &remote.url,
            None,
            window,
            cx,
        )
    });
    let style = Style::new(format!("Address of {}", remote.name), "Change address");
    open_form(style, form, model, window, cx);
}

/// Asks whether the repository forgets a remote. No undo restores the settings
/// of the remote.
fn remove(model: &Entity<RepositoryModel>, name: &str, window: &mut Window, cx: &mut App) {
    let Some(snapshot) = model.read(cx).snapshot().cloned() else {
        return;
    };
    confirm(
        Style::new(format!("Remove {name}?"), "Remove remote").dangerous(),
        loss(&snapshot, name),
        Operation::RemoveRemote {
            name: name.to_owned(),
        },
        model,
        window,
        cx,
    );
}

/// Describes what disappears together with a remote.
fn loss(snapshot: &Snapshot, name: &str) -> String {
    let of_remote = |upstream: &str| {
        split_upstream(snapshot, upstream).is_some_and(|(remote, _)| remote == name)
    };
    let refs = &snapshot.refs;
    let known = refs.remote_branches.iter();
    let known = known.filter(|branch| branch.remote == name).count();
    let followers = refs.branches.iter().filter(|branch| {
        let upstream = branch.upstream.as_ref();
        upstream.is_some_and(|upstream| of_remote(&upstream.name))
    });
    let followers = followers.count();
    let mut sentences = vec![format!(
        "Nenrin forgets the address of {name} and its {}.",
        format::count(known, "branch")
    )];
    if followers > 0 {
        let verb = if followers == 1 { "loses" } else { "lose" };
        let followers = format::count(followers, "local branch");
        sentences.push(format!("{followers} {verb} the upstream."));
    }
    sentences.push("The server keeps its commits. Nenrin cannot undo this.".to_owned());
    sentences.join(" ")
}

/// The fields of a new remote, or the address of an existing one.
struct EditRemote {
    /// The remote before the change. `None` adds a remote.
    previous: Option<Remote>,
    name: Entity<InputState>,
    url: Entity<InputState>,
    snapshot: Option<Arc<Snapshot>>,
}

impl EditRemote {
    fn new(
        previous: Option<Remote>,
        name: &str,
        url: &str,
        snapshot: Option<Arc<Snapshot>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = |placeholder: &'static str,
                     value: &str,
                     window: &mut Window,
                     cx: &mut Context<Self>| {
            let value = value.to_owned();
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value)
            })
        };
        Self {
            previous,
            name: input("upstream", name, window, cx),
            url: input("git@github.com:owner/name.git", url, window, cx),
            snapshot,
        }
    }
}

impl Focusable for EditRemote {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.name.read(cx).value().is_empty() {
            self.name.focus_handle(cx)
        } else {
            self.url.focus_handle(cx)
        }
    }
}

impl Form for EditRemote {
    fn operation(&self, cx: &App) -> Result<Operation, SharedString> {
        let name = self.name.read(cx).value().trim().to_owned();
        let url = self.url.read(cx).value().trim().to_owned();
        check_name(&name)?;
        let exists = self.snapshot.as_ref().is_some_and(|snapshot| {
            let mut remotes = snapshot.remotes.iter();
            remotes.any(|remote| remote.name == name)
        });
        if exists {
            return Err(format!("The remote {name} exists already").into());
        }
        if url.starts_with('-') {
            return Err("The address must not start with a hyphen".into());
        }
        let previous = self.previous.as_ref();
        if url.is_empty() || previous.is_some_and(|remote| remote.url == url) {
            return Err(SharedString::default());
        }
        Ok(if previous.is_some() {
            Operation::SetRemoteUrl { name, url }
        } else {
            Operation::AddRemote { name, url }
        })
    }
}

impl Render for EditRemote {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_new = self.previous.is_none();
        v_flex()
            .gap_4()
            .children(is_new.then(|| field("Name", Input::new(&self.name).aria_label("Name"))))
            .child(
                v_flex()
                    .gap_1p5()
                    .child(field(
                        "Address",
                        Input::new(&self.url).aria_label("Address"),
                    ))
                    .children(
                        is_new.then(|| {
                            hint("Fetch afterwards to see the branches of the remote.", cx)
                        }),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use nenrin_git::testing::TestRepository;

    use super::*;
    use crate::ui::dialogs::testing::TestWindow;

    fn remotes(test: &TestRepository) -> Vec<(String, String)> {
        let remotes = test.repository().remotes().unwrap();
        let pair = |remote: Remote| (remote.name, remote.url);
        remotes.into_iter().map(pair).collect()
    }

    fn pair(name: &str, url: &str) -> (String, String) {
        (name.to_owned(), url.to_owned())
    }

    #[test]
    fn the_destination_of_a_push_is_the_upstream_or_the_only_remote() {
        let test = TestRepository::new();
        test.commit("Start");
        test.git(&["branch", "topic"]);
        let origin = test.add_origin();
        let read = || Snapshot::read(test.repository()).unwrap();
        let destination = |snapshot: &Snapshot, branch: &str| {
            destination(snapshot, branch)
                .map(|RemoteBranchName { remote, branch }| (remote, branch))
        };
        assert_eq!(destination(&read(), "topic"), Some(pair("origin", "topic")));
        assert_eq!(destination(&read(), "missing"), None);

        let url = origin.to_string_lossy();
        test.git(&["remote", "add", "team/fork", &url]);
        assert_eq!(destination(&read(), "topic"), None);
        test.git(&[
            "push",
            "--quiet",
            "--set-upstream",
            "team/fork",
            "topic:feat/a",
        ]);
        let snapshot = read();
        assert_eq!(
            destination(&snapshot, "topic"),
            Some(pair("team/fork", "feat/a"))
        );
        assert_eq!(split_upstream(&snapshot, "main"), None);

        // The branch follows a branch of this repository.
        test.git(&["branch", "--set-upstream-to", "main", "topic"]);
        assert_eq!(destination(&read(), "topic"), None);
    }

    #[gpui_kit::test]
    fn a_push_without_an_obvious_remote_asks(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        let origin = test.add_origin();
        test.git(&["remote", "add", "another", "/missing"]);
        let mut window = TestWindow::new(test.repository(), cx);
        window.click("Push");
        window.write_to("Branch on the remote", "a b");
        assert!(!window.is_enabled("Push"));
        window.write("feat/start");
        window.press("enter");
        let branches = test.git_in(&origin, &["branch", "--format=%(refname:short)"]);
        assert_eq!(branches.trim(), "feat/start");
        let snapshot = window.snapshot();
        let upstream = snapshot.branch().unwrap().upstream.as_ref().unwrap();
        assert_eq!(upstream.name, "origin/feat/start");
    }

    #[gpui_kit::test]
    fn a_push_without_a_remote_adds_one(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        let mut window = TestWindow::new(test.repository(), cx);
        window.press("shift-cmd-p");
        // The proposed name is `origin`, so the address has the focus.
        window.write("/srv/project.git");
        window.press("enter");
        assert_eq!(remotes(&test), [pair("origin", "/srv/project.git")]);
    }

    #[gpui_kit::test]
    fn the_list_changes_the_remotes(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        let mut window = TestWindow::new(test.repository(), cx);
        window.update(|window, cx| {
            window.dispatch_action(Box::new(crate::actions::ManageRemotes), cx);
        });
        window.click("Add remote…");
        window.write_to("Address", "/srv/project.git");
        window.click("Add remote");
        assert_eq!(remotes(&test), [pair("origin", "/srv/project.git")]);
        assert!(window.has("origin, /srv/project.git"));

        window.click("Add remote…");
        window.write_to("Name", "origin");
        window.write_to("Address", "/srv/other.git");
        assert!(!window.is_enabled("Add remote"), "the name exists");
        window.click("Cancel");

        window.click("Change the address");
        assert!(!window.is_enabled("Change address"), "nothing changes");
        window.write("--upload-pack=x");
        assert!(!window.is_enabled("Change address"), "Git reads an option");
        window.write("/srv/moved.git");
        window.press("enter");
        assert_eq!(remotes(&test), [pair("origin", "/srv/moved.git")]);

        window.click("Remove");
        assert_eq!(remotes(&test).len(), 1, "the dialog asks first");
        window.click("Remove remote");
        assert!(remotes(&test).is_empty());
        window.click("Done");
        assert!(!window.has("Done"));
    }

    #[gpui_kit::test]
    fn the_list_hides_a_password(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        let url = "https://user:secret@example.com/owner/name.git";
        test.git(&["remote", "add", "origin", url]);
        let mut window = TestWindow::new(test.repository(), cx);
        window.update(|window, cx| {
            window.dispatch_action(Box::new(crate::actions::ManageRemotes), cx);
        });
        assert!(window.has("origin, https://•••@example.com/owner/name.git"));

        // The hidden part stays in the address.
        window.click("Change the address");
        assert!(!window.is_enabled("Change address"), "nothing changes");
        window.click("Cancel");
        assert_eq!(remotes(&test), [pair("origin", url)]);
    }

    #[test]
    fn the_question_names_everything_that_disappears() {
        let test = TestRepository::new();
        test.commit("Start");
        test.add_origin();
        test.git(&["push", "--quiet", "--set-upstream", "origin", "main"]);
        let snapshot = Snapshot::read(test.repository()).unwrap();
        assert_eq!(
            loss(&snapshot, "origin"),
            "Nenrin forgets the address of origin and its 1 branch. 1 local branch loses the \
             upstream. The server keeps its commits. Nenrin cannot undo this."
        );
    }
}
