//! The stashes that an operation creates or deletes.

use std::{collections::BTreeSet, path::PathBuf};

use serde::{Deserialize, Serialize};

use super::Running;
use crate::{
    Error, Oid, Operation, Repository,
    change::AUTOSTASH_MESSAGE,
    snapshot::{Snapshot, StashRecord, parse_paths},
};

/// What an operation does with the list of stashes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) enum StashChange {
    None,
    /// The operation adds the uncommitted changes and the given untracked files.
    Creation(BTreeSet<PathBuf>),
    Deletion(Oid),
    /// Git adds the changes that it put aside if they conflict afterwards.
    Autostash,
}

impl StashChange {
    /// Returns the untracked files that the operation puts into a new stash.
    pub fn untracked(&self) -> &BTreeSet<PathBuf> {
        static NONE: BTreeSet<PathBuf> = BTreeSet::new();
        match self {
            Self::Creation(untracked) => untracked,
            _ => &NONE,
        }
    }
}

impl Repository {
    /// Describes the stashes that an operation changes. `before` is the state before the
    /// complete operation.
    pub(super) fn stash_change(
        &self,
        operation: &Operation,
        before: &Snapshot,
    ) -> Result<StashChange, Error> {
        Ok(match operation {
            Operation::SaveStash {
                includes_untracked, ..
            } => StashChange::Creation(match before.files.filter(|_| *includes_untracked) {
                Some(files) => {
                    let untracked = parse_paths(&self.untracked_files()?);
                    let known = self.paths_in_tree(&files.to_string())?;
                    untracked.intersection(&known).cloned().collect()
                }
                None => BTreeSet::new(),
            }),
            Operation::ApplyStash { id, drops: true } | Operation::DropStash { id } => {
                StashChange::Deletion(*id)
            }
            Operation::ApplyStash { .. } => StashChange::None,
            _ if operation.can_wait() => StashChange::Autostash,
            _ => StashChange::None,
        })
    }

    /// Replaces the stashes by the ones that the operation left. The user can have added
    /// and deleted others.
    pub(super) fn remove_later_stashes(
        &self,
        running: &Running,
        after: &mut Snapshot,
    ) -> Result<(), Error> {
        let before = &running.attempt.before;
        let contains = |records: &[StashRecord], id| records.iter().any(|record| record.id == id);
        let new = after.stashes.iter().rev();
        // A later stash can have the same content.
        let mut created = None;
        for stash in new.filter(|stash| !contains(&before.stashes, stash.id)) {
            if self.is_created_stash(running, stash)? {
                created = Some(stash.clone());
                break;
            }
        }
        let is_deleted =
            |id| matches!(&running.stashes, StashChange::Deletion(other) if *other == id);
        let known = before.stashes.iter();
        let known =
            known.filter(|stash| !is_deleted(stash.id) || contains(&after.stashes, stash.id));
        after.stashes = created.into_iter().chain(known.cloned()).collect();
        Ok(())
    }

    /// Returns whether a new stash contains the changes that the operation puts into one.
    fn is_created_stash(&self, running: &Running, stash: &StashRecord) -> Result<bool, Error> {
        if let Some(id) = running.autostash {
            return Ok(id == stash.id);
        }
        let is_possible = match &running.stashes {
            StashChange::Creation(_) => true,
            // A later step knows the commit with the changes.
            StashChange::Autostash => {
                running.step_of.is_none() && stash.message == AUTOSTASH_MESSAGE
            }
            StashChange::Deletion(_) | StashChange::None => false,
        };
        let before = &running.attempt.before;
        Ok(is_possible && self.contains_changes(stash.id, before, running.stashes.untracked())?)
    }
}
