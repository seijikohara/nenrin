//! The order and the actions of the commits in a rebase.

use std::collections::HashMap;

use nenrin_git::{Commit, Oid, RebaseAction, RebaseStep};

/// What the user selected for a commit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Choice {
    #[default]
    Keep,
    EditMessage,
    Squash,
    Fixup,
    Drop,
    Stop,
}

impl Choice {
    pub const ALL: [Self; 6] = [
        Self::Keep,
        Self::EditMessage,
        Self::Squash,
        Self::Fixup,
        Self::Drop,
        Self::Stop,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Keep => "Keep",
            Self::EditMessage => "Edit message",
            Self::Squash => "Squash",
            Self::Fixup => "Fixup",
            Self::Drop => "Drop",
            Self::Stop => "Stop here",
        }
    }

    pub const fn explanation(self) -> &'static str {
        match self {
            Self::Keep => "The commit stays as it is.",
            Self::EditMessage => "The commit gets another message.",
            Self::Squash => {
                "The commit above receives the changes. Its message contains both messages."
            }
            Self::Fixup => "The commit above receives the changes, and keeps its message.",
            Self::Drop => "The commit and its changes disappear.",
            Self::Stop => {
                "The rebase stops after this commit. Change the commit, and then continue."
            }
        }
    }

    /// The key that selects the choice. Git uses the same letters in its editor.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Keep => "p",
            Self::EditMessage => "r",
            Self::Squash => "s",
            Self::Fixup => "f",
            Self::Drop => "d",
            Self::Stop => "e",
        }
    }

    pub const fn action(self) -> RebaseAction {
        match self {
            Self::Keep | Self::EditMessage => RebaseAction::Pick,
            Self::Squash => RebaseAction::Squash,
            Self::Fixup => RebaseAction::Fixup,
            Self::Drop => RebaseAction::Drop,
            Self::Stop => RebaseAction::Edit,
        }
    }

    /// Returns the choice that led to a step.
    const fn of(step: &RebaseStep) -> Self {
        match step.action {
            RebaseAction::Pick if step.message.is_some() => Self::EditMessage,
            RebaseAction::Pick => Self::Keep,
            RebaseAction::Squash => Self::Squash,
            RebaseAction::Fixup => Self::Fixup,
            RebaseAction::Drop => Self::Drop,
            RebaseAction::Edit => Self::Stop,
        }
    }

    /// Returns whether the changes become a part of the commit above.
    pub const fn joins_previous(self) -> bool {
        matches!(self, Self::Squash | Self::Fixup)
    }
}

/// The steps, the oldest first.
#[derive(Clone, Debug)]
pub struct Plan {
    steps: Vec<Step>,
}

#[derive(Clone, Debug)]
pub struct Step {
    pub commit: Commit,
    pub choice: Choice,
    /// The position before the first change.
    original: usize,
}

impl Plan {
    /// Lists the commits in the order of earlier steps, and with the same choices. A
    /// commit without a step follows the others.
    pub fn new(commits: Vec<Commit>, earlier: &[RebaseStep]) -> Self {
        let earlier: HashMap<Oid, (usize, Choice)> = earlier
            .iter()
            .enumerate()
            .map(|(position, step)| (step.id, (position, Choice::of(step))))
            .collect();
        let steps = commits.into_iter().enumerate().map(|(original, commit)| {
            let known = earlier.get(&commit.id);
            Step {
                choice: known.map(|(_, choice)| *choice).unwrap_or_default(),
                commit,
                original,
            }
        });
        let mut steps: Vec<_> = steps.collect();
        steps.sort_by_key(|step| {
            let known = earlier.get(&step.commit.id);
            known.map_or(usize::MAX, |(position, _)| *position)
        });
        Self { steps }
    }

    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    pub fn choose(&mut self, index: usize, choice: Choice) {
        if let Some(step) = self.steps.get_mut(index) {
            step.choice = choice;
        }
    }

    /// Moves a step to another position.
    pub fn move_step(&mut self, from: usize, to: usize) {
        if from < self.steps.len() && to < self.steps.len() {
            let step = self.steps.remove(from);
            self.steps.insert(to, step);
        }
    }

    pub fn is_changed(&self) -> bool {
        let mut steps = self.steps.iter().enumerate();
        steps.any(|(index, step)| step.original != index || step.choice != Choice::Keep)
    }

