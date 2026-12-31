//! The dialogs that combine the current branch with another branch.

use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Window,
    component::{
        Sizable as _,
        radio::{Radio, RadioGroup},
        v_flex,
    },
    div,
};
use nenrin_git::{Head, MergeMode, Operation, short_name};

use super::{
    Form, Style,
    branch_picker::{BranchPicker, Comparison, local_branches, remote_branches},
    field, hint, open_form,
};
use crate::{format, model::RepositoryModel, theme::BODY};

/// The modes of a merge with their names and their effects.
const MODES: [(MergeMode, &str, &str); 4] = [
    (
        MergeMode::Automatic,
        "Automatic",
        "Creates a merge commit only if both branches have new commits.",
    ),
    (
        MergeMode::MergeCommit,
        "Always create a merge commit",
        "Keeps the branch visible in the history.",
    ),
    (
        MergeMode::FastForward,
        "Fast-forward only",
        "Moves the branch forward, and never creates a commit.",
    ),
    (
        MergeMode::Squash,
        "Squash",
        "Stages all changes together. You write one commit for them.",
    ),
];

/// How the commits of the two branches come together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Merge,
    Rebase,
}

struct Combine {
    kind: Kind,
    /// The position that the dialog names. Another branch must not receive the commits.
    head: Head,
    /// The name of the current branch, or a description of the current commit.
    current: String,
    other: Entity<BranchPicker>,
    mode: MergeMode,
    focus: FocusHandle,
}

/// Asks for the branch to combine with the current branch.
pub fn merge(model: &Entity<RepositoryModel>, window: &mut Window, cx: &mut App) {
    open(Kind::Merge, model, None, window, cx);
}

/// Asks how to combine the branch `source` with the current branch. A full name
/// always means the correct branch.
pub fn merge_from(
    model: &Entity<RepositoryModel>,
    source: &str,
    window: &mut Window,
    cx: &mut App,
) {
    open(Kind::Merge, model, Some(source), window, cx);
}

/// Asks for the branch that receives the commits of the current branch.
pub fn rebase(model: &Entity<RepositoryModel>, window: &mut Window, cx: &mut App) {
    open(Kind::Rebase, model, None, window, cx);
}

/// Explains what happens if the commits of the current branch move to the branch
/// `onto`. A full name always means the correct branch.
pub fn rebase_onto(model: &Entity<RepositoryModel>, onto: &str, window: &mut Window, cx: &mut App) {
    open(Kind::Rebase, model, Some(onto), window, cx);
}

fn open(
    kind: Kind,
    model: &Entity<RepositoryModel>,
    selected: Option<&str>,
    window: &mut Window,
    cx: &mut App,
) {
    let state = model.read(cx);
    let Some(snapshot) = state.snapshot().cloned() else {
        return;
    };
    let repository = state.repository().clone();
    let branch = snapshot.status.head.branch();
    let current = branch.map_or_else(|| "the current commit".to_owned(), str::to_owned);
    // Most branches move to the latest state of the default branch. The list has no
    // current branch.
    let default = snapshot
        .default_branch
        .as_deref()
        .filter(|_| kind == Kind::Rebase);
    let selected = selected.map(|name| snapshot.refs.full_name(name));
    let groups = [
        ("Branches", local_branches(&snapshot, branch)),
        ("Remote branches", remote_branches(&snapshot)),
    ];
    let form = cx.new(|cx| Combine {
        kind,
        head: snapshot.status.head.clone(),
        current: current.clone(),
        other: cx.new(|cx| {
            BranchPicker::new(
                repository,
                groups,
                selected.as_deref().or(default),
                window,
                cx,
            )
        }),
        mode: MergeMode::default(),
        focus: cx.focus_handle(),
    });
    let style = match kind {
        Kind::Merge => Style::new(format!("Merge into {current}"), "Merge"),
        Kind::Rebase => Style::new(format!("Rebase {current}"), "Rebase"),
    };
    open_form(style, form, model, window, cx);
}

impl Kind {
    /// Describes the effect, or explains why the operation has none.
    fn effect(
        self,
        current: &str,
        other: &str,
        mode: MergeMode,
        comparison: &Comparison,
    ) -> Result<String, String> {
        let commits = |number| format::count(number, "commit");
        let theirs = comparison.theirs.len();
        if theirs == 0 {
            return Err(format!("{current} already contains all commits of {other}"));
        }
        // A rebase leaves out merges.
        let moved = comparison.ours.iter();
        let moved = moved.filter(|commit| commit.parents.len() < 2).count();
        match self {
            Self::Merge if mode == MergeMode::FastForward && !comparison.ours.is_empty() => {
                Err(format!(
                    "{current} has {} that {other} does not have, so it cannot move forward",
                    commits(comparison.ours.len())
                ))
            }
            Self::Merge => Ok(format!(
                "{} of {other} {} new for {current}.",
                commits(theirs),
                if theirs == 1 { "is" } else { "are" }
            )),
            Self::Rebase if moved == 0 => Ok(format!(
                "{current} has no commits of its own. It moves to the latest commit of {other}."
            )),
            Self::Rebase => Ok(format!(
                "{} of {current} will follow the latest commit of {other}, and get new IDs.",
                commits(moved)
            )),
        }
    }
}

