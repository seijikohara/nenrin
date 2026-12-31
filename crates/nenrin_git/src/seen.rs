//! The comparison of a repository with the state that the user saw.
//!
//! Another app, a terminal, and a second window can change the repository after the
//! window shows it. An operation then must not reach something that the user did not
//! see.

use crate::{
    Error, Head, Oid, Operation, PatchTarget, Repository,
    interruption::Interruption,
    short_name,
    snapshot::{Position, branch_ref},
    stash::stash_name,
};

/// The part of the position that must be the same as in the window.
#[derive(Clone, Copy, Debug)]
enum Seen<'a> {
    /// The branch. New commits stay after the operation, so they do not matter. If no
    /// branch is checked out, the commit must be the same.
    Branch(&'a Head),
    /// The branch and its latest commit. The operation would remove another commit
    /// from the branch.
    Commit(&'a Head),
    /// The branch and the name of its upstream.
    Upstream(&'a Head, Option<&'a str>),
}

impl Seen<'_> {
    const fn head(&self) -> &Head {
        let (Self::Branch(head) | Self::Commit(head) | Self::Upstream(head, _)) = self;
        head
    }
}

impl Operation {
    /// Returns the position that the user saw if the operation depends on it.
    fn seen(&self) -> Option<Seen<'_>> {
        match self {
            Self::Commit {
                amends: true, head, ..
            }
            | Self::RebaseCommits { head, .. }
            | Self::Reset { head, .. } => Some(Seen::Commit(head)),
            Self::Commit { head, .. }
            | Self::Merge { head, .. }
            | Self::Rebase { head, .. }
            | Self::CherryPick { head, .. }
            | Self::Revert { head, .. } => Some(Seen::Branch(head)),
            Self::Pull { head, upstream, .. } => Some(Seen::Upstream(head, upstream.as_deref())),
            _ => None,
        }
    }

    /// Returns whether the operation removes work that the user expects to get back with
    /// an undo.
    const fn relies_on_undo(&self) -> bool {
        matches!(
            self,
            Self::Discard {
                without_undo: false,
                ..
            } | Self::ApplyLines {
                target: PatchTarget::Discard,
                without_undo: false,
                ..
            } | Self::Reset {
                without_undo: false,
                ..
            }
        )
    }

    /// Compares the interrupted operation with the one that the user saw. The caller
    /// has changed nothing yet.
    pub(crate) fn check_step(&self, interruption: Option<&Interruption>) -> Result<(), Error> {
        let explanation = match (self, interruption) {
            (
                Self::Continue { step }
                | Self::Skip { step }
                | Self::Abort { step }
                | Self::Resolve { step, .. },
                now,
            ) if *step != now.map(Interruption::step_id) => {
                let explanation = match now {
                    Some(_) => "Git waits at another step now",
                    None => "No interrupted operation waits any more",
                };
                explanation.to_owned()
            }
            (_, Some(interruption)) if self.relies_on_undo() => format!(
                "The {} is not complete, so no undo would be possible",
                interruption.kind.label()
            ),
            _ => return Ok(()),
        };
        let subject = "the page Changes";
        Err(Difference {
            explanation,
            subject,
        }
        .into_error())
    }
}

/// How the repository differs from the window.
pub(crate) struct Difference {
    pub explanation: String,
    /// The part of the window that the user has to check.
    pub subject: &'static str,
}

impl Difference {
    /// Returns the error for an operation that has changed nothing yet.
    pub fn into_error(self) -> Error {
        self.with_result("Nothing changed")
    }

    /// `result` is what the operation has done until now.
    fn with_result(self, result: &str) -> Error {
        let Self {
            explanation,
            subject,
        } = self;
        Error::Outdated(format!(
            "{explanation}. {result}. Check {subject}, and try again"
        ))
    }
}

impl Repository {
    /// Compares the position with the one that the user saw. The caller holds the
    /// lock, and has changed no local branch and no file yet.
    pub(crate) fn check_seen(&self, operation: &Operation) -> Result<(), Error> {
        let Some(seen) = operation.seen() else {
            return Ok(());
        };
        match self.difference(seen)? {
            None => Ok(()),
            Some(difference) if operation.preparation().is_some() => Err(difference
                .with_result("The fetch is complete, but Nenrin added no commits to a branch")),
            Some(difference) => Err(difference.into_error()),
        }
    }