    /// Returns the reason why Git cannot perform the plan.
    pub fn problem(&self) -> Option<String> {
        let mut kept = self.steps.iter().filter(|step| step.choice != Choice::Drop);
        let first = kept.next()?;
        first.choice.joins_previous().then(|| {
            let choice = first.choice.label();
            let subject = &first.commit.subject;
            format!("{choice} needs a commit above “{subject}”")
        })
    }

    /// Returns the number of commits after the rebase.
    pub fn result_count(&self) -> usize {
        let steps = self.steps.iter();
        steps
            .filter(|step| step.choice != Choice::Drop && !step.choice.joins_previous())
            .count()
    }

    pub fn stop_count(&self) -> usize {
        let steps = self.steps.iter();
        steps.filter(|step| step.choice == Choice::Stop).count()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use nenrin_git::Person;

    use super::*;

    fn plan(choices: &[Choice]) -> Plan {
        let author = Arc::new(Person {
            name: "Author".to_owned(),
            email: "author@example.com".to_owned(),
        });
        let commits = (1..=choices.len()).map(|number| Commit {
            id: format!("{number:040x}").parse().unwrap(),
            parents: Vec::new(),
            author: author.clone(),
            authored_at: 0,
            committed_at: 0,
            subject: number.to_string(),
        });
        let mut plan = Plan::new(commits.collect(), &[]);
        for (index, choice) in choices.iter().enumerate() {
            plan.choose(index, *choice);
        }
        plan
    }

    fn subjects(plan: &Plan) -> String {
        let steps = plan.steps().iter();
        steps.map(|step| step.commit.subject.as_str()).collect()
    }

    #[test]
    fn a_step_moves_in_both_directions() {
        let mut plan = plan(&[Choice::Keep; 4]);
        assert!(!plan.is_changed());
        plan.move_step(0, 2);
        assert_eq!(subjects(&plan), "2314");
        assert!(plan.is_changed());
        plan.move_step(2, 0);
        assert_eq!(subjects(&plan), "1234");
        assert!(!plan.is_changed());
        plan.move_step(3, 4);
        assert_eq!(subjects(&plan), "1234");
    }

    #[test]
    fn earlier_steps_keep_their_order_and_their_choices() {
        let commits: Vec<Commit> = {
            let steps = plan(&[Choice::Keep; 6]).steps.into_iter();
            steps.map(|step| step.commit).collect()
        };
        let step = |index: usize, action, message: Option<&str>| RebaseStep {
            id: commits[index].id,
            action,
            message: message.map(str::to_owned),
        };
        let missing = RebaseStep {
            id: "f".repeat(40).parse().unwrap(),
            action: RebaseAction::Pick,
            message: None,
        };
        let steps = [
            step(4, RebaseAction::Pick, Some("New")),
            missing,
            step(0, RebaseAction::Drop, None),
            step(1, RebaseAction::Squash, None),
            step(3, RebaseAction::Edit, None),
        ];
        let plan = Plan::new(commits.clone(), &steps);
        // The commits 3 and 6 are new.
        assert_eq!(subjects(&plan), "512436");
        let choices: Vec<_> = plan.steps().iter().map(|step| step.choice).collect();
        use Choice::{Drop, EditMessage, Keep, Squash, Stop};
        assert_eq!(choices, [EditMessage, Drop, Squash, Stop, Keep, Keep]);
        assert!(plan.is_changed());
    }

    #[test]
    fn the_first_commit_cannot_join_another_one() {
        use Choice::{Drop, Fixup, Keep, Squash};
        for (choices, has_problem) in [
            (&[Keep, Squash][..], false),
            (&[Squash, Keep], true),
            (&[Drop, Fixup, Keep], true),
            (&[Drop, Keep, Fixup], false),
            (&[Drop, Drop], false),
        ] {
            assert_eq!(
                plan(choices).problem().is_some(),
                has_problem,
                "{choices:?}"
            );
        }
        assert_eq!(
            plan(&[Drop, Fixup]).problem().as_deref(),
            Some("Fixup needs a commit above “2”")
        );
    }

    #[test]
    fn the_result_counts_the_remaining_commits() {
        use Choice::{Drop, EditMessage, Fixup, Keep, Squash, Stop};
        let plan = plan(&[Keep, Squash, Fixup, Drop, Stop, EditMessage]);
        assert_eq!((plan.result_count(), plan.stop_count()), (3, 1));
    }
}
