//! The dialog for a new worktree.

use std::{
    cmp::Reverse,
    env,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement as _,
    PathPromptOptions, Render, SharedString, Styled as _, Subscription, Window,
    component::{
        IndexPath,
        button::Button,
        h_flex,
        input::{Input, InputEvent, InputState},
        radio::{Radio, RadioGroup},
        searchable_list::SearchableVec,
        select::{Select, SelectEvent, SelectItem, SelectState},
    },
    div,
};
use nenrin_git::{Operation, short_name};

use crate::{
    format,
    model::{RepositoryModel, Snapshot},
    ui::dialogs::{
        Form, Style, branches::read_revision, check_name, explain, field, fields, open_form,
        unlabeled,
    },
};

/// The choices for the branch, in the order of the buttons.
const MODES: [&str; 2] = ["New branch", "Existing branch"];

/// Asks for the folder and the branch of a new worktree.
///
/// `branch` is the full name of the proposed branch. If another worktree has checked
/// it out already, or if it is any other name of a commit, a new branch starts there.
pub fn add(
    model: &Entity<RepositoryModel>,
    branch: Option<&str>,
    window: &mut Window,
    cx: &mut App,
) {
    let state = model.read(cx);
    let Some(snapshot) = state.snapshot().cloned() else {
        return;
    };
    let main = snapshot
        .worktrees
        .iter()
        .find(|worktree| worktree.is_main)
        .map_or(state.repository().root(), |worktree| &worktree.path);
    let base = main.with_file_name(state.repository().name());
    let form = cx.new(|cx| AddWorktree::new(snapshot, base, branch, window, cx));
    let style = Style::new("New worktree", "Create worktree");
    open_form(style, form, model, window, cx);
}

struct AddWorktree {
    snapshot: Arc<Snapshot>,
    /// The path that all proposed folders start with.
    base: PathBuf,
    /// The branches that no worktree has checked out.
    choices: Vec<Choice>,
    is_new: bool,
    name: Entity<InputState>,
    start: Entity<InputState>,
    branch: Entity<SelectState<SearchableVec<Choice>>>,
    folder: Entity<InputState>,
    /// The latest proposed folder. Another text in the field is a decision of
    /// the user.
    proposal: String,
    _subscriptions: [Subscription; 2],
}

/// An existing branch for a worktree.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Choice {
    /// The name for Git, such as `refs/remotes/origin/main`. A local branch and a
    /// branch of a remote can have the same name in the list.
    full_name: SharedString,
    /// The name of the local branch.
    name: String,
    /// Whether Git has to create the local branch.
    is_remote: bool,
}

impl SelectItem for Choice {
    type Value = SharedString;

    fn title(&self) -> SharedString {
        short_name(&self.full_name).to_owned().into()
    }

    fn value(&self) -> &SharedString {
        &self.full_name
    }
}

/// Returns the branches that a new worktree can check out. The branch with the
/// newest commit is the first.
fn choices(snapshot: &Snapshot) -> Vec<Choice> {
    let refs = &snapshot.refs;
    let mut local: Vec<_> = refs
        .branches
        .iter()
        .filter(|branch| branch.worktree.is_none())
        .collect();
    local.sort_by_key(|branch| Reverse(branch.committed_at));
    let mut remote: Vec<_> = refs
        .remote_branches
        .iter()
        .filter(|branch| refs.branches.iter().all(|local| local.name != branch.name))
        .collect();
    remote.sort_by_key(|branch| Reverse(branch.committed_at));
    let local = local.into_iter().map(|branch| Choice {
        full_name: branch.full_name().into(),
        name: branch.name.clone(),
        is_remote: false,
    });
    let remote = remote.into_iter().map(|branch| Choice {
        full_name: branch.full_name().into(),
        name: branch.name.clone(),
        is_remote: true,
    });
    local.chain(remote).collect()
}

