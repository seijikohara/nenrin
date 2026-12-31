//! The difference between the states before and after an operation.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    Error, Oid, Repository,
    snapshot::{
        FileFootprint, Footprint, IndexState, Position, Setting, Snapshot, StashFootprint,
        StashRecord, TemporaryIndex, branch_ref,
    },
};

/// The message of a stash that Git creates if the changes that it put aside
/// conflict afterwards.
pub(crate) const AUTOSTASH_MESSAGE: &str = "autostash";

/// A value before and after an operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Transition<T> {
    pub before: T,
    pub after: T,
}

impl<T: PartialEq> Transition<T> {
    /// Returns `None` if both values are equal.
    fn between(before: T, after: T) -> Option<Self> {
        (before != after).then_some(Self { before, after })
    }
}

impl<T> Transition<T> {
    fn reversed(self) -> Self {
        Self {
            before: self.after,
            after: self.before,
        }
    }
}

/// The parts of a repository that an operation changed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Change {
    /// The position. Both values are equal if the operation did not move it, but
    /// the other changes are valid only at this position.
    pub head: Option<Transition<Position>>,
    /// The branches and the tags by their full names.
    pub refs: BTreeMap<String, Transition<Option<Oid>>>,
    /// The settings of the created and the deleted branches.
    pub settings: BTreeMap<String, Vec<Setting>>,
    pub renamed_branch: Option<Rename>,
    pub stashes: Option<Transition<Vec<StashRecord>>>,
    pub index: Option<Transition<IndexState>>,
    /// The trees with the content of the files.
    pub files: Option<Transition<Oid>>,
}

/// A new name of a branch.
///
/// The change is not a part of [`Change::refs`]. Other working trees can have
/// checked out the branch, and only `git branch --move` changes them, too.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Rename {
    pub names: Transition<String>,
    /// The latest commit. A branch in a new repository has none.
    pub tip: Option<Oid>,
}

impl Rename {
    /// Returns `None` if the branch does not have the second name afterwards.
    pub fn between(
        before: &Snapshot,
        after: &Snapshot,
        (from, to): &(String, String),
    ) -> Option<Self> {
        let is_renamed = before.has_branch(from) && !after.has_branch(from) && after.has_branch(to);
        is_renamed.then(|| Self {
            names: Transition {
                before: from.clone(),
                after: to.clone(),
            },
            tip: after.refs.get(&branch_ref(to)).copied(),
        })
    }
}

impl Change {
    pub fn is_empty(&self) -> bool {
        self.head
            .as_ref()
            .is_none_or(|head| head.before == head.after)
            && self.refs.is_empty()
            && self.renamed_branch.is_none()
            && self.stashes.is_none()
            && self.index.is_none()
            && self.files.is_none()
    }

    /// Returns the change that leads back.
    pub fn reversed(self) -> Self {
        Self {
            head: self.head.map(Transition::reversed),
            refs: self
                .refs
                .into_iter()
                .map(|(name, ids)| (name, ids.reversed()))
                .collect(),
            settings: self.settings,
            renamed_branch: self.renamed_branch.map(|rename| Rename {
                names: rename.names.reversed(),
                tip: rename.tip,
            }),
            stashes: self.stashes.map(Transition::reversed),
            index: self.index.map(Transition::reversed),
            files: self.files.map(Transition::reversed),
        }
    }

    /// Returns the objects that both states need. Git keeps the objects that these
    /// objects refer to.
    pub fn objects(&self) -> BTreeSet<Oid> {
        let mut objects = BTreeSet::new();
        if let Some(head) = &self.head {
            objects.extend([head.before.commit, head.after.commit].iter().flatten());
        }
        for ids in self.refs.values() {
            objects.extend([ids.before, ids.after].iter().flatten());
        }
        if let Some(stashes) = &self.stashes {
            let records = stashes.before.iter().chain(&stashes.after);
            objects.extend(records.map(|record| record.id));
        }
        if let Some(index) = &self.index {
            objects.extend([index.before.tree, index.after.tree]);
        }
        if let Some(files) = &self.files {
            objects.extend([files.before, files.after]);
        }
        objects
    }
}

