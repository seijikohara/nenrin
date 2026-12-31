//! The difference between the states before and after an operation.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{
    Error, Oid, Repository,
    disk::{has_same_content, lowercase},
    snapshot::{
        FileChange, FileFootprint, Footprint, IndexState, Position, Setting, Snapshot,
        StashFootprint, StashRecord, TemporaryIndex, branch_ref,
    },
};

/// The message of a stash that Git creates if the changes that it put aside
/// conflict afterwards.
pub(crate) const AUTOSTASH_MESSAGE: &str = "autostash";

/// The text that a rebase adds to the reflog of the other branches that it moves.
const MOVED_BY_REBASE: &str = "rewritten during rebase";

/// What the journal knows about the files that exist only after an operation.
pub(crate) struct NewFiles {
    /// The paths without a file directly before the operation. The operation can create a file
    /// at each path.
    created: BTreeSet<PathBuf>,
    /// The names of the untracked files and folders before the operation in lowercase.
    untracked: Option<BTreeSet<String>>,
}

impl NewFiles {
    pub fn new(created: &[PathBuf], untracked_names: Option<&[PathBuf]>) -> Self {
        let names = |paths: &[PathBuf]| paths.iter().map(|path| lowercase(path)).collect();
        Self {
            created: created.iter().cloned().collect(),
            untracked: untracked_names.map(names),
        }
    }