    /// Compares the position with the one that the user saw before an undo or a redo.
    /// `start` is the position that the step starts from, if the step moves it.
    pub(crate) fn check_position(
        &self,
        head: &Head,
        start: Option<&Position>,
    ) -> Result<(), Error> {
        if start.is_some() && start == Some(&self.head()?.into()) {
            return Ok(());
        }
        match self.difference(Seen::Commit(head))? {
            None => Ok(()),
            Some(difference) => Err(difference.into_error()),
        }
    }

    /// Returns the current name of a stash that the user saw, such as `stash@{1}`. The
    /// name changes if another app adds or deletes a stash.
    pub(crate) fn name_of_stash(&self, id: Oid) -> Result<String, Error> {
        let stashes = self.stashes()?;
        let stash = stashes.iter().find(|stash| stash.id == id);
        stash.map(|stash| stash_name(stash.index)).ok_or_else(|| {
            let difference = Difference {
                explanation: format!("The stash {} does not exist any more", id.short()),
                subject: "the stashes",
            };
            difference.into_error()
        })
    }

    fn difference(&self, seen: Seen<'_>) -> Result<Option<Difference>, Error> {
        let (head, expected) = (self.head()?, seen.head());
        if let (Some(name), Some(before)) = (head.branch(), expected.branch())
            && name == before
        {
            return Ok(match seen {
                Seen::Commit(_) if head != *expected => Some(Difference {
                    explanation: format!("The branch {name} changed after Nenrin read it"),
                    subject: "the commits",
                }),
                Seen::Upstream(_, upstream) if self.upstream_of(name)?.as_deref() != upstream => {
                    Some(Difference {
                        explanation: format!("The branch {name} has another upstream now"),
                        subject: "the upstream",
                    })
                }
                _ => None,
            });
        }
        Ok((head != *expected).then(|| Difference {
            explanation: format!(
                "The {} is checked out now, and not the {}",
                described(&head),
                described(expected)
            ),
            subject: "the current branch",
        }))
    }

    /// Returns the name of the upstream of a local branch for the user.
    fn upstream_of(&self, branch: &str) -> Result<Option<String>, Error> {
        let name = self
            .call(["for-each-ref", "--format=%(upstream)", &branch_ref(branch)])
            .text()?;
        let name = short_name(name.trim());
        Ok((!name.is_empty()).then(|| name.to_owned()))
    }
}

