//! The way from the state before a change to the state after it.
//!
//! An undo passes the reversed change. Every part of the change must have its
//! value from before. A part with the value from after is also valid, so a second
//! attempt completes an undo that failed halfway.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use crate::{
    Control, Error, Oid, Repository,
    change::{Change, Rename, Transition},
    disk::{file_id, files_in_place_of, has_file, remove_file, repository_around},
    journal::object_list,
    snapshot::{
        Entry, IndexState, Position, StashRecord, TemporaryIndex, branch_ref, index_info,
        parse_changes,
    },
    stash::stash_name,
};

/// The number of names in an error message.
const MAX_LISTED_NAMES: usize = 3;
/// The full name of the newest stash.
const STASH_REF: &str = "refs/stash";
/// The file with the settings that convert other files during a checkout.
pub(crate) const ATTRIBUTES_FILE: &str = ".gitattributes";

/// The changes of files that remain to be done.
#[derive(Default)]
pub(crate) struct FilePlan {
    removals: Vec<PathBuf>,
    /// The files to write, and the tree with their content.
    writes: Vec<PathBuf>,
    tree: Option<Oid>,
}

impl FilePlan {
    /// Lists the files that change.
    pub fn paths(&self) -> Vec<PathBuf> {
        self.removals.iter().chain(&self.writes).cloned().collect()
    }
}

/// The parts of a change that remain to be done.
pub(crate) struct Remaining<'a> {
    /// The current position.
    pub position: Position,
    pub renamed_branch: Option<&'a Rename>,
    pub refs: BTreeMap<String, Transition<Option<Oid>>>,
    pub index: BTreeMap<PathBuf, Vec<Entry>>,
    pub files: FilePlan,
}

