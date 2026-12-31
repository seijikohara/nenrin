//! The branches and the tags that an operation creates, deletes, or moves.

use serde::{Deserialize, Serialize};

use super::Running;
use crate::{
    Error, Oid, Operation, Repository,
    change::{Rename, Transition},
    plan::Plan,
    snapshot::{Snapshot, branch_ref},
};

/// The text that a rebase adds to the reflog of the other branches that it moves.
const MOVED_BY_REBASE: &str = "rewritten during rebase";

/// What an operation does with the branches and the tags in its footprint.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) enum NameChange {
    /// The operation changes only the current branch.
    None,
    Deletion,
    /// The new name means `target`. A tag with a message means it indirectly.
    Creation {
        target: Oid,
        message: Option<String>,
    },
    /// A rebase moves the branches in the middle of the commits.
    Rebase,
}

impl Repository {
    /// Describes the branches and the tags that an operation changes.
    pub(super) fn name_change(
        &self,
        operation: &Operation,
        plan: &Plan,
        is_rebase: bool,
    ) -> Result<NameChange, Error> {
        let creation = |target: Option<Oid>, message: Option<String>| match target {
            Some(target) => NameChange::Creation { target, message },
            // Git explains an unknown name when the operation runs.
            None => NameChange::None,
        };
        Ok(match operation {
            Operation::DeleteBranches { .. } | Operation::DeleteTag { .. } => NameChange::Deletion,
            Operation::CreateTag {
                target, message, ..
            } => {
                let target = match self.resolve(target) {
                    Err(Error::Command { .. }) => None,
                    target => Some(target?),
                };
                let message = Some(message.clone()).filter(|text| !text.trim().is_empty());
                creation(target, message)
            }
            Operation::CreateBranch { .. } | Operation::SwitchBranch { .. } => {
                creation(plan.sources.first().copied(), None)
            }
            Operation::Rebase { .. } | Operation::Pull { .. } => NameChange::Rebase,
            _ if is_rebase => NameChange::Rebase,
            _ => NameChange::None,
        })
    }

    /// Replaces the branches and the tags with another value than the result of the
    /// operation. An undo then refuses to change them, or it leaves them alone.
    ///
    /// The function does not check the branch that was the current one before the operation.
    pub(super) fn remove_later_names(
        &self,
        running: &Running,
        after: &mut Snapshot,
    ) -> Result<(), Error> {
        let before = &running.attempt.before;
        let original = before.head.branch_ref();
        for name in &running.attempt.footprint.refs {
            let current = after.refs.get(name).copied();
            let earlier = before.refs.get(name).copied();
            if current == earlier || original.as_ref() == Some(name) {
                continue;
            }
            let result = match (&running.names, current) {
                (NameChange::Deletion, _) => None,
                (NameChange::Creation { target, message }, Some(id)) if earlier.is_none() => {
                    if self.is_created(name, id, *target, message.as_deref())? {
                        continue;
                    }
                    Some(*target)
                }
                (NameChange::Rebase, Some(id)) => {
                    if self.is_moved_by_rebase(name, id, after.head.commit)? {
                        continue;
                    }
                    // The rebase could have moved the branch before the user did.
                    None
                }
                _ => earlier,
            };
            match result {
                Some(id) => after.refs.insert(name.clone(), id),
                None => after.refs.remove(name),
            };
        }
        Ok(())
    }

    /// Returns whether a new branch or tag has the content that the operation gives it.
    fn is_created(
        &self,
        name: &str,
        id: Oid,
        target: Oid,
        message: Option<&str>,
    ) -> Result<bool, Error> {
        let Some(message) = message else {
            return Ok(id == target);
        };
        const FORMAT: &str = "--format=%(object)%00%(contents:subject) %(contents:body)";
        let text = self.call(["for-each-ref", FORMAT, name]).text()?;
        let parts = text.split_once('\0');
        Ok(parts.is_some_and(|(object, text)| {
            object == target.to_string() && has_same_words(text, message)
        }))
    }

    /// Returns whether a rebase moved a branch to one of the commits before `tip`.
    fn is_moved_by_rebase(&self, name: &str, id: Oid, tip: Option<Oid>) -> Result<bool, Error> {
        let Some(tip) = tip else {
            return Ok(false);
        };
        let call = self.call(["log", "--walk-reflogs", "--max-count=1", "--format=%gs"]);
        if call.args([name]).text()? != MOVED_BY_REBASE {
            return Ok(false);
        }
        let ancestor = self.call(["merge-base", "--is-ancestor"]);
        let ancestor = ancestor.args([id.to_string(), tip.to_string()]);
        Ok(ancestor.text_if_found()?.is_some())
    }
}

impl Running {
    /// Returns the new name that the operation gave to a branch.
    ///
    /// The result contains the tip before the operation. An undo then refuses to change a
    /// branch with later commits, and also a branch that got its old name again.
    pub(super) fn renamed_branch(&self, after: &Snapshot) -> Option<Rename> {
        let (from, to) = self.rename.as_ref()?;
        let before = &self.attempt.before;
        let is_renamed = before.has_branch(from) && !before.has_branch(to) && after.has_branch(to);
        is_renamed.then(|| Rename {
            names: Transition {
                before: from.clone(),
                after: to.clone(),
            },
            tip: before.refs.get(&branch_ref(from)).copied(),
        })
    }
}

/// Compares two texts. Git can replace line breaks and several spaces.
fn has_same_words(left: &str, right: &str) -> bool {
    left.split_whitespace().eq(right.split_whitespace())
}