/// Returns a new folder beside the repository. The name ends with the last part
/// of the branch, and with a number if the folder exists.
fn proposed_folder(base: &Path, branch: &str) -> PathBuf {
    let part = branch.rsplit('/').next().unwrap_or_default();
    let name = base
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = if part.is_empty() {
        name
    } else {
        format!("{name}-{part}")
    };
    let mut folder = base.with_file_name(&name);
    let mut number = 1;
    while !part.is_empty() && folder.exists() {
        number += 1;
        folder = base.with_file_name(format!("{name}-{number}"));
    }
    folder
}

/// Reads a path that can start with `~`.
fn read_folder(text: &str) -> Result<PathBuf, SharedString> {
    let text = text.trim();
    if text.is_empty() {
        return Err(SharedString::default());
    }
    let folder = match (text.strip_prefix("~/"), env::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(text),
    };
    if folder.is_relative() {
        Err("The folder must start with / or ~/".into())
    } else if folder.exists() {
        Err("The folder exists already".into())
    } else {
        Ok(folder)
    }
}

impl AddWorktree {
    fn new(
        snapshot: Arc<Snapshot>,
        base: PathBuf,
        branch: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let choices = choices(&snapshot);
        let proposed =
            branch.and_then(|name| choices.iter().position(|choice| choice.full_name == name));
        let start = branch
            .filter(|_| proposed.is_none())
            .or(snapshot.default_branch.as_deref())
            .unwrap_or("HEAD");
        let start = snapshot.refs.unambiguous_name(start).to_owned();

        let name = cx.new(|cx| InputState::new(window, cx).placeholder("feat/login"));
        let branch = cx.new(|cx| {
            let selected = proposed.map(IndexPath::new);
            SelectState::new(SearchableVec::new(choices.clone()), selected, window, cx)
                .searchable(true)
        });
        let subscriptions = [
            cx.subscribe_in(&name, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.propose_folder(window, cx);
                }
            }),
            cx.subscribe_in(
                &branch,
                window,
                |this, _, _: &SelectEvent<_>, window, cx| {
                    this.propose_folder(window, cx);
                },
            ),
        ];
        let mut form = Self {
            is_new: proposed.is_none(),
            snapshot,
            base,
            choices,
            name,
            start: cx.new(|cx| InputState::new(window, cx).default_value(start)),
            branch,
            folder: cx.new(|cx| InputState::new(window, cx).placeholder("~/project-login")),
            proposal: String::new(),
            _subscriptions: subscriptions,
        };
        form.propose_folder(window, cx);
        form
    }

    fn selected<'a>(&'a self, cx: &'a App) -> Option<&'a Choice> {
        let name = self.branch.read(cx).selected_value()?;
        self.choices.iter().find(|choice| choice.full_name == *name)
    }

    /// Returns the name of the local branch.
    fn branch_name(&self, cx: &App) -> String {
        if self.is_new {
            self.name.read(cx).value().trim().to_owned()
        } else {
            self.selected(cx)
                .map(|choice| choice.name.clone())
                .unwrap_or_default()
        }
    }

    /// Adapts the folder to the branch, unless the user selected another one.
    fn propose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.folder.read(cx).value() != self.proposal.as_str() {
            return;
        }
        let branch = self.branch_name(cx);
        self.proposal = if branch.is_empty() {
            String::new()
        } else {
            format::path(&proposed_folder(&self.base, &branch))
        };
        let proposal = self.proposal.clone();
        self.folder
            .update(cx, |folder, cx| folder.set_value(proposal, window, cx));
    }

    /// Asks for the folder that contains the new folder.
    fn select_location(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(folders))) = selection.await else {
                return;
            };
            let Some(location) = folders.into_iter().next() else {
                return;
            };
            // The dialog can be closed.
            let _ = this.update_in(cx, |this, window, cx| {
                this.set_location(&location, window, cx);
            });
        })
        .detach();
    }

    fn set_location(&mut self, location: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.base.file_name().map(PathBuf::from).unwrap_or_default();
        self.base = location.join(name);
        // The new location replaces a folder that the user typed.
        self.proposal = self.folder.read(cx).value().to_string();
        self.propose_folder(window, cx);
    }
}