impl Combine {
    fn effect(&self, cx: &App) -> Option<Result<String, String>> {
        let other = self.other.read(cx);
        let (name, comparison) = (other.selected(cx)?, other.comparison()?);
        Some(
            self.kind
                .effect(&self.current, short_name(&name), self.mode, comparison),
        )
    }

    fn render_modes(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let selected = MODES.iter().position(|(mode, ..)| *mode == self.mode);
        let modes = MODES.map(|(_, name, effect)| {
            Radio::new(name)
                .small()
                .label(name)
                .text_size(BODY)
                .child(hint(effect, cx))
        });
        RadioGroup::vertical("mode")
            .selected_index(selected)
            .children(modes)
            .on_change(cx.listener(|this, index: &usize, _, cx| {
                this.mode = MODES[*index].0;
                cx.notify();
            }))
    }
}

impl Focusable for Combine {
    /// The Return key opens the list if no branch is selected. It performs the
    /// operation otherwise.
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.other.read(cx).selected(cx).is_some() {
            self.focus.clone()
        } else {
            self.other.focus_handle(cx)
        }
    }
}

impl Form for Combine {
    fn operation(&self, cx: &App) -> Result<Operation, SharedString> {
        let other = self.other.read(cx).selected(cx);
        let other = other.ok_or_else(SharedString::default)?.to_string();
        if let Some(Err(problem)) = self.effect(cx) {
            return Err(problem.into());
        }
        let head = self.head.clone();
        Ok(match self.kind {
            Kind::Merge => Operation::Merge {
                source: other,
                mode: self.mode,
                head,
            },
            Kind::Rebase => Operation::Rebase { onto: other, head },
        })
    }
}

impl Render for Combine {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = match self.kind {
            Kind::Merge => "Branch",
            Kind::Rebase => "Onto",
        };
        let effect = self.effect(cx).and_then(Result::ok);
        v_flex()
            .id("combine")
            .track_focus(&self.focus)
            .gap_4()
            .child(
                v_flex()
                    .gap_1p5()
                    .child(field(label, self.other.clone()))
                    .children(effect.map(|effect| hint(effect, cx))),
            )
            .children(
                (self.kind == Kind::Merge)
                    .then(|| div().child(field("Result", self.render_modes(cx)))),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use nenrin_git::testing::TestRepository;

    use super::*;
    use crate::ui::dialogs::testing::TestWindow;

    #[gpui_kit::test]
    fn a_name_selects_the_branch(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        test.git(&["checkout", "-b", "topic"]);
        test.commit("Topic");
        test.git(&["checkout", "main"]);
        let mut window = TestWindow::new(test.repository(), cx);
        for name in ["topic", "refs/heads/topic"] {
            window.open(|model, window, cx| merge_from(model, name, window, cx));
            assert!(window.is_enabled("Merge"), "{name}");
            window.press("escape");
        }
    }

    #[gpui_kit::test]
    fn another_branch_receives_no_commits(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        let start = test.commit("Start");
        test.git(&["branch", "other"]);
        test.git(&["checkout", "-b", "topic"]);
        test.commit("Topic");
        for button in ["Merge", "Rebase"] {
            test.git(&["checkout", "main"]);
            let mut window = TestWindow::new(test.repository(), cx);
            window.open(|model, window, cx| match button {
                "Merge" => merge_from(model, "topic", window, cx),
                _ => rebase_onto(model, "topic", window, cx),
            });
            test.git(&["checkout", "other"]);
            window.click(button);
            for branch in ["main", "other"] {
                assert_eq!(test.tip(branch), start, "{button} {branch}");
            }
        }
    }

    #[test]
    fn the_effect_depends_on_the_commits_of_both_branches() {
        let test = TestRepository::new();
        test.commit("Start");
        test.git(&["checkout", "-b", "topic"]);
        test.commit("Topic");
        let effect = |kind: Kind, mode| {
            let comparison = Comparison::read(test.repository(), "main", "topic").unwrap();
            kind.effect("main", "topic", mode, &comparison)
        };
        let merge = |mode| effect(Kind::Merge, mode);
        let new = Ok("1 commit of topic is new for main.".to_owned());
        assert_eq!(merge(MergeMode::Automatic), new);
        assert_eq!(merge(MergeMode::FastForward), new);
        assert!(
            effect(Kind::Rebase, MergeMode::Automatic)
                .unwrap()
                .starts_with("main has no commits of its own")
        );

        test.git(&["checkout", "main"]);
        test.commit("Main");
        assert_eq!(merge(MergeMode::Automatic), new);
        assert!(merge(MergeMode::FastForward).is_err());
        assert!(
            effect(Kind::Rebase, MergeMode::Automatic)
                .unwrap()
                .starts_with("1 commit of main will follow")
        );

        test.git(&["merge", "topic", "--message", "Merge"]);
        for kind in [Kind::Merge, Kind::Rebase] {
            assert!(effect(kind, MergeMode::Automatic).is_err());
        }
    }
}
