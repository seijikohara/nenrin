//! The selection of a branch, and the comparison with the current branch.

use std::cmp::Reverse;

use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement as _,
    Render, SharedString, Styled as _, Task, Window,
    component::{
        h_flex,
        select::{SearchableVec, Select, SelectEvent, SelectGroup, SelectItem, SelectState},
    },
};
use nenrin_git::{Commit, Error, Oid, Repository};

use crate::{
    format,
    model::Snapshot,
    theme::BODY,
    ui::elements::{button_line, caption},
};

type Choices = SearchableVec<SelectGroup<Choice>>;

/// A branch in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    /// The name for the user, such as `main` or `origin/main`.
    name: SharedString,
    /// The name for Git, such as `refs/heads/main`.
    full_name: SharedString,
    committed_at: i64,
}

/// The commits that only one of two branches has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comparison {
    /// The commits that only the other branch has, the newest first.
    pub theirs: Vec<Commit>,
    /// The commits that only the own branch has, the newest first.
    pub ours: Vec<Commit>,
    /// The latest commit of the other branch.
    pub their_tip: Oid,
}

/// A list of branches with a search field.
pub struct BranchPicker {
    state: Entity<SelectState<Choices>>,
    repository: Repository,
    /// The comparison of `HEAD` with the selected branch.
    comparison: Option<Comparison>,
    /// The next selection cancels the task.
    _comparing: Task<()>,
}

impl SelectItem for Choice {
    type Value = SharedString;

    fn title(&self) -> SharedString {
        self.name.clone()
    }

    fn value(&self) -> &SharedString {
        &self.full_name
    }

    fn render(&self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        h_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .text_size(BODY)
            .child(button_line("name", self.name.clone()).flex_1())
            .child(caption(format::age(self.committed_at, format::now()), cx).flex_none())
    }
}

impl Comparison {
    /// Compares two names that Git understands. The function blocks.
    ///
    /// # Errors
    ///
    /// Returns an error if a name has no commit.
    pub fn read(repository: &Repository, ours: &str, theirs: &str) -> Result<Self, Error> {
        // Another app can move the branch between the readings.
        let their_tip = repository.resolve(&format!("{theirs}^{{commit}}"))?;
        let theirs = their_tip.to_string();
        Ok(Self {
            theirs: repository.commits_between(ours, &theirs)?,
            ours: repository.commits_between(&theirs, ours)?,
            their_tip,
        })
    }
}

/// Returns the local branches other than `excluded`, the newest first.
pub fn local_branches(snapshot: &Snapshot, excluded: Option<&str>) -> Vec<Choice> {
    let branches = snapshot.refs.branches.iter();
    newest_first(
        branches
            .filter(|branch| Some(branch.name.as_str()) != excluded)
            .map(|branch| Choice {
                name: branch.name.clone().into(),
                full_name: branch.full_name().into(),
                committed_at: branch.committed_at,
            }),
    )
}

/// Returns the branches of all remotes, the newest first.
pub fn remote_branches(snapshot: &Snapshot) -> Vec<Choice> {
    let branches = snapshot.refs.remote_branches.iter();
    newest_first(branches.map(|branch| Choice {
        name: format!("{}/{}", branch.remote, branch.name).into(),
        full_name: branch.full_name().into(),
        committed_at: branch.committed_at,
    }))
}

fn newest_first(choices: impl Iterator<Item = Choice>) -> Vec<Choice> {
    let mut choices: Vec<Choice> = choices.collect();
    choices.sort_by_key(|choice| Reverse(choice.committed_at));
    choices
}

impl BranchPicker {
    /// Shows the groups of branches. `selected` is the full name of the first value.
    pub fn new(
        repository: Repository,
        groups: impl IntoIterator<Item = (&'static str, Vec<Choice>)>,
        selected: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let groups: Vec<SelectGroup<Choice>> = groups
            .into_iter()
            .filter(|(_, choices)| !choices.is_empty())
            .map(|(title, choices)| SelectGroup::new(title).items(choices))
            .collect();
        let state = cx.new(|cx| {
            let mut state =
                SelectState::new(SearchableVec::new(groups), None, window, cx).searchable(true);
            if let Some(selected) = selected {
                state.set_selected_value(&selected.to_owned().into(), window, cx);
            }
            state
        });
        cx.subscribe(&state, |this, _, _: &SelectEvent<Choices>, cx| {
            this.compare(cx);
        })
        .detach();
        let mut picker = Self {
            state,
            repository,
            comparison: None,
            _comparing: Task::ready(()),
        };
        picker.compare(cx);
        picker
    }

    /// Returns the full name of the selected branch, such as `refs/heads/main`.
    pub fn selected(&self, cx: &App) -> Option<SharedString> {
        self.state.read(cx).selected_value().cloned()
    }

    /// Returns the comparison, or `None` while Git reads it. The value also stays
    /// `None` if the repository has no commits.
    pub fn comparison(&self) -> Option<&Comparison> {
        self.comparison.as_ref()
    }

    fn compare(&mut self, cx: &mut Context<Self>) {
        self.comparison = None;
        cx.notify();
        let Some(branch) = self.selected(cx) else {
            return;
        };
        let repository = self.repository.clone();
        let reading =
            cx.background_spawn(async move { Comparison::read(&repository, "HEAD", &branch) });
        self._comparing = cx.spawn(async move |this, cx| {
            let result = reading.await;
            // The user can close the dialog.
            let _ = this.update(cx, |this, cx| {
                this.comparison = result
                    .inspect_err(|error| log::info!("Git cannot compare the branches: {error}"))
                    .ok();
                cx.notify();
            });
        });
    }
}

impl Focusable for BranchPicker {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.state.focus_handle(cx)
    }
}

impl Render for BranchPicker {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Select::new(&self.state)
            .id("branch")
            .accessibility_label("Branch")
            .placeholder("Select a branch")
            .search_placeholder("Search the branches")
    }
}