impl Focusable for AddWorktree {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.is_new {
            self.name.focus_handle(cx)
        } else {
            self.branch.focus_handle(cx)
        }
    }
}

impl Form for AddWorktree {
    fn operation(&self, cx: &App) -> Result<Operation, SharedString> {
        let branch = self.branch_name(cx);
        let start = if self.is_new {
            check_name(&branch)?;
            let mut branches = self.snapshot.refs.branches.iter();
            if branches.any(|other| other.name == branch) {
                return Err(format!("The branch {branch} exists already").into());
            }
            let start = self.start.read(cx).value();
            Some(read_revision(Some(&self.snapshot), &start)?)
        } else {
            let choice = self.selected(cx).ok_or_else(SharedString::default)?;
            choice.is_remote.then(|| choice.full_name.to_string())
        };
        Ok(Operation::AddWorktree {
            path: read_folder(&self.folder.read(cx).value())?,
            branch,
            start,
        })
    }
}

impl Render for AddWorktree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let modes = MODES.map(|label| {
            Radio::new(label)
                .label(label)
                .disabled(label == MODES[1] && self.choices.is_empty())
        });
        let form = fields().child(unlabeled(
            RadioGroup::horizontal("mode")
                .children(modes)
                .selected_index(Some(usize::from(!self.is_new)))
                .on_change(cx.listener(|this, index: &usize, window, cx| {
                    this.is_new = *index == 0;
                    this.propose_folder(window, cx);
                })),
        ));
        let form = if self.is_new {
            form.child(field("Name", Input::new(&self.name).aria_label("Name")))
                .child(field(
                    "Start at",
                    Input::new(&self.start).aria_label("Start at"),
                ))
        } else {
            let branch = Select::new(&self.branch)
                .accessibility_label("Branch")
                .placeholder("Select a branch")
                .search_placeholder("Search the branches");
            form.child(explain(
                field("Branch", branch),
                "Git checks out a branch in one worktree only, so the list has no branches of \
                 other worktrees.",
            ))
        };
        form.child(field(
            "Folder",
            h_flex()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&self.folder).aria_label("Folder")),
                )
                .child(
                    Button::new("select-location")
                        .outline()
                        .label("Select location…")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.select_location(window, cx)),
                        ),
                ),
        ))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AnyWindowHandle, TestAppContext, base::Root, px, size};
    use nenrin_git::testing::TestRepository;

    use super::*;

    /// Opens the form for a branch.
    fn open(
        test: &TestRepository,
        branch: Option<&str>,
        cx: &mut TestAppContext,
    ) -> (AnyWindowHandle, Entity<AddWorktree>) {
        cx.update(gpui_kit::init);
        let snapshot = Arc::new(Snapshot::read(test.repository()).unwrap());
        let base = test.beside("project");
        let mut form = None;
        let window = cx.open_window(size(px(600.), px(600.)), |window, cx| {
            let view = cx.new(|cx| AddWorktree::new(snapshot, base, branch, window, cx));
            form = Some(view.clone());
            Root::new(view, window, cx)
        });
        (window.into(), form.unwrap())
    }

    /// Opens the form for a branch, and returns its operation.
    fn operation(
        test: &TestRepository,
        branch: Option<&str>,
        cx: &mut TestAppContext,
    ) -> Result<Operation, SharedString> {
        let (_, form) = open(test, branch, cx);
        form.read_with(cx, |form, cx| form.operation(cx))
    }

    fn repository() -> TestRepository {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Add a file");
        test.git(&["branch", "feat/login"]);
        test.git(&["branch", "remote-only"]);
        test.add_origin();
        test.git(&["push", "--quiet", "origin", "remote-only"]);
        test.git(&["branch", "--delete", "--force", "remote-only"]);
        test
    }

    #[gpui_kit::test]
    fn a_free_branch_needs_no_other_input(cx: &mut TestAppContext) {
        let test = repository();
        assert_eq!(
            operation(&test, Some("refs/heads/feat/login"), cx),
            Ok(Operation::AddWorktree {
                path: test.beside("project-login"),
                branch: "feat/login".to_owned(),
                start: None,
            })
        );
    }

    #[gpui_kit::test]
    fn a_remote_branch_gets_a_local_one(cx: &mut TestAppContext) {
        let test = repository();
        assert_eq!(
            operation(&test, Some("refs/remotes/origin/remote-only"), cx),
            Ok(Operation::AddWorktree {
                path: test.beside("project-remote-only"),
                branch: "remote-only".to_owned(),
                start: Some("refs/remotes/origin/remote-only".to_owned()),
            })
        );
    }

    #[gpui_kit::test]
    fn branches_with_the_same_label_stay_apart(cx: &mut TestAppContext) {
        let test = repository();
        test.git(&["branch", "origin/remote-only"]);
        let selected = |name, cx: &mut TestAppContext| match operation(&test, Some(name), cx) {
            Ok(Operation::AddWorktree { branch, start, .. }) => (branch, start),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            selected("refs/heads/origin/remote-only", cx),
            ("origin/remote-only".to_owned(), None)
        );
        let remote = "refs/remotes/origin/remote-only";
        assert_eq!(
            selected(remote, cx),
            ("remote-only".to_owned(), Some(remote.to_owned()))
        );
    }

    #[gpui_kit::test]
    fn a_new_branch_starts_at_the_branch_and_not_at_the_tag(cx: &mut TestAppContext) {
        let test = repository();
        test.git(&["tag", "main"]);
        let form = open(&test, Some("refs/heads/main"), cx);
        let operation = cx.update_window(form.0, |_, window, cx| {
            form.1.update(cx, |form, cx| {
                assert_eq!(form.start.read(cx).value(), "main");
                let set = |name: &mut InputState, cx: &mut Context<InputState>| {
                    name.set_value("work", window, cx);
                };
                form.name.update(cx, set);
                form.folder.update(cx, |folder, cx| {
                    let path = test.beside("work").display().to_string();
                    folder.set_value(path, window, cx);
                });
                form.operation(cx)
            })
        });
        assert_eq!(
            operation.unwrap(),
            Ok(Operation::AddWorktree {
                path: test.beside("work"),
                branch: "work".to_owned(),
                start: Some("refs/heads/main".to_owned()),
            })
        );
    }

    #[gpui_kit::test]
    fn a_used_branch_is_only_the_start(cx: &mut TestAppContext) {
        let test = repository();
        // The user has to type a name.
        assert_eq!(
            operation(&test, Some("refs/heads/main"), cx),
            Err(SharedString::default())
        );
        let snapshot = Snapshot::read(test.repository()).unwrap();
        let labels: Vec<_> = choices(&snapshot)
            .into_iter()
            .map(|choice| choice.title().to_string())
            .collect();
        assert_eq!(labels, ["feat/login", "origin/remote-only"]);
    }

    #[test]
    fn a_folder_is_absolute_and_new() {
        let test = TestRepository::new();
        let existing = test.beside("project").display().to_string();
        assert!(read_folder(&existing).is_err());
        assert!(read_folder("project-login").is_err());
        assert_eq!(read_folder("  "), Err(SharedString::default()));
        let new = test.beside("project-login");
        assert_eq!(read_folder(&format!(" {} ", new.display())), Ok(new));
        let home = env::home_dir().unwrap();
        assert_eq!(
            read_folder("~/a folder that is not here"),
            Ok(home.join("a folder that is not here"))
        );
    }
}