fn described(head: &Head) -> String {
    let kind = match head {
        Head::Branch { .. } => "branch",
        Head::Detached(_) => "commit",
    };
    format!("{kind} {}", head.label())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Control, DiffOptions, DiffTarget, MergeMode, PullMode, RebaseAction, RebaseStep, ResetMode,
        Side,
        testing::{TestRepository, abort, proceed, resolution, skip},
    };

    fn refusal(test: &TestRepository, operation: &Operation) -> String {
        let journal = test.repository().journal().unwrap();
        let result = test
            .repository()
            .perform(operation, &Control::default())
            .result;
        assert!(matches!(result, Err(Error::Outdated(_))), "{result:?}");
        assert_eq!(test.repository().journal().unwrap(), journal);
        result.unwrap_err().to_string()
    }

    #[test]
    fn steps_of_a_rebase_need_the_position_with_their_commits() {
        let test = TestRepository::new();
        let base = test.commit_file("a.txt", "1\n", "One");
        let id = test.commit_file("a.txt", "2\n", "Two");
        test.git(&["branch", "feature"]);
        let rebase = Operation::RebaseCommits {
            base: Some(base),
            steps: vec![RebaseStep {
                id,
                action: RebaseAction::Pick,
                message: Some("Second".to_owned()),
            }],
            head: test.repository().head().unwrap(),
        };
        test.git(&["switch", "feature"]);
        assert_eq!(
            refusal(&test, &rebase),
            "The branch feature is checked out now, and not the branch main. Nothing \
             changed. Check the current branch, and try again"
        );
        test.git(&["switch", "--detach"]);
        let position = format!("The commit {} is checked out now", id.short());
        assert!(refusal(&test, &rebase).starts_with(&position));

        test.git(&["switch", "main"]);
        let new = test.commit_file("b.txt", "b\n", "Three");
        assert_eq!(
            refusal(&test, &rebase),
            "The branch main changed after Nenrin read it. Nothing changed. Check the \
             commits, and try again"
        );
        assert_eq!(test.tip("main"), new);
    }

    #[test]
    fn a_new_commit_stops_only_the_operations_that_remove_commits() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "1\n", "One");
        test.git(&["branch", "feature"]);
        let head = test.repository().head().unwrap();
        let new = test.commit_file("a.txt", "2\n", "Two");
        test.write("a.txt", "3\n");
        test.git(&["add", "a.txt"]);
        let commit = |amends| Operation::Commit {
            message: "Three".to_owned(),
            amends,
            head: head.clone(),
        };
        let reset = Operation::Reset {
            target: first.to_string(),
            mode: ResetMode::Hard,
            head: head.clone(),
            without_undo: false,
        };
        for operation in [commit(true), reset] {
            let text = refusal(&test, &operation);
            assert!(text.starts_with("The branch main changed after"), "{text}");
        }
        assert_eq!(test.tip("main"), new);
        assert_eq!(test.read("a.txt").as_deref(), Some("3\n"));

        let repository = test.repository();
        repository
            .perform(&commit(false), &Control::default())
            .result
            .unwrap();
        assert_eq!(test.tip("main~1"), new);
    }

    #[test]
    fn a_new_commit_belongs_to_the_branch_in_the_window() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "1\n", "One");
        test.git(&["switch", "--create", "feature"]);
        let id = test.commit_file("b.txt", "b\n", "Two");
        test.git(&["switch", "main"]);
        let head = || test.repository().head().unwrap();
        let operations = [
            Operation::Merge {
                source: "feature".to_owned(),
                mode: MergeMode::Automatic,
                head: head(),
            },
            Operation::Rebase {
                onto: "feature".to_owned(),
                head: head(),
            },
            Operation::CherryPick {
                ids: vec![id],
                head: head(),
            },
            Operation::Revert {
                ids: vec![id],
                head: head(),
            },
        ];
        // Both branches have the same commit, so only the name differs.
        test.git(&["switch", "--create", "other"]);
        for operation in &operations {
            let text = refusal(&test, operation);
            assert!(
                text.starts_with("The branch other is checked out"),
                "{text}"
            );
        }
        assert_eq!(test.tip("other"), test.tip("main"));
    }

    #[test]
    fn a_detached_position_is_a_commit() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "1\n", "One");
        test.commit_file("a.txt", "2\n", "Two");
        test.git(&["switch", "--detach"]);
        let commit = Operation::Commit {
            message: "Three".to_owned(),
            amends: false,
            head: test.repository().head().unwrap(),
        };
        test.git(&["switch", "--detach", "main~1"]);
        let position = format!("The commit {} is checked out now", first.short());
        assert!(refusal(&test, &commit).starts_with(&position));
    }

    /// Creates the branches `one` and `two` with two commits each. All of them have a
    /// conflict with `main`.
    fn conflicting_branches() -> TestRepository {
        let test = TestRepository::new();
        test.write("b.txt", "b\n");
        test.commit_file("a.txt", "start\n", "Start");
        for name in ["one", "two"] {
            test.git(&["switch", "--create", name, "main"]);
            for number in 1..=2 {
                test.commit_file("a.txt", &format!("{name} {number}\n"), name);
            }
        }
        test.git(&["switch", "main"]);
        test.commit_file("a.txt", "main\n", "Main");
        test
    }

    /// Runs a command of another app that stops with a conflict.
    fn stop(test: &TestRepository, arguments: &[&str]) {
        test.repository().call(arguments).output().unwrap_err();
    }

    #[test]
    fn a_step_belongs_to_the_operation_in_the_window() {
        let test = conflicting_branches();
        let repository = test.repository();
        let steps = || [proceed, skip, abort].map(|step| step(repository));
        stop(&test, &["merge", "one"]);
        let merge = steps();
        test.git(&["merge", "--abort"]);
        for step in &merge {
            assert_eq!(
                refusal(&test, step),
                "No interrupted operation waits any more. Nothing changed. Check the page \
                 Changes, and try again"
            );
        }
        // The kind and the first commit are the same, but the other branch is different.
        stop(&test, &["merge", "two"]);
        test.write("a.txt", "resolved\n");
        for step in &merge {
            assert_eq!(
                refusal(&test, step),
                "Git waits at another step now. Nothing changed. Check the page Changes, and \
                 try again"
            );
        }
        assert_eq!(test.read("a.txt").as_deref(), Some("resolved\n"));
        let result = repository.perform(&abort(repository), &Control::default());
        result.result.unwrap();

        for backend in ["--merge", "--apply"] {
            test.git(&["switch", "one"]);
            stop(&test, &["rebase", backend, "main"]);
            let first = steps();
            stop(&test, &["rebase", "--skip"]);
            for step in &first {
                refusal(&test, step);
            }
            assert_ne!(steps(), first, "{backend}");
            test.git(&["rebase", "--abort"]);
        }
    }

    #[test]
    fn a_version_belongs_to_the_conflict_in_the_window() {
        let test = conflicting_branches();
        let repository = test.repository();
        let resolutions = || {
            [Side::Ours, Side::Theirs, Side::Edited]
                .map(|side| resolution(repository, &["a.txt"], side))
        };
        stop(&test, &["merge", "one"]);
        let seen = resolutions();
        test.git(&["merge", "--abort"]);
        stop(&test, &["merge", "two"]);
        test.write("a.txt", "resolved\n");
        for operation in &seen {
            let text = refusal(&test, operation);
            assert!(text.starts_with("Git waits at another step now"), "{text}");
        }
        assert_eq!(test.read("a.txt").as_deref(), Some("resolved\n"));
        let [_, theirs, _] = resolutions();
        let result = repository.perform(&theirs, &Control::default()).result;
        result.unwrap();
        assert_eq!(test.read("a.txt").as_deref(), Some("two 2\n"));
    }

    #[test]
    fn a_patch_from_another_email_is_another_step() {
        let test = conflicting_branches();
        let repository = test.repository();
        let [first, second] = ["one", "two"].map(|name| {
            let folder = test.beside(name);
            let (folder, range) = (folder.to_string_lossy(), format!("{name}~1..{name}"));
            let patch = test.git(&["format-patch", "--output-directory", &folder, &range]);
            stop(&test, &["am", patch.trim()]);
            let step = abort(repository);
            test.git(&["am", "--abort"]);
            step
        });
        assert_ne!(first, second);
    }

    #[test]
    fn work_without_an_undo_needs_the_agreement_of_the_user() {
        let test = conflicting_branches();
        let repository = test.repository();
        let run = |operation: &Operation| repository.perform(operation, &Control::default());
        let discard = |without_undo| Operation::Discard {
            paths: vec!["b.txt".into(), "new.txt".into()],
            without_undo,
        };
        let lines = |target, without_undo| {
            let path = "b.txt".into();
            let file = repository
                .diff(&DiffTarget::Unstaged { path }, DiffOptions::default())
                .unwrap();
            Operation::ApplyLines {
                target,
                path: "b.txt".into(),
                lines: [(0, 0), (0, 1)].into(),
                fingerprint: file.fingerprint,
                without_undo,
            }
        };
        let reset = |without_undo| Operation::Reset {
            target: "HEAD".to_owned(),
            mode: ResetMode::Hard,
            head: repository.head().unwrap(),
            without_undo,
        };
        stop(&test, &["merge", "one"]);
        test.write("b.txt", "work\n");
        test.write("new.txt", "work\n");
        for operation in [
            discard(false),
            lines(PatchTarget::Discard, false),
            reset(false),
        ] {
            assert_eq!(
                refusal(&test, &operation),
                "The merge is not complete, so no undo would be possible. Nothing changed. \
                 Check the page Changes, and try again"
            );
        }
        assert_eq!(test.read("b.txt").as_deref(), Some("work\n"));
        assert_eq!(test.read("new.txt").as_deref(), Some("work\n"));

        for operation in [
            lines(PatchTarget::Discard, true),
            discard(true),
            reset(true),
        ] {
            let execution = run(&operation);
            assert!(execution.result.is_ok(), "{execution:?}");
            assert_eq!(execution.entry, None);
        }
        assert_eq!(test.read("b.txt").as_deref(), Some("b\n"));
        assert_eq!(test.read("new.txt"), None);
        assert!(repository.interruption().unwrap().is_none());

        // The merge can end while the user reads the question.
        test.write("new.txt", "work\n");
        assert!(run(&discard(true)).entry.is_some());
    }

    #[test]
    fn staged_lines_need_no_agreement() {
        let test = conflicting_branches();
        let repository = test.repository();
        stop(&test, &["merge", "one"]);
        test.write("b.txt", "work\n");
        for target in [PatchTarget::Stage, PatchTarget::Unstage] {
            let path = "b.txt".into();
            let source = if target == PatchTarget::Stage {
                DiffTarget::Unstaged { path }
            } else {
                let old_path = None;
                DiffTarget::Staged { path, old_path }
            };
            let file = repository.diff(&source, DiffOptions::default()).unwrap();
            let operation = Operation::ApplyLines {
                target,
                path: "b.txt".into(),
                lines: [(0, 0), (0, 1)].into(),
                fingerprint: file.fingerprint,
                without_undo: false,
            };
            let result = repository.perform(&operation, &Control::default()).result;
            result.unwrap();
        }
        assert_eq!(test.read("b.txt").as_deref(), Some("work\n"));
    }

    #[test]
    fn a_stash_keeps_its_commit_after_a_change_of_its_position() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "1\n", "One");
        let save = |content: &str| {
            test.write("a.txt", content);
            test.git(&["stash", "push"]);
            test.tip("stash@{0}")
        };
        let (first, second) = (save("2\n"), save("3\n"));
        let repository = test.repository();
        let drop = Operation::DropStash { id: first };
        let entry = repository.perform(&drop, &Control::default()).entry;
        assert_eq!(entry.unwrap().commands, ["git stash drop stash@{1}"]);

        let text = refusal(&test, &drop);
        assert_eq!(
            text,
            format!(
                "The stash {} does not exist any more. Nothing changed. Check the stashes, \
                 and try again",
                first.short()
            )
        );
        for drops in [true, false] {
            refusal(&test, &Operation::ApplyStash { id: first, drops });
        }
        assert_eq!(test.tip("stash@{0}"), second);
        assert_eq!(test.read("a.txt").as_deref(), Some("1\n"));
    }

    #[test]
    fn a_pull_needs_the_branch_and_its_upstream() {
        let test = TestRepository::new();
        let tip = test.commit_file("a.txt", "1\n", "One");
        test.add_origin();
        test.git(&["push", "origin", "main:next"]);
        let pull = |upstream: &str| Operation::Pull {
            mode: PullMode::FastForward,
            head: Head::Branch {
                name: "main".to_owned(),
                tip: Some(tip),
            },
            upstream: Some(upstream.to_owned()),
        };
        test.git(&["branch", "--set-upstream-to=origin/next"]);
        assert_eq!(
            refusal(&test, &pull("origin/main")),
            "The branch main has another upstream now. The fetch is complete, but \
             Nenrin added no commits to a branch. Check the upstream, and try again"
        );
        let repository = test.repository();
        repository
            .perform(&pull("origin/next"), &Control::default())
            .result
            .unwrap();

        test.git(&["switch", "--create", "other"]);
        let text = refusal(&test, &pull("origin/next"));
        assert!(
            text.starts_with("The branch other is checked out"),
            "{text}"
        );
        assert!(text.contains("The fetch is complete"), "{text}");
    }
}
