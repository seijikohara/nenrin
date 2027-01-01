//! The dialog that appears if a branch and its remote branch both have new commits.
//!
//! A server refuses a push then, and a pull cannot move the branch forward.

use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, TestSupportExt as _, Window,
    component::{
        ActiveTheme as _, Sizable as _, h_flex,
        radio::{Radio, RadioGroup},
        spinner::Spinner,
        v_flex,
    },
    div, relative, text,
};
use nenrin_git::{Commit, Error, Head, MergeMode, Operation, PullMode, RemoteBranchName};

use super::{Form, Style, branch_picker::Comparison, explained_option, open_form};
use crate::{
    format,
    model::{RepositoryEvent, RepositoryModel, Request},
    theme::{BODY, CAPTION},
    ui::elements::{button_caption, button_code, button_line, caption},
};

/// The history has the other commits.
const COMMIT_LIMIT: usize = 5;

/// The ways to continue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Rebase,
    Merge,
    Replace,
}

/// The operation that failed.
enum Cause {
    /// A push to this branch.
    Push(RemoteBranchName),
    /// A pull from the upstream with this name.
    Pull(String),
}

/// The commits of both branches.
enum State {
    Reading,
    Known(Comparison),
    Failed(SharedString),
}

struct Divergence {
    model: Entity<RepositoryModel>,
    branch: String,
    cause: Cause,
    /// The position if the branch is checked out. A pull changes only this branch.
    head: Option<Head>,
    choice: Choice,
    state: State,
    focus: FocusHandle,
    _reading: Task<()>,
    _events: Subscription,
}

/// Offers the ways to continue after a server refused a push.
///
/// The function reads the commits of the server first. A replacement must not
/// remove commits that the user has not seen.
pub fn resolve_push(
    model: &Entity<RepositoryModel>,
    operation: &Operation,
    window: &mut Window,
    cx: &mut App,
) {
    let Operation::Push {
        branch,
        destination,
        ..
    } = operation
    else {
        return;
    };
    let cause = Cause::Push(destination.clone());
    open(model, branch, cause, window, cx);
    // A problem with another remote must not affect the dialog.
    let fetch = Operation::FetchRemote {
        name: destination.remote.clone(),
    };
    model.update(cx, |model, cx| model.perform(fetch, cx));
}

/// Offers the ways to continue after a pull that can only move the branch forward.
pub fn resolve_pull(
    model: &Entity<RepositoryModel>,
    operation: &Operation,
    window: &mut Window,
    cx: &mut App,
) {
    if let Operation::Pull {
        head,
        upstream: Some(upstream),
        ..
    } = operation
        && let Some(branch) = head.branch()
    {
        let form = open(model, branch, Cause::Pull(upstream.clone()), window, cx);
        // The pull has read the commits of the server already.
        form.update(cx, |form, cx| form.compare(cx));
    }
}

fn open(
    model: &Entity<RepositoryModel>,
    branch: &str,
    cause: Cause,
    window: &mut Window,
    cx: &mut App,
) -> Entity<Divergence> {
    let form = cx.new(|cx| Divergence::new(model, branch, cause, cx));
    let style = Style::new("The remote branch has other commits", "Continue");
    open_form(style, form.clone(), model, window, cx);
    form
}

impl Divergence {
    fn new(
        model: &Entity<RepositoryModel>,
        branch: &str,
        cause: Cause,
        cx: &mut Context<Self>,
    ) -> Self {
        let snapshot = model.read(cx).snapshot();
        let head = snapshot.map(|snapshot| snapshot.status.head.clone());
        let head = head.filter(|head| head.branch() == Some(branch));
        let choice = match cause {
            Cause::Push(_) if head.is_none() => Choice::Replace,
            _ => Choice::Rebase,
        };
        let events = cx.subscribe(model, |this, _, event, cx| {
            if let RepositoryEvent::Performed(report) = event
                && let Request::Perform(Operation::FetchRemote { name }) = &report.request
                && let Cause::Push(destination) = &this.cause
                && *name == destination.remote
            {
                match &report.result {
                    Ok(_) => this.compare(cx),
                    Err(error) => this.fail(error, cx),
                }
            }
        });
        Self {
            model: model.clone(),
            branch: branch.to_owned(),
            cause,
            head,
            choice,
            state: State::Reading,
            focus: cx.focus_handle(),
            _reading: Task::ready(()),
            _events: events,
        }
    }

