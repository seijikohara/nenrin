//! The way from the state before a change to the state after it.
//!
//! An undo passes the reversed change. Every part of the change must have its
//! value from before. A part with the value from after is also valid, so a second
//! attempt completes an undo that failed halfway.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use crate::{
    Control, Error, Oid, Repository,
    change::{Change, Rename, Transition},
    disk::{file_id, files_in_place_of, has_file, lowercase, remove_file, repository_around},
    invocation::Invocation,
    journal::object_list,
    snapshot::{
        Entry, IndexState, Position, StashRecord, TemporaryIndex, branch_ref, index_info,
        parse_changes,
    },
};

/// The number of names in an error message.
const MAX_LISTED_NAMES: usize = 3;
/// The full name of the newest stash.
pub(crate) const STASH_REF: &str = "refs/stash";
/// The file with the settings that convert other files during a checkout.
pub(crate) const ATTRIBUTES_FILE: &str = ".gitattributes";

/// The changes of files that remain to be done.
#[derive(Default)]
pub(crate) struct FilePlan {
    pub removals: Vec<PathBuf>,
    /// The files to write, and the tree with their content.
    pub writes: Vec<PathBuf>,
    tree: Option<Oid>,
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
        let used = if change.refs.is_empty() && change.head.is_none() {
            BTreeMap::new()
        } else {
            self.branches_in_other_worktrees()?
        };
        let refs = self.check_refs(change, &position, &used, &mut later)?;
        self.check_destination(change, &position, &used, &mut later)?;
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
            (Some(id), Some(tip)) => *id == tip,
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

    /// Checks the branch that the position moves to. If the branch does not move itself, the
    /// files would otherwise differ from its later commits.
    ///
    /// Returns [`Error::NotPossible`] if another working tree uses the branch. A commit in one
    /// of the working trees would otherwise remove the work in the other one. `used` contains
    /// the branches in the other working trees.
    fn check_destination(
        &self,
        change: &Change,
        position: &Position,
        used: &BTreeMap<String, PathBuf>,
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
        if position.branch.as_ref() != Some(branch)
            && let Some(worktree) = used.get(&name)
        {
            return Err(in_other_worktree(&label(&name), worktree));
        }
        if change.refs.contains_key(&name) || change.renamed_branch.is_some() {
            return Ok(());
        }
        if self.references()?.get(&name) != commit.as_ref() {
            later.insert(format!("The branch {branch}"));
        }
        Ok(())
    }

    /// Returns the branches and the tags that do not have the new value yet.
    ///
    /// Returns [`Error::NotPossible`] if another working tree uses a branch. `used` contains
    /// the branches in the other working trees. The result is the same if the change deletes
    /// the branch that is checked out afterwards. A change without the files also cannot move
    /// the current branch.
    fn check_refs(
        &self,
        change: &Change,
        position: &Position,
        used: &BTreeMap<String, PathBuf>,
        later: &mut BTreeSet<String>,
    ) -> Result<BTreeMap<String, Transition<Option<Oid>>>, Error> {
        if change.refs.is_empty() {
            return Ok(BTreeMap::new());
        }
        let end = change.head.as_ref().map_or(position, |head| &head.after);
        let current = self.references()?;
        let mut remaining = BTreeMap::new();
        for (name, ids) in &change.refs {
            let id = current.get(name).copied();
            if id == ids.after {
                continue;
            }
            let label = label(name);
            if id != ids.before {
                later.insert(label);
                continue;
            }
            // The files in the other working tree would not follow the branch.
            if let Some(worktree) = used.get(name) {
                return Err(in_other_worktree(&label, worktree));
            }
            let is_current = end
                .branch
                .as_ref()
                .is_some_and(|it| *name == branch_ref(it));
            let loses_branch = end.commit.is_some() && ids.after.is_none();
            if is_current && (change.head.is_none() || loses_branch) {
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
        let mut changed_since = parse_changes(index.call([
            "diff-index",
            "--cached",
            "-z",
            "--raw",
            "--no-renames",
            &before.to_string(),
        ]))?;
        // The state before can contain another form of a file than the one that Git would add.
        self.leave_out_files_from_git(*before, &mut changed_since)?;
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
        let mut names = self.other_names(&plan.removals, *after)?;
        names.retain(|name| !changes.contains_key(name));
        plan.writes.append(&mut names);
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

    /// Lists the files in `tree` that are the same files on the disk as `removals`, although
    /// their names have another case. A removal deletes both names, so the file must return.
    ///
    /// The list contains no other names of a file. They are links, and a removal keeps them.
    fn other_names(&self, removals: &[PathBuf], tree: Oid) -> Result<Vec<PathBuf>, Error> {
        if removals.is_empty() {
            return Ok(Vec::new());
        }
        let removals: BTreeMap<_, _> = removals
            .iter()
            .map(|path| (lowercase(path), path))
            .collect();
        let is_same_file = |name: &Path| {
            let removal = removals.get(&lowercase(name))?;
            let ids = [removal, name].map(|path| file_id(self.root(), path));
            Some(ids[0].is_some() && ids[0] == ids[1])
        };
        let names = self.paths_in_tree(&tree.to_string())?.into_iter();
        Ok(names
            .filter(|name| is_same_file(name).unwrap_or(false))
            .collect())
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
        let mut run = |invocation: &Invocation, control: &Control| invocation.run(self, control);
        for record in before.iter().filter(|record| !contains(after, record.id)) {
            self.drop_stash(record.id, &Control::default(), &mut run)?;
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
            self.insert_stash(record, &current[..index], &mut run)?;
        }
        Ok(())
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

/// Describes a branch or a tag with its full name.
fn label(name: &str) -> String {
    match name.strip_prefix("refs/heads/") {
        Some(branch) => format!("The branch {branch}"),
        None => format!("The tag {}", name.trim_start_matches("refs/tags/")),
    }
}

/// Explains that another working tree uses a branch.
fn in_other_worktree(label: &str, worktree: &Path) -> Error {
    Error::NotPossible(format!("{label} is checked out in {}", worktree.display()))
}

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