impl Repository {
    /// Compares two snapshots, but only the parts in the footprint.
    pub(crate) fn change(
        &self,
        before: Snapshot,
        after: Snapshot,
        footprint: &Footprint,
    ) -> Result<Change, Error> {
        let files = match (&before.files, &after.files) {
            (Some(tree), Some(_)) => Transition::between(
                *tree,
                self.files_without_other_changes(&before, &after, &footprint.files)?,
            ),
            _ => None,
        };
        let mut names = footprint.refs.clone();
        if footprint.files.has_index() {
            // The operations that change the index also move the current branch.
            names.extend(before.head.branch_ref());
        }
        let refs: BTreeMap<_, _> = names
            .into_iter()
            .filter_map(|name| {
                let ids = Transition::between(
                    before.refs.get(&name).copied(),
                    after.refs.get(&name).copied(),
                )?;
                Some((name, ids))
            })
            .collect();
        let settings = refs
            .iter()
            .filter_map(|(name, ids)| {
                let branch = name.strip_prefix("refs/heads/")?;
                let settings = match (ids.before, ids.after) {
                    (Some(_), None) => &before.settings,
                    (None, Some(_)) => &after.settings,
                    _ => return None,
                };
                Some((branch.to_owned(), settings.get(branch)?.clone()))
            })
            .collect();
        let stashes = stashes_after(&before.stashes, after.stashes, footprint.stashes);
        Ok(Change {
            head: footprint.files.has_index().then_some(Transition {
                before: before.head,
                after: after.head,
            }),
            refs,
            settings,
            renamed_branch: None,
            stashes: Transition::between(before.stashes, stashes),
            index: match (before.index, after.index) {
                (Some(before), Some(after)) => Transition::between(before, after),
                _ => None,
            },
            files,
        })
    }

    /// Returns the tree with the files after an operation, but with the earlier
    /// version of the files that the user saved during the operation.
    ///
    /// A checkout changes a file together with its entry in the index, or it
    /// returns the file to the version in the index. All other changes come from
    /// the user. An undo must not remove them.
    fn files_without_other_changes(
        &self,
        before: &Snapshot,
        after: &Snapshot,
        footprint: &FileFootprint,
    ) -> Result<Oid, Error> {
        let (Some(files_before), Some(files_after)) = (before.files, after.files) else {
            unreachable!("both snapshots contain the files");
        };
        let (FileFootprint::Checkout, Some(index_before), Some(index_after)) =
            (footprint, &before.index, &after.index)
        else {
            return Ok(files_after);
        };
        let in_index = self.index_changes(index_before, index_after)?;
        let unstaged = self.changes_between(index_after.tree, files_after)?;
        let mut changes = self.changes_between(files_before, files_after)?;
        changes.retain(|path, _| !in_index.contains_key(path) && unstaged.contains_key(path));
        if changes.is_empty() {
            return Ok(files_after);
        }
        let index = TemporaryIndex::from_tree(self, files_after)?;
        let entries = changes
            .into_iter()
            .map(|(path, (before, _))| (path, Vec::from_iter(before)))
            .collect();
        index.set_entries(&entries, files_after)?;
        index.write_tree()
    }
}

/// Returns the stashes after an operation without the changes of other programs.
/// All working trees of a repository share the list.
fn stashes_after(
    before: &[StashRecord],
    after: Vec<StashRecord>,
    footprint: StashFootprint,
) -> Vec<StashRecord> {
    if footprint == StashFootprint::Any {
        return after;
    }
    let is_autostash =
        |record: &StashRecord| record.message == AUTOSTASH_MESSAGE && !before.contains(record);
    after
        .into_iter()
        .filter(is_autostash)
        .chain(before.iter().cloned())
        .collect()
}