    /// Returns the name of the other branch for the user.
    fn other_branch(&self) -> String {
        match &self.cause {
            Cause::Push(RemoteBranchName { remote, branch }) => format!("{remote}/{branch}"),
            Cause::Pull(upstream) => upstream.clone(),
        }
    }

    const fn choices(&self) -> &'static [Choice] {
        match self.cause {
            Cause::Push(_) => &[Choice::Rebase, Choice::Merge, Choice::Replace],
            Cause::Pull(_) => &[Choice::Rebase, Choice::Merge],
        }
    }

    fn compare(&mut self, cx: &mut Context<Self>) {
        let repository = self.model.read(cx).repository().clone();
        let ours = format!("refs/heads/{}", self.branch);
        let theirs = match &self.cause {
            Cause::Push(destination) => remote_branch(destination),
            // The upstream can be a local branch.
            Cause::Pull(_) => format!("{}@{{upstream}}", self.branch),
        };
        let reading =
            cx.background_spawn(async move { Comparison::read(&repository, &ours, &theirs) });
        self._reading = cx.spawn(async move |this, cx| {
            let result = reading.await;
            // The user can close the dialog.
            let _ = this.update(cx, |this, cx| match result {
                Ok(comparison) => {
                    this.state = State::Known(comparison);
                    cx.notify();
                }
                Err(error) => this.fail(&error, cx),
            });
        });
    }

    fn fail(&mut self, error: &Error, cx: &mut Context<Self>) {
        log::info!("the commits of the remote are not available: {error}");
        let again = match self.cause {
            Cause::Push(_) => "push",
            Cause::Pull(_) => "pull",
        };
        let problem = format!("Nenrin cannot read the remote branch. Try to {again} again later");
        self.state = State::Failed(problem.into());
        cx.notify();
    }

    fn effect(&self, choice: Choice, comparison: &Comparison) -> String {
        let commits = |commits: &[Commit]| format::count(commits.len(), "commit");
        let next = match self.cause {
            Cause::Push(_) => " Push again afterwards.",
            Cause::Pull(_) => "",
        };
        match choice {
            Choice::Rebase | Choice::Merge if self.head.is_none() => {
                format!("Switch to {} first.", self.branch)
            }
            Choice::Rebase => format!(
                "Moves your {} after the new ones.{next}",
                commits(&comparison.ours)
            ),
            Choice::Merge => format!("Combines both branches with a merge commit.{next}"),
            Choice::Replace => format!(
                "Removes {} from the server for everyone. Nenrin cannot undo this.",
                commits(&comparison.theirs)
            ),
        }
    }

    fn render_choices(
        &self,
        comparison: &Comparison,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let choices = self.choices();
        let radios = choices.iter().map(|&choice| {
            let option = Radio::new(choice.label())
                .small()
                .label(choice.label())
                .text_size(BODY)
                .disabled(self.head.is_none() && choice != Choice::Replace);
            explained_option(option, self.effect(choice, comparison), cx)
        });
        RadioGroup::vertical("choice")
            .selected_index(choices.iter().position(|choice| *choice == self.choice))
            .children(radios)
            .on_change(cx.listener(|this, index: &usize, window, cx| {
                this.choice = choices[*index];
                // The dialog starts at the button Cancel. After a click on a choice,
                // the Return key continues.
                if !this.focus.contains_focused(window, cx) {
                    this.focus.focus(window, cx);
                }
                cx.notify();
            }))
    }
}

/// Returns the full name of the branch for Git. A local branch or a tag can have the same
/// short name.
fn remote_branch(name: &RemoteBranchName) -> String {
    format!("refs/remotes/{}/{}", name.remote, name.branch)
}

impl Choice {
    const fn label(self) -> &'static str {
        match self {
            Self::Rebase => "Pull with rebase",
            Self::Merge => "Pull with merge",
            Self::Replace => "Replace the remote branch",
        }
    }
}