impl Repository {
    /// Compares the repository with a change.
    ///
    /// Returns [`Error::ChangedSince`] if a part has neither the value from before nor the
    /// value from after.
    pub(crate) fn check<'a>(&self, change: &'a Change) -> Result<Remaining<'a>, Error> {
        let mut later = BTreeSet::new();
        let position = Position::from(self.head()?);
        if let Some(head) = &change.head
            && position != head.before
            && position != head.after
        {
            later.insert(match &position.branch {
                Some(branch) => format!("The branch {branch}"),
                None => "The current commit".to_owned(),
            });
        }
        let renamed_branch =
            self.check_rename(change.renamed_branch.as_ref(), &position, &mut later)?;
        let end = change.head.as_ref().map_or(&position, |head| &head.after);
        let refs = self.check_refs(&change.refs, end, &mut later)?;
        self.check_destination(change, &position, &mut later)?;
        let index = self.check_index(change.index.as_ref(), &mut later)?;
        let files = self.check_files(change.files.as_ref(), &mut later)?;
        if !later.is_empty() {
            return Err(Error::ChangedSince(format!(
                "{} changed after the operation, so this step would remove later work",
                list(&later)
            )));
        }
        self.check_objects(change, &index)?;
        Ok(Remaining {
            position,
            renamed_branch,
            refs,
            index,
            files,
        })
    }

    /// Moves the changed parts of the repository from the state before to the
    /// state after. The reflog contains `reason`.
    ///
    /// Returns the errors of [`Self::check`] without a change of the repository.
    pub(crate) fn apply(&self, change: &Change, reason: &str) -> Result<(), Error> {
        let Remaining {
            position,
            renamed_branch,
            refs,
            index,
            files,
        } = self.check(change)?;

        // The branches move last. Until then, the current commit still contains the
        // result of the operation, and the objects in the journal contain the
        // files. A failure in between loses nothing, and the user can try again.
        //
        // The index is the first, because another Git command can lock it. Such a
        // failure changes nothing.
        if let Some(states) = &change.index
            && !index.is_empty()
        {
            self.call(["update-index", "-z", "--index-info"])
                .input(index_info(&index, states.after.tree))
                .run(&Control::default())?;
        }
        self.write_files(&files)?;
        if change.index.is_some() || change.files.is_some() {
            self.refresh_index()?;
        }
        if let Some(stashes) = &change.stashes {
            self.write_stashes(stashes)?;
        }
        if let Some(rename) = renamed_branch {
            let names = [&rename.names.before, &rename.names.after];
            self.call(["branch", "--move"])
                .args(names)
                .run(&Control::default())?;
        }
        self.write_refs(change, &refs, &position, reason)
    }

    /// Returns the rename if the branch does not have the new name yet.
    fn check_rename<'a>(
        &self,
        rename: Option<&'a Rename>,
        position: &Position,
        later: &mut BTreeSet<String>,
    ) -> Result<Option<&'a Rename>, Error> {
        let Some(rename) = rename else {
            return Ok(None);
        };
        let refs = self.references()?;
        // A branch without a commit exists only as the current branch.
        let has_name = |name: &String| match (refs.get(&branch_ref(name)), rename.tip) {
            (Some(reference), Some(tip)) => reference.id == tip,
            (None, None) => position.branch.as_ref() == Some(name),
            _ => false,
        };
        let is_free = |name: &String| {
            !refs.contains_key(&branch_ref(name))
                && (rename.tip.is_some() || position.branch.as_ref() != Some(name))
        };
        let Transition { before, after } = &rename.names;
        if has_name(after) && is_free(before) {
            return Ok(None);
        }
        if !has_name(before) || !is_free(after) {
            later.insert(format!("The branch {before}"));
        }
        Ok(Some(rename))
    }

    /// Checks a branch that the position moves to, but that does not move itself. The files
    /// would otherwise differ from the later commits of the branch.
    fn check_destination(
        &self,
        change: &Change,
        position: &Position,
        later: &mut BTreeSet<String>,
    ) -> Result<(), Error> {
        let head = change.head.as_ref().filter(|head| *position != head.after);
        let Some(Position {
            branch: Some(branch),
            commit,
        }) = head.map(|head| &head.after)
        else {
            return Ok(());
        };
        let name = branch_ref(branch);
        if change.refs.contains_key(&name) || change.renamed_branch.is_some() {
            return Ok(());
        }
        let tip = self.references()?.get(&name).map(|reference| reference.id);
        if tip != *commit {
            later.insert(format!("The branch {branch}"));
        }
        Ok(())
    }

    /// Returns the branches and the tags that do not have the new value yet.
    ///
    /// Returns [`Error::NotPossible`] if another working tree uses a branch, or if the change
    /// deletes the branch of the position `end` after the change.
    fn check_refs(
        &self,
        refs: &BTreeMap<String, Transition<Option<Oid>>>,
        end: &Position,
        later: &mut BTreeSet<String>,
    ) -> Result<BTreeMap<String, Transition<Option<Oid>>>, Error> {
        if refs.is_empty() {
            return Ok(BTreeMap::new());
        }
        let current = self.references()?;
        let root = self.root().canonicalize()?;
        let mut remaining = BTreeMap::new();
        for (name, ids) in refs {
            let reference = current.get(name);
            let id = reference.map(|reference| reference.id);
            if id == ids.after {
                continue;
            }
            let label = match name.strip_prefix("refs/heads/") {
                Some(branch) => format!("The branch {branch}"),
                None => format!("The tag {}", name.trim_start_matches("refs/tags/")),
            };
            if id != ids.before {
                later.insert(label);
                continue;
            }
            // The files in the other working tree would not follow the branch.
            if let Some(worktree) = reference.and_then(|reference| reference.worktree.as_ref())
                && worktree.canonicalize().ok().as_ref() != Some(&root)
            {
                return Err(Error::NotPossible(format!(
                    "{label} is checked out in {}",
                    worktree.display()
                )));
            }
            let is_current = end
                .branch
                .as_ref()
                .is_some_and(|it| *name == branch_ref(it));
            if is_current && end.commit.is_some() && ids.after.is_none() {
                return Err(Error::NotPossible(format!(
                    "{label} is checked out. Switch to another branch first"
                )));
            }
            remaining.insert(name.clone(), ids.clone());
        }
        Ok(remaining)
    }

    /// Returns the new entries of the files whose entry must change.
    fn check_index(
        &self,
        index: Option<&Transition<IndexState>>,
        later: &mut BTreeSet<String>,
    ) -> Result<BTreeMap<PathBuf, Vec<Entry>>, Error> {
        let Some(Transition { before, after }) = index else {
            return Ok(BTreeMap::new());
        };
        let current = self.index_state()?;
        let changed_since = self.index_changes(before, &current)?;
        let remaining = self.index_changes(&current, after)?;
        let mut entries = BTreeMap::new();
        for (path, (_, entry)) in self.index_changes(before, after)? {
            if !remaining.contains_key(&path) {
                continue;
            }
            if changed_since.contains_key(&path) {
                later.insert(format!("The staged version of {}", path.display()));
            }
            entries.insert(path, entry);
        }
        Ok(entries)
    }

    /// Compares the files on the disk with the state before.
    ///
    /// Returns [`Error::NotPossible`] if a file is in a repository of its own. No operation
    /// changes the files in a submodule, so no undo writes or deletes them.
    fn check_files(
        &self,
        files: Option<&Transition<Oid>>,
        later: &mut BTreeSet<String>,
    ) -> Result<FilePlan, Error> {
        let Some(Transition { before, after }) = files else {
            return Ok(FilePlan::default());
        };
        let root = self.root();
        let mut changes = self.changes_between(*before, *after)?;
        // A submodule has its own history. Its commit in the index changes, but its
        // files remain.
        changes.retain(|_, (before, after)| {
            !before.iter().chain(after.iter()).any(Entry::is_submodule)
        });
        for path in changes.keys() {
            if let Some(repository) = repository_around(root, path)? {
                return Err(Error::NotPossible(format!(
                    "{} is a repository of its own. This step would change {} in it",
                    repository.display(),
                    path.display()
                )));
            }
        }
        let mut existing = Vec::new();
        for path in changes.keys() {
            if has_file(root, path)? {
                existing.push(path.clone());
            }
        }
        // On most Macs, `README` and `Readme` are the same file. A change of the
        // case removes one name and creates the other one.
        let removed: BTreeSet<_> = existing
            .iter()
            .filter(|path| changes[*path].1.is_none())
            .filter_map(|path| file_id(root, path))
            .collect();
        existing.retain(|path| {
            changes[path].0.is_some()
                || file_id(root, path).is_none_or(|id| !removed.contains(&id))
                || changes[path].1.is_none()
        });

        let index = TemporaryIndex::from_tree(self, *before)?;
        index.add(&existing)?;
        let changed_since = parse_changes(index.call([
            "diff-index",
            "--cached",
            "-z",
            "--raw",
            "--no-renames",
            &before.to_string(),
        ]))?;
        let existing: BTreeSet<_> = existing.into_iter().collect();
        let mut plan = FilePlan {
            tree: Some(*after),
            ..FilePlan::default()
        };
        for (path, (before, after)) in &changes {
            let current = match changed_since.get(path) {
                _ if !existing.contains(path) => &None,
                Some((_, current)) => current,
                None => before,
            };
            if current != before && current != after {
                later.insert(path.display().to_string());
            } else if after.is_some() {
                plan.writes.push(path.clone());
            } else if current.is_some() {
                plan.removals.push(path.clone());
            }
        }
        // A new file must not replace files that the change does not know.
        let known: BTreeSet<&PathBuf> = plan.removals.iter().chain(&plan.writes).collect();
        for path in &plan.writes {
            for file in files_in_place_of(root, path)? {
                let is_known = known.contains(&file)
                    || file_id(root, &file).is_some_and(|id| removed.contains(&id));
                if !is_known {
                    later.insert(file.display().to_string());
                }
            }
        }
        Ok(plan)
    }

    /// Returns an error if Git or Git LFS deleted content that the new state needs.
    fn check_objects(
        &self,
        change: &Change,
        index: &BTreeMap<PathBuf, Vec<Entry>>,
    ) -> Result<(), Error> {
        let mut objects = change.objects();
        let entries = index.values().flatten();
        objects.extend(
            entries
                .filter(|entry| !entry.is_submodule())
                .map(|entry| entry.id),
        );
        let files = match &change.files {
            Some(trees) => self.changes_between(trees.before, trees.after)?,
            None => BTreeMap::new(),
        };
        let entries = files.values().filter_map(|(_, after)| after.as_ref());
        objects.extend(
            entries
                .filter(|entry| !entry.is_submodule())
                .map(|entry| entry.id),
        );
        if !self.missing_objects(&objects)?.is_empty() {
            return Err(Error::NotPossible(OBJECTS_ARE_MISSING.to_owned()));
        }
        match &change.files {
            Some(trees) => self.check_lfs_files(&files, trees.after),
            None => Ok(()),
        }
    }

    fn write_files(&self, plan: &FilePlan) -> Result<(), Error> {
        // A folder can take the place of a file, and the other way round. The
        // removals make the place free.
        for path in &plan.removals {
            remove_file(self.root(), path)?;
        }
        let Some(tree) = plan.tree else {
            return Ok(());
        };
        let index = TemporaryIndex::from_tree(self, tree)?;
        // The attributes determine the content of the other files, so they come
        // first. Git reads them from the disk.
        let (attributes, others): (Vec<_>, Vec<_>) = plan
            .writes
            .iter()
            .partition(|path| path.file_name().is_some_and(|name| name == ATTRIBUTES_FILE));
        for paths in [attributes, others] {
            index.write_files(paths)?;
        }
        Ok(())
    }

    /// Reads the times of the files again, and hides the files that the user
    /// excluded from the working tree.
    fn refresh_index(&self) -> Result<(), Error> {
        // The exit code 1 means that some files have changes.
        self.call(["update-index", "-q", "--refresh"])
            .text_if_found()?;
        let is_sparse = self
            .call(["config", "--type=bool", "core.sparseCheckout"])
            .text_if_found()?;
        if is_sparse.as_deref() == Some("true") {
            self.call(["sparse-checkout", "reapply"])
                .run(&Control::default())?;
        }
        Ok(())
    }

    /// Removes the stashes that exist only before, and adds the stashes that exist
    /// only after. The stashes of other programs keep their order.
    fn write_stashes(&self, stashes: &Transition<Vec<StashRecord>>) -> Result<(), Error> {
        let Transition { before, after } = stashes;
        let contains = |records: &[StashRecord], id| records.iter().any(|record| record.id == id);
        for record in before.iter().filter(|record| !contains(after, record.id)) {
            let current = self.stash_records()?;
            if let Some(index) = current.iter().position(|other| other.id == record.id) {
                self.drop_stash(index)?;
            }
        }
        for (position, record) in after.iter().enumerate().rev() {
            let current = self.stash_records()?;
            let find = |id: Oid| current.iter().position(|other| other.id == id);
            if contains(before, record.id) || find(record.id).is_some() {
                continue;
            }
            // The new entry belongs directly above the next older one.
            let index = after[position + 1..]
                .iter()
                .find_map(|older| find(older.id))
                .unwrap_or(current.len());
            // Git adds entries only at the top. The entries above the position are
            // added again before their old copies disappear, so no failure loses
            // them.
            self.store_stash(record)?;
            for newer in current[..index].iter().rev() {
                self.store_stash(newer)?;
            }
            for _ in 0..index {
                self.drop_stash(index + 1)?;
            }
        }
        Ok(())
    }

    pub(crate) fn store_stash(&self, record: &StashRecord) -> Result<(), Error> {
        // A run that ends early can remove the last entry of the list, but not the
        // name of the stash. Git does not add an entry for an unchanged name.
        if self.exists(STASH_REF)? && self.stash_records()?.is_empty() {
            self.call(["update-ref", "-d", STASH_REF])
                .run(&Control::default())?;
        }
        self.call(["stash", "store", "--message", &record.message])
            .args([record.id.to_string()])
            .env("GIT_COMMITTER_DATE", format!("@{} +0000", record.stored_at))
            .run(&Control::default())
            .map(drop)
    }

    fn drop_stash(&self, index: usize) -> Result<(), Error> {
        self.call(["stash", "drop", &stash_name(index)])
            .run(&Control::default())
            .map(drop)
    }

    /// Moves the branches, the tags, and the position.
    fn write_refs(
        &self,
        change: &Change,
        refs: &BTreeMap<String, Transition<Option<Oid>>>,
        position: &Position,
        reason: &str,
    ) -> Result<(), Error> {
        let (mut updates, mut deletions) = (String::new(), String::new());
        for (name, Transition { before, after }) in refs {
            // Git compares the old value again, so a commit in the last moment is
            // safe.
            match (before, after) {
                (Some(old), Some(new)) => updates += &format!("update {name} {new} {old}\n"),
                (None, Some(new)) => updates += &format!("create {name} {new}\n"),
                (Some(old), None) => deletions += &format!("delete {name} {old}\n"),
                (None, None) => {}
            }
        }
        // The position can move to a new branch, and away from a branch that
        // disappears.
        self.update_refs(updates, reason)?;
        if let Some(Transition { after, .. }) = &change.head {
            // A branch that is already checked out moved together with its name.
            let is_done = match &after.branch {
                Some(_) => position.branch == after.branch,
                None => position == after,
            };
            if !is_done {
                self.write_position(after, reason)?;
            }
        }
        self.update_refs(deletions, reason)?;

        self.write_settings(change, refs)
    }

    /// Removes the settings of deleted branches, and adds the settings of created
    /// branches.
    fn write_settings(
        &self,
        change: &Change,
        refs: &BTreeMap<String, Transition<Option<Oid>>>,
    ) -> Result<(), Error> {
        let current = self.branch_settings()?;
        let head = change.head.as_ref().map(|head| &head.after);
        for (name, ids) in refs {
            let Some(branch) = name.strip_prefix("refs/heads/") else {
                continue;
            };
            let has_settings = current.contains_key(branch);
            // The current branch still exists without a commit.
            let is_current = head.is_some_and(|head| head.branch.as_deref() == Some(branch));
            if ids.after.is_none() && has_settings && !is_current {
                self.call(["config", "--local", "--remove-section"])
                    .args([format!("branch.{branch}")])
                    .run(&Control::default())?;
            } else if ids.before.is_none() && !has_settings {
                for (setting, value) in change.settings.get(branch).into_iter().flatten() {
                    self.call(["config", "--local", "--add"])
                        .args([format!("branch.{branch}.{setting}"), value.clone()])
                        .run(&Control::default())?;
                }
            }
        }
        Ok(())
    }

    fn update_refs(&self, instructions: String, reason: &str) -> Result<(), Error> {
        if instructions.is_empty() {
            return Ok(());
        }
        self.call(["update-ref", "-m", reason, "--stdin"])
            .input(instructions)
            .run(&Control::default())
            .map(drop)
    }

    /// Changes the position without a change of the files.
    fn write_position(&self, position: &Position, reason: &str) -> Result<(), Error> {
        let call = match (position.branch_ref(), position.commit) {
            (Some(name), _) => self.call(["symbolic-ref", "-m", reason, "HEAD", &name]),
            (None, Some(id)) => self
                .call(["update-ref", "--no-deref", "-m", reason, "HEAD"])
                .args([id.to_string()]),
            (None, None) => return Ok(()),
        };
        call.run(&Control::default()).map(drop)
    }

    /// Returns the objects that do not exist any more.
    pub(crate) fn missing_objects(&self, objects: &BTreeSet<Oid>) -> Result<BTreeSet<Oid>, Error> {
        if objects.is_empty() {
            return Ok(BTreeSet::new());
        }
        let output = self
            .call(["cat-file", "--batch-check"])
            .input(object_list(objects))
            .text()?;
        Ok(output
            .lines()
            .filter_map(|line| line.strip_suffix(" missing")?.parse().ok())
            .collect())
    }
}

/// Explains why an old state is not available.
pub(crate) const OBJECTS_ARE_MISSING: &str = "Git has deleted a part of the previous state";

/// Joins names, such as "a, b, c, and 2 more".
fn list(names: &BTreeSet<String>) -> String {
    let mut text = names
        .iter()
        .take(MAX_LISTED_NAMES)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if names.len() > MAX_LISTED_NAMES {
        text += &format!(", and {} more", names.len() - MAX_LISTED_NAMES);
    }
    text
}