    /// Returns whether a new file can have existed before the operation, although Git did not
    /// track it. An undo must not delete such a file.
    fn can_be_older(&self, path: &Path) -> bool {
        if self.created.contains(path) {
            return false;
        }
        // On most Macs, `README` and `Readme` are the same file.
        self.untracked.as_ref().is_none_or(|names| {
            let mut folders = path.ancestors();
            folders.any(|folder| names.contains(&lowercase(folder)))
        })
    }
}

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
    /// Compares two snapshots, but only the parts in the footprint. `autostash` is the commit
    /// with the changes that the operation put aside. The files in the change do not contain
    /// the new ones that can be older than the operation. The index contains them.
    ///
    /// The change also leaves out the files that the user saved during the operation. Only the
    /// new stash can contain their earlier versions, so the change then leaves out the stash.
    pub(crate) fn change(
        &self,
        before: Snapshot,
        after: Snapshot,
        footprint: &Footprint,
        autostash: Option<Oid>,
        new_files: &NewFiles,
    ) -> Result<Change, Error> {
        let (files, has_saved_files) = match (&before.files, &after.files) {
            (Some(tree), Some(_)) => {
                let (files, has_saved_files) =
                    self.files_without_other_changes(&before, &after, &footprint.files, new_files)?;
                (Transition::between(*tree, files), has_saved_files)
            }
            _ => (None, false),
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
        let stashes = match footprint.stashes {
            StashFootprint::None => before.stashes.clone(),
            StashFootprint::OnlyAutostash | StashFootprint::New { .. } if has_saved_files => {
                before.stashes.clone()
            }
            StashFootprint::OnlyAutostash => {
                stashes_after(&before.stashes, after.stashes, autostash)
            }
            StashFootprint::New { includes_untracked } => {
                let new = self.new_stash(&before, &after, includes_untracked)?;
                stashes_after(&before.stashes, after.stashes, new)
            }
            StashFootprint::Deleted(id) => {
                let stays = after.stashes.iter().any(|stash| stash.id == id);
                let stashes = before.stashes.iter().cloned();
                stashes.filter(|stash| stays || stash.id != id).collect()
            }
            StashFootprint::Any => after.stashes,
        };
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

    /// Finds the stash with the changes that a complete operation put aside. Git adds the
    /// stash if the changes conflict afterwards.
    ///
    /// Other operations add stashes with the same message. Only the content of the stash
    /// shows that the operation created it.
    pub(crate) fn new_autostash(
        &self,
        before: &Snapshot,
        after: &Snapshot,
    ) -> Result<Option<Oid>, Error> {
        for stash in &after.stashes {
            if stash.message == AUTOSTASH_MESSAGE
                && !before.stashes.contains(stash)
                && self.contains_changes(stash.id, before, false)?
            {
                return Ok(Some(stash.id));
            }
        }
        Ok(None)
    }

    /// Finds the stash that an operation added for the uncommitted changes. The result is
    /// `None` if nothing shows which stash it is. An undo then deletes no stash.
    fn new_stash(
        &self,
        before: &Snapshot,
        after: &Snapshot,
        includes_untracked: bool,
    ) -> Result<Option<Oid>, Error> {
        let mut new = None;
        for stash in &after.stashes {
            if !before.stashes.iter().any(|other| other.id == stash.id)
                && self.contains_changes(stash.id, before, includes_untracked)?
                && new.replace(stash.id).is_some()
            {
                return Ok(None);
            }
        }
        Ok(new)
    }

    /// Returns the branches in the middle of a rebase to their values from before, unless
    /// the rebase moved them. The user can move them while the rebase waits.
    ///
    /// The current branch is not one of them. The other branches stay where they are if Git
    /// keeps no reflog for them.
    pub(crate) fn keep_other_moves(
        &self,
        before: &Snapshot,
        after: &mut Snapshot,
        footprint: &Footprint,
    ) -> Result<(), Error> {
        let current = before.head.branch_ref();
        for name in footprint
            .refs
            .iter()
            .filter(|name| Some(*name) != current.as_ref())
        {
            let ids = (
                before.refs.get(name).copied(),
                after.refs.get(name).copied(),
            );
            if ids.0 == ids.1 {
                continue;
            }
            if let (Some(old), Some(new)) = ids
                && self.is_moved_by_rebase(name, old, new, after.head.commit)?
            {
                continue;
            }
            match ids.0 {
                Some(old) => after.refs.insert(name.clone(), old),
                None => after.refs.remove(name),
            };
        }
        Ok(())
    }

    /// Returns whether a rebase moved a branch from the commit `old` to `new`, which is one
    /// of the commits before `tip`.
    fn is_moved_by_rebase(
        &self,
        name: &str,
        old: Oid,
        new: Oid,
        tip: Option<Oid>,
    ) -> Result<bool, Error> {
        let Some(tip) = tip else {
            return Ok(false);
        };
        let call = self.call(["log", "--walk-reflogs", "--max-count=1", "--format=%gs"]);
        if call.args([name]).text()? != MOVED_BY_REBASE {
            return Ok(false);
        }
        let previous = self.call(["rev-parse", "--quiet", "--verify"]);
        let previous = previous.args([format!("{name}@{{1}}")]).text_if_found()?;
        if previous != Some(old.to_string()) {
            return Ok(false);
        }
        let ancestor = self.call(["merge-base", "--is-ancestor"]);
        let ancestor = ancestor.args([new.to_string(), tip.to_string()]);
        Ok(ancestor.text_if_found()?.is_some())
    }

    /// Replaces the files that the user saved while Git applied a stash by their earlier
    /// versions in the snapshot. The stash does not contain the files, so an undo keeps them.
    ///
    /// Git follows a renamed file, and then changes a file that the stash does not contain. The
    /// snapshot keeps all changes in the case of a rename. Git looks for renames only in the
    /// stash and in the index, so an untracked file with the earlier name does not matter.
    pub(crate) fn leave_out_saved_files(
        &self,
        stash: Oid,
        before: &Snapshot,
        after: &mut Snapshot,
    ) -> Result<(), Error> {
        let (Some(index), Some(old), Some(new)) = (&before.index, before.files, after.files) else {
            return Ok(());
        };
        let start = self.resolve(&format!("{stash}^1"))?;
        let mut own = self.paths_if_exists(&format!("{stash}^3"))?;
        own.extend(self.changes_between(start, stash)?.into_keys());
        // On most Macs, `README` and `Readme` are the same file.
        let own: BTreeSet<_> = own.iter().map(|path| lowercase(path)).collect();
        let mut saved = self.changes_between(old, new)?;
        saved.retain(|path, (_, after)| after.is_some() && !own.contains(&lowercase(path)));
        saved.retain(|_, (before, _)| before.is_some());
        let has_renames = |tree: Oid| {
            let call = self.call(["diff-tree", "-r", "-M", "-l0", "--diff-filter=R"]);
            let call = call.args([start, tree].map(|id| id.to_string()));
            Ok::<_, Error>(!call.output()?.is_empty())
        };
        if !saved.is_empty() && !has_renames(stash)? && !has_renames(index.tree)? {
            after.files = Some(self.replace_files(new, saved)?);
        }
        Ok(())
    }

    /// Returns the tree with the files after an operation, but with the earlier
    /// version of the files that the user saved during the operation. The tree also leaves
    /// out the new files that can be older than the operation.
    ///
    /// A checkout changes a file together with its entry in the index, or it
    /// returns the file to the version in the index. All other changes come from
    /// the user. An undo must not remove them. The result also shows whether the user saved a
    /// file.
    fn files_without_other_changes(
        &self,
        before: &Snapshot,
        after: &Snapshot,
        footprint: &FileFootprint,
        new_files: &NewFiles,
    ) -> Result<(Oid, bool), Error> {
        let (Some(files_before), Some(files_after)) = (before.files, after.files) else {
            unreachable!("both snapshots contain the files");
        };
        let (Some(index_before), Some(index_after)) = (&before.index, &after.index) else {
            // The operation changes only the files in its arguments.
            return Ok((files_after, false));
        };
        let mut changes = self.changes_between(files_before, files_after)?;
        let mut saved = BTreeMap::new();
        if *footprint == FileFootprint::Checkout {
            let in_index = self.index_changes(index_before, index_after)?;
            saved = self.changes_between(index_after.tree, files_after)?;
            saved.retain(|path, _| changes.contains_key(path) && !in_index.contains_key(path));
            self.leave_out_files_from_git(index_after.tree, &mut saved)?;
        }
        changes.retain(|path, (before, _)| {
            before.is_none() && new_files.can_be_older(path) || saved.contains_key(path)
        });
        let files = self.replace_files(files_after, changes)?;
        Ok((files, !saved.is_empty()))
    }

    /// Removes the files that have the content from a checkout of `tree`. `changes` contains the
    /// differences between the tree and the files on the disk, as Git would add them.
    ///
    /// Git reports a file as changed directly after a checkout if the commit contains another
    /// form than the one that Git would add. An example is a large file without a pointer of
    /// Git LFS. A file stays in the list if Git cannot write it again.
    pub(crate) fn leave_out_files_from_git(
        &self,
        tree: Oid,
        changes: &mut BTreeMap<PathBuf, FileChange>,
    ) -> Result<(), Error> {
        let has_equal_mode = |(in_tree, file): &FileChange| match (in_tree, file) {
            (Some(in_tree), Some(file)) => in_tree.mode == file.mode && !in_tree.is_submodule(),
            _ => false,
        };
        let candidates = changes.iter().filter(|(_, change)| has_equal_mode(change));
        let candidates: Vec<_> = candidates.map(|(path, _)| path.clone()).collect();
        if candidates.is_empty() {
            return Ok(());
        }
        let folder = tempfile::tempdir()?;
        TemporaryIndex::from_tree(self, tree)?.copy_files(&candidates, folder.path());
        for path in candidates {
            let files = [self.root(), folder.path()].map(|folder| folder.join(&path));
            if has_same_content(&files[0], &files[1]).unwrap_or(false) {
                changes.remove(&path);
            }
        }
        Ok(())
    }

    /// Returns the change of an operation that an earlier version of the app recorded. The
    /// list does not show which new files existed before. The result contains none of them,
    /// so an undo changes only their entries in the index.
    pub(crate) fn without_new_files(&self, mut change: Change) -> Result<Change, Error> {
        // Without a position, the operation changed only the files in its arguments.
        if change.head.is_some()
            && let Some(files) = change.files.take()
        {
            let mut changes = self.changes_between(files.before, files.after)?;
            changes.retain(|_, (before, _)| before.is_none());
            let after = self.replace_files(files.after, changes)?;
            change.files = Transition::between(files.before, after);
        }
        Ok(change)
    }

    /// Returns a tree with the previous version of the files in `changes`.
    fn replace_files(
        &self,
        tree: Oid,
        changes: BTreeMap<PathBuf, FileChange>,
    ) -> Result<Oid, Error> {
        if changes.is_empty() {
            return Ok(tree);
        }
        let index = TemporaryIndex::from_tree(self, tree)?;
        let entries = changes
            .into_iter()
            .map(|(path, (before, _))| (path, Vec::from_iter(before)))
            .collect();
        index.set_entries(&entries, tree)?;
        index.write_tree()
    }
}

/// Returns the stashes after an operation without the changes of other programs. `new` is the
/// stash that the operation added.
fn stashes_after(
    before: &[StashRecord],
    after: Vec<StashRecord>,
    new: Option<Oid>,
) -> Vec<StashRecord> {
    let is_known = |id: Oid| before.iter().any(|record| record.id == id);
    let new = new.filter(|id| !is_known(*id));
    after
        .into_iter()
        .filter(|record| Some(record.id) == new)
        .chain(before.iter().cloned())
        .collect()
}