impl Focusable for Divergence {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Form for Divergence {
    fn operation(&self, _: &App) -> Result<Operation, SharedString> {
        let comparison = match &self.state {
            State::Reading => return Err(SharedString::default()),
            State::Failed(problem) => return Err(problem.clone()),
            State::Known(comparison) => comparison,
        };
        if let (Cause::Push(destination), Choice::Replace) = (&self.cause, self.choice) {
            return Ok(Operation::Push {
                branch: self.branch.clone(),
                destination: destination.clone(),
                // The commit is the first one in the list.
                replaces: Some(comparison.their_tip),
            });
        }
        // The other choices change the current branch.
        let head = self.head.clone().ok_or_else(SharedString::default)?;
        Ok(match (&self.cause, self.choice) {
            (Cause::Pull(upstream), choice) => Operation::Pull {
                mode: if choice == Choice::Merge {
                    PullMode::Merge
                } else {
                    PullMode::Rebase
                },
                head,
                upstream: Some(upstream.clone()),
            },
            // The dialog has read the commits already. In contrast to a pull, these
            // operations need no upstream.
            (Cause::Push(destination), Choice::Merge) => Operation::Merge {
                source: remote_branch(destination),
                mode: MergeMode::Automatic,
                head,
            },
            (Cause::Push(destination), _) => Operation::Rebase {
                onto: remote_branch(destination),
                head,
            },
        })
    }

    fn is_unexpected(&self) -> bool {
        true
    }

    fn style(&self, _: &App) -> Option<Style> {
        let title = format!("{} has other commits", self.other_branch());
        let style = Style::new(title, self.choice.label());
        Some(if self.choice == Choice::Replace {
            style.dangerous()
        } else {
            style
        })
    }
}

impl Render for Divergence {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let explanation = match &self.cause {
            Cause::Push(_) => format!(
                "The server refused the push. The remote branch has commits that {} does not have.",
                self.branch
            ),
            Cause::Pull(upstream) => format!(
                "{} and {upstream} both have new commits. Select how to combine them.",
                self.branch
            ),
        };
        let content = v_flex()
            .id("divergence")
            .track_focus(&self.focus)
            .gap_4()
            .text_size(BODY)
            .child(div().line_height(relative(1.5)).child(text!(explanation)));
        match &self.state {
            State::Reading => content.child(
                h_flex()
                    .gap_2()
                    .text_color(cx.theme().muted_foreground)
                    .child(Spinner::new().small())
                    .child(text!("Reading the commits of the remote…")),
            ),
            // The dialog shows the problem below the fields.
            State::Failed(_) => content,
            State::Known(comparison) => content
                .child(render_commits(&comparison.theirs, cx))
                .child(self.render_choices(comparison, cx)),
        }
    }
}

/// Shows the first commits, and the number of the others.
fn render_commits(commits: &[Commit], cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let (now, muted) = (format::now(), theme.muted_foreground);
    let rows = commits.iter().take(COMMIT_LIMIT).map(|commit| {
        let (id, age) = (commit.id.short(), format::age(commit.committed_at, now));
        let author_and_age = format!("{}, {age}", commit.author.name);
        h_flex()
            .id(SharedString::from(commit.id.to_string()))
            .test_support()
            .role(Role::ListItem)
            .aria_label(commit.subject.clone())
            .aria_description(format!("{id}, {author_and_age}"))
            .gap_3()
            .child(
                button_code(id, cx)
                    .flex_none()
                    .text_size(CAPTION)
                    .text_color(muted),
            )
            .child(button_line("subject", commit.subject.clone()).flex_1())
            .child(button_caption(author_and_age, cx).flex_none())
    });
    let others = commits.len().saturating_sub(COMMIT_LIMIT);
    v_flex()
        .id("commits")
        .role(Role::List)
        .aria_label("Commits that only the remote has")
        .gap_1p5()
        .pl_3()
        .border_l_2()
        .border_color(theme.border)
        .children(rows)
        .children(
            (others > 0)
                .then(|| caption(format!("and {}", format::count(others, "other commit")), cx)),
        )
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use nenrin_git::testing::TestRepository;

    use super::*;
    use crate::ui::dialogs::testing::TestWindow;

    /// Creates a repository whose remote has a commit that nobody has fetched.
    fn diverged() -> TestRepository {
        let test = TestRepository::new();
        test.commit("Start");
        let origin = test.add_origin();
        test.git(&["push", "--quiet", "--set-upstream", "origin", "main"]);
        let colleague = test.beside("colleague");
        let (origin, folder) = (origin.to_string_lossy(), colleague.to_string_lossy());
        test.git(&["clone", "--quiet", "--branch", "main", &origin, &folder]);
        let theirs = ["commit", "--allow-empty", "--message", "Theirs"];
        test.git_in(&colleague, &theirs);
        test.git_in(&colleague, &["push", "--quiet", "origin", "main"]);
        test.commit("Ours");
        test
    }

    fn subjects(test: &TestRepository, name: &str) -> Vec<String> {
        let log = test.git(&["log", "--topo-order", "--format=%s", name]);
        log.lines().map(str::to_owned).collect()
    }

    /// Returns the subjects of the commits that the remote has.
    fn on_server(test: &TestRepository) -> Vec<String> {
        let origin = test.beside("origin.git");
        let log = test.git_in(&origin, &["log", "--topo-order", "--format=%s", "main"]);
        log.lines().map(str::to_owned).collect()
    }

    #[gpui_kit::test]
    fn a_rejected_push_offers_a_rebase(cx: &mut TestAppContext) {
        let test = diverged();
        let mut window = TestWindow::new(test.repository(), cx);
        window.click_in_title_bar("push");
        assert!(window.has("Theirs"), "the dialog shows the unknown commit");
        window.click("Pull with rebase");
        assert_eq!(subjects(&test, "main"), ["Ours", "Theirs", "Start"]);
        // The next push succeeds.
        window.click_in_title_bar("push");
        assert_eq!(test.tip("origin/main"), test.tip("main"));
    }

    #[gpui_kit::test]
    fn a_local_branch_with_the_same_name_does_not_replace_the_remote_branch(
        cx: &mut TestAppContext,
    ) {
        for (choice, expected) in [
            ("Pull with rebase", ["Ours", "Theirs", "Start"].as_slice()),
            (
                "Pull with merge",
                &["Merge remote-tracking branch 'origin/main'", "Theirs"],
            ),
        ] {
            let test = diverged();
            test.git(&["update-ref", "refs/heads/origin/main", "main~1"]);
            let mut window = TestWindow::new(test.repository(), cx);
            window.click_in_title_bar("push");
            window.click(choice);
            window.press("enter");
            let subjects = subjects(&test, "refs/heads/main");
            assert_eq!(subjects[..expected.len()], *expected, "{choice}");
        }
    }

    #[gpui_kit::test]
    fn another_server_does_not_affect_the_dialog(cx: &mut TestAppContext) {
        let test = diverged();
        test.git(&["remote", "add", "another", "/missing"]);
        let mut window = TestWindow::new(test.repository(), cx);
        window.click_in_title_bar("push");
        assert!(window.has("Theirs"), "the dialog reads only one server");
        assert!(window.is_enabled("Pull with rebase"));
    }

    #[gpui_kit::test]
    fn a_key_for_the_page_selects_no_way(cx: &mut TestAppContext) {
        let test = diverged();
        let mut window = TestWindow::new(test.repository(), cx);
        for (command, key) in [("push", "enter"), ("pull", "space")] {
            window.click_in_title_bar(command);
            assert_eq!(window.is_focused("Cancel"), Some(true), "{command}");
            window.press(key);
            assert!(!window.has("Cancel"), "{key} closes the dialog");
            assert_eq!(subjects(&test, "main"), ["Ours", "Start"], "{command}");
        }
    }

    #[gpui_kit::test]
    fn a_rejected_push_offers_a_merge(cx: &mut TestAppContext) {
        let test = diverged();
        let mut window = TestWindow::new(test.repository(), cx);
        window.click_in_title_bar("push");
        window.click("Pull with merge");
        window.press("enter");
        let parents = test.git(&["log", "-1", "--format=%P", "main"]);
        assert_eq!(parents.split_whitespace().count(), 2);
    }

    #[gpui_kit::test]
    fn a_pull_offers_a_rebase_or_a_merge(cx: &mut TestAppContext) {
        for (choice, parents) in [("Pull with rebase", 1), ("Pull with merge", 2)] {
            let test = diverged();
            let mut window = TestWindow::new(test.repository(), cx);
            window.click_in_title_bar("pull");
            assert!(window.has("Theirs"), "the dialog shows the unknown commit");
            assert!(!window.has("Replace the remote branch"));
            window.click(choice);
            window.press("enter");
            let line = test.git(&["log", "-1", "--format=%P", "main"]);
            assert_eq!(line.split_whitespace().count(), parents, "{choice}");
            assert!(subjects(&test, "main").contains(&"Theirs".to_owned()));
        }
    }

    #[gpui_kit::test]
    fn a_pull_changes_only_the_branch_in_the_window(cx: &mut TestAppContext) {
        let test = diverged();
        test.git(&["reset", "--quiet", "--hard", "HEAD~1"]);
        test.git(&["branch", "other"]);
        test.git(&["branch", "--set-upstream-to=origin/main", "other"]);
        let start = test.tip("main");
        // Another app switches the branch while the server sends the commits.
        let root = test.repository().root().display().to_string();
        let server = format!("git -C '{root}' switch --quiet other; git-upload-pack");
        test.git(&["config", "remote.origin.uploadpack", &server]);
        let mut window = TestWindow::new(test.repository(), cx);
        window.click_in_title_bar("pull");
        assert_eq!(test.git(&["branch", "--show-current"]).trim(), "other");
        for branch in ["main", "other"] {
            assert_eq!(test.tip(branch), start, "{branch}");
        }
        assert_eq!(subjects(&test, "origin/main"), ["Theirs", "Start"]);
        assert!(!window.has("Undo"), "there is nothing to undo");
    }

    #[gpui_kit::test]
    fn a_pull_reads_only_from_the_upstream_in_the_window(cx: &mut TestAppContext) {
        let test = diverged();
        test.git(&["reset", "--quiet", "--hard", "HEAD~1"]);
        let start = test.tip("main");
        let mut window = TestWindow::new(test.repository(), cx);
        test.git(&["branch", "another"]);
        test.git(&["switch", "--quiet", "another"]);
        test.commit("Another");
        test.git(&["switch", "--quiet", "main"]);
        test.git(&["branch", "--set-upstream-to=another", "main"]);
        // A click would give the window the time to read the new upstream.
        window.press("shift-cmd-l");
        assert_eq!(test.tip("main"), start);
    }

    #[gpui_kit::test]
    fn a_rejected_push_can_replace_the_remote_branch(cx: &mut TestAppContext) {
        let test = diverged();
        let mut window = TestWindow::new(test.repository(), cx);
        window.click_in_title_bar("push");
        window.click("Replace the remote branch");
        // An operation without an undo needs its button.
        window.press("enter");
        assert_eq!(on_server(&test), ["Theirs", "Start"]);
        // The button below the option has the same name.
        window.click("Replace the remote branch");
        assert_eq!(on_server(&test), ["Ours", "Start"]);
    }

    #[gpui_kit::test]
    fn a_replacement_removes_only_the_commits_in_the_dialog(cx: &mut TestAppContext) {
        let test = diverged();
        let mut window = TestWindow::new(test.repository(), cx);
        window.click_in_title_bar("push");
        window.click("Replace the remote branch");
        // A fetch of another app reads a commit that the dialog does not show.
        let colleague = test.beside("colleague");
        let unseen = ["commit", "--allow-empty", "--message", "Unseen"];
        test.git_in(&colleague, &unseen);
        test.git_in(&colleague, &["push", "--quiet", "origin", "main"]);
        test.git(&["fetch", "--quiet", "origin"]);
        window.click("Replace the remote branch");
        assert_eq!(on_server(&test), ["Unseen", "Theirs", "Start"]);
        assert!(window.has("Unseen"), "the dialog opens again");
        window.click("Replace the remote branch");
        window.click("Replace the remote branch");
        assert_eq!(on_server(&test), ["Ours", "Start"]);
    }

    #[gpui_kit::test]
    fn a_pull_needs_the_current_branch(cx: &mut TestAppContext) {
        let test = diverged();
        test.git(&["checkout", "--quiet", "-b", "other"]);
        let mut window = TestWindow::new(test.repository(), cx);
        let push = Operation::Push {
            branch: "main".to_owned(),
            destination: RemoteBranchName {
                remote: "origin".to_owned(),
                branch: "main".to_owned(),
            },
            replaces: None,
        };
        window.open(|model, window, cx| resolve_push(model, &push, window, cx));
        for option in ["Pull with rebase", "Pull with merge"] {
            assert!(!window.is_enabled(option), "{option}");
        }
        window.click("Cancel");
        assert_eq!(subjects(&test, "main"), ["Ours", "Start"]);
    }

    #[gpui_kit::test]
    fn a_missing_server_leaves_no_option(cx: &mut TestAppContext) {
        let test = diverged();
        let missing = test.beside("missing.git");
        let mut window = TestWindow::new(test.repository(), cx);
        test.git(&["remote", "set-url", "origin", &missing.to_string_lossy()]);
        let push = Operation::Push {
            branch: "main".to_owned(),
            destination: RemoteBranchName {
                remote: "origin".to_owned(),
                branch: "main".to_owned(),
            },
            replaces: None,
        };
        window.open(|model, window, cx| resolve_push(model, &push, window, cx));
        assert!(!window.has("Replace the remote branch"));
        assert!(!window.is_enabled("Pull with rebase"));
    }
}
