//! The files that an operation writes, and their possible versions.
//!
//! An undo replaces only versions that the operation can have written. All other versions
//! come from the user.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::ControlFlow,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{
    Running,
    rest::{Rest, Source, lines},
};
use crate::{
    Control, Error, Oid, Operation, PatchTarget, PullMode, Repository, ResetMode,
    interruption::InterruptionKind,
    plan::Plan,
    snapshot::{
        Entry, FileFootprint, IndexState, OURS, Snapshot, TemporaryIndex, conflicts, parse_paths,
    },
};

/// The author and the time of a commit that only a comparison needs.
const AUTHOR: &str = "Nenrin <nenrin> 0 +0000";

/// The content that an operation writes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) enum Content {
    /// Every file gets its version in one of the trees.
    Trees(Vec<Oid>),
    /// The files that differ from the current commit get their version in another commit.
    Commit(Oid),
    /// Git combines the current commit with another one.
    Merge(Oid),
    /// Git combines the files with the changes in a stash. The second commit contains the
    /// untracked files.
    Stash(Oid, Option<Oid>),
    /// Git applies the commits of the branch again. Without the first field, the branch
    /// gets a new first commit.
    Rebase(Option<Oid>),
    /// Git applies the changes in commits.
    Copies(Vec<Oid>),
    /// Git reverses the changes in commits.
    Reversals(Vec<Oid>),
    /// Git applies patches to the files.
    Patches(BTreeSet<PathBuf>),
}

impl Content {
    /// Returns whether Git can interrupt an operation with the content as an operation of
    /// this kind.
    pub fn can_cause(&self, kind: InterruptionKind) -> bool {
        match self {
            Self::Merge(_) => kind == InterruptionKind::Merge,
            // A rebase that ends early can leave the commit that it was applying. Git calls
            // the rest a cherry-pick.
            Self::Rebase(_) => {
                matches!(
                    kind,
                    InterruptionKind::Rebase | InterruptionKind::CherryPick
                )
            }
            Self::Copies(_) => kind == InterruptionKind::CherryPick,
            Self::Reversals(_) => kind == InterruptionKind::Revert,
            Self::Patches(_) => kind == InterruptionKind::Patches,
            Self::Trees(_) | Self::Commit(_) | Self::Stash(..) => false,
        }
    }

    /// Returns the objects that describe the content.
    pub fn objects(&self) -> Vec<Oid> {
        match self {
            Self::Trees(ids) | Self::Copies(ids) | Self::Reversals(ids) => ids.clone(),
            Self::Commit(id) | Self::Merge(id) => vec![*id],
            Self::Stash(id, untracked) => [*id].into_iter().chain(*untracked).collect(),
            Self::Rebase(onto) => Vec::from_iter(*onto),
            Self::Patches(_) => Vec::new(),
        }
    }

    /// Returns whether Git can combine the content with the uncommitted changes.
    fn combines(&self) -> bool {
        !matches!(self, Self::Trees(_) | Self::Commit(_))
    }
}

/// The versions of the files that an operation can have written.
pub(super) struct Origin {
    /// The files that the operation writes. `None` means all files.
    written: Option<BTreeSet<PathBuf>>,
    /// The files that can have a version of no tree, for example after a conflict.
    combined: BTreeSet<PathBuf>,
    /// The commits and the trees with the versions of the written files.
    versions: Vec<Oid>,
    /// The commit before the operation.
    head: Option<Oid>,
    /// The commits and the trees with the versions that Git gives the other files while it
    /// puts the uncommitted changes aside.
    temporary: Vec<Oid>,
    /// Whether the operation started, or whether it never leaves a trace.
    is_started: bool,
    completion: Option<Completion>,
}

/// The result of an operation that reached its end.
struct Completion {
    /// The commit or the tree with the content of the index.
    index: Oid,
    /// The commit or the tree with the content of the files.
    files: Oid,
    /// The files that can still have another version.
    uncertain: BTreeSet<PathBuf>,
}

/// The parts of a working tree that an operation writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    Index,
    Files,
}

/// How far an operation came.
pub(super) struct Progress {
    /// The last commit that the operation reached.
    pub commit: Option<Oid>,
    /// Whether the operation moved the position.
    pub has_moved: bool,
    /// Whether Git still waits for the operation.
    pub is_interrupted: bool,
    /// Whether Git can have ended while it put the uncommitted changes back.
    pub has_autostash: bool,
    /// Whether anything except the files shows that the operation started.
    pub is_started: bool,
    /// Whether the changes that the operation put into a new stash are not there any more.
    /// The user can have restored them.
    pub has_lost_stash: bool,
}

impl Progress {
    /// Returns whether the commits contain the complete result.
    fn is_complete(&self) -> bool {
        self.has_moved && !self.is_interrupted
    }
}

impl Origin {
    pub fn writes(&self, path: &Path) -> bool {
        let written = self.written.as_ref();
        written.is_none_or(|written| written.contains(path))
    }

    /// Returns whether the operation can have left a conflict in a file.
    fn can_conflict(&self, path: &Path) -> bool {
        self.is_started && self.combined.contains(path)
    }

    /// Adds files that get their version in the commit or the tree `id`.
    fn add_version(&mut self, id: Oid, paths: BTreeSet<PathBuf>) {
        self.versions.push(id);
        if let Some(written) = &mut self.written {
            written.extend(paths);
        }
    }

    /// Adds files that can get any version.
    fn add_combined(&mut self, paths: BTreeSet<PathBuf>) {
        if let Some(written) = &mut self.written {
            written.extend(paths.iter().cloned());
        }
        self.combined.extend(paths);
    }
}

impl Repository {
    /// Describes the files that an operation writes. `rest` is the interrupted operation
    /// that a step continues or ends.
    pub(super) fn contents(
        &self,
        operation: &Operation,
        plan: &Plan,
        before: &Snapshot,
        rest: Option<&Rest>,
    ) -> Result<Vec<Content>, Error> {
        let sources = || plan.sources.clone();
        let first = plan.sources.first().copied();
        let own = match operation {
            Operation::SwitchBranch { .. }
            | Operation::SwitchCommit { .. }
            | Operation::CreateBranch { .. } => first.map(Content::Commit),
            Operation::Merge { .. } => first.map(Content::Merge),
            Operation::Pull { mode, .. } if *mode != PullMode::Rebase => first.map(Content::Merge),
            Operation::Rebase { .. } | Operation::Pull { .. } => {
                first.map(|onto| Content::Rebase(Some(onto)))
            }
            Operation::RebaseCommits { base, .. } => Some(Content::Rebase(*base)),
            Operation::CherryPick { ids, .. } => Some(Content::Copies(ids.clone())),
            Operation::Revert { ids, .. } => Some(Content::Reversals(ids.clone())),
            Operation::ApplyStash { id, .. } => {
                let untracked = plan.sources.iter().copied().find(|source| source != id);
                Some(Content::Stash(*id, untracked))
            }
            Operation::Reset { mode, .. } if *mode != ResetMode::Soft => {
                Some(Content::Trees(sources()))
            }
            Operation::SaveStash { .. } => Some(Content::Trees(sources())),
            // The files return to their version in the index.
            Operation::Discard { .. } => Some(Content::Trees(vec![self.index_state()?.tree])),
            Operation::ApplyLines {
                target: target @ PatchTarget::Discard,
                path,
                lines,
                fingerprint,
                ..
            } => {
                let patch = self.partial_patch(*target, path, lines, *fingerprint)?;
                let tree = before.files.zip(patch);
                let tree = tree.map(|(files, patch)| self.without_lines(files, patch));
                Some(Content::Trees(tree.transpose()?.into_iter().collect()))
            }
            _ => None,
        };
        let rest = rest.and_then(|rest| match rest {
            Rest::Merge { source } => source.map(Content::Merge),
            Rest::Rebase { onto } => Some(Content::Rebase(*onto)),
            Rest::Copies(sources) => Some(Content::Copies(ids(sources))),
            Rest::Reversals(sources) => Some(Content::Reversals(ids(sources))),
            Rest::Patches(patches) => Some(Content::Patches(patches.paths.clone())),
        });
        Ok(own.into_iter().chain(rest).collect())
    }

    /// Returns the tree `files` after the reversal of a patch.
    fn without_lines(&self, files: Oid, patch: Vec<u8>) -> Result<Oid, Error> {
        let index = TemporaryIndex::from_tree(self, files)?;
        index
            .call(["apply", "--cached", "--reverse", "--whitespace=nowarn"])
            .input(patch)
            .output()?;
        index.write_tree()
    }

    /// Finds the versions that an operation can have written.
    pub(super) fn origin(&self, running: &Running, progress: &Progress) -> Result<Origin, Error> {
        let before = &running.attempt.before;
        let head = before.head.commit;
        let mut origin = Origin {
            written: Some(BTreeSet::new()),
            combined: BTreeSet::new(),
            versions: Vec::new(),
            head,
            temporary: Vec::from_iter(head),
            is_started: progress.is_started || !running.trace.is_visible(),
            completion: None,
        };
        if progress.has_autostash {
            // Git stages the changes for a moment when it puts them back.
            origin.temporary.extend(before.files);
        }
        let mut commits = Vec::from_iter(progress.commit);
        if let Some(step) = &running.step_files {
            commits.extend(running.head.commit);
            origin.versions.extend(step.files);
            if let Some(index) = &step.index {
                origin.versions.push(index.tree);
                if !progress.is_complete() {
                    // The conflicts remain until the step removes them.
                    let conflicts = conflicts(&index.unmerged).into_keys();
                    origin.add_combined(conflicts.collect());
                }
            }
        }
        for commit in commits {
            origin.add_version(commit, self.paths_changed(head, commit)?);
        }
        let mut is_merged = false;
        for content in &running.contents {
            match content {
                Content::Trees(trees) => {
                    origin.written = None;
                    origin.versions.extend(trees);
                }
                Content::Commit(id) => origin.add_version(*id, self.paths_changed(head, *id)?),
                Content::Stash(id, untracked) => {
                    if let Some(id) = untracked {
                        origin.add_version(*id, self.paths_in_tree(&id.to_string())?);
                    }
                    let base = self.resolve(&format!("{id}^1"))?;
                    let common = head.map(|head| self.common_commit(head, *id)).transpose()?;
                    // Otherwise the stash comes from another branch.
                    let head = head.filter(|_| common == Some(Some(base)));
                    is_merged = self.add_merge(&mut origin, head, *id, base)?;
                }
                // The new commits contain the result.
                _ if progress.is_complete() => {}
                Content::Merge(id) => is_merged = self.add_merge(&mut origin, head, *id, *id)?,
                Content::Rebase(onto) => {
                    if let Some(id) = onto {
                        origin.add_version(*id, self.paths_changed(head, *id)?);
                    } else if let Some(head) = head {
                        // Git deletes all files before it applies the first commit.
                        origin.add_version(head, self.paths_in_tree(&head.to_string())?);
                    }
                    let ids = self.rebased_commits(*onto, head)?;
                    origin.add_combined(self.paths_in_copies(&ids, head)?);
                }
                Content::Copies(ids) => {
                    origin.versions.extend(ids);
                    origin.add_combined(self.paths_in_copies(ids, head)?);
                }
                Content::Reversals(ids) => {
                    let commits = self.with_parents(ids)?;
                    origin
                        .versions
                        .extend(commits.iter().filter_map(|(_, parent)| *parent));
                    origin.add_combined(self.paths_in_commits(ids)?);
                }
                Content::Patches(paths) => origin.add_combined(paths.clone()),
            }
        }
        let (mut result_of_files, mut uncertain) = (None, BTreeSet::new());
        if running.contents.iter().any(Content::combines)
            && let Some((head, files)) = head.zip(before.files)
        {
            // Git puts these changes aside, and combines them with the result.
            let changed = self.changes_between(head, files)?.into_keys();
            let changed: BTreeSet<_> = changed.filter(|path| origin.writes(path)).collect();
            let result = progress.commit.filter(|_| progress.is_complete());
            let combined = match result.filter(|_| !changed.is_empty()) {
                Some(result) => self.combined_tree(head, result, files)?,
                None => None,
            };
            if let Some((tree, conflicts)) = combined {
                result_of_files = Some(tree);
                origin.versions.push(tree);
                origin.add_combined(changed.intersection(&conflicts).cloned().collect());
            } else if !is_merged {
                // A merge without a new commit has not put the changes back yet.
                origin.add_combined(changed.clone());
            }
            if progress.has_autostash {
                uncertain = changed;
            }
        }
        if let Some(commit) = progress.commit
            && progress.is_complete()
            && !progress.has_lost_stash
        {
            let removes_changes = |content: &Content| matches!(content, Content::Trees(_));
            let files = if running.contents.iter().any(removes_changes) {
                self.files_after_removal(running, commit)?
            } else {
                result_of_files.unwrap_or(commit)
            };
            uncertain.extend(self.hidden_files()?);
            // A commit and a soft reset leave the index alone.
            let keeps_index = running.contents.is_empty()
                && running.attempt.footprint.files == FileFootprint::Index;
            let index = before.index.as_ref().filter(|_| keeps_index);
            origin.completion = Some(Completion {
                index: index.map_or(commit, |index| index.tree),
                files,
                uncertain,
            });
        }
        Ok(origin)
    }

    /// Returns the tree with the files after an operation that removed the uncommitted
    /// changes. Untracked files stay, except the ones that `commit` or the new stash
    /// contains.
    fn files_after_removal(&self, running: &Running, commit: Oid) -> Result<Oid, Error> {
        let before = &running.attempt.before;
        let (Some(index), Some(files)) = (&before.index, before.files) else {
            return Ok(commit);
        };
        let mut removed = self.paths_in_tree(&index.tree.to_string())?;
        removed.extend(conflicts(&index.unmerged).into_keys());
        removed.extend(running.stashes.untracked().iter().cloned());
        let written = self.paths_in_tree(&commit.to_string())?;
        let is_replaced = |path: &Path| path.ancestors().any(|path| written.contains(path));
        let kept: BTreeMap<_, _> = self
            .changes_between(commit, files)?
            .into_iter()
            .filter(|(path, _)| !removed.contains(path) && !is_replaced(path))
            .map(|(path, (_, file))| (path, Vec::from_iter(file)))
            .collect();
        let tree = TemporaryIndex::from_tree(self, commit)?;
        tree.set_entries(&kept, files)?;
        tree.write_tree()
    }

    /// Adds the result of a merge of `head` with the commit `other`. Without `head`, the
    /// result can contain any version of the files that changed after the commit `base`.
    /// Returns whether the result is certain.
    fn add_merge(
        &self,
        origin: &mut Origin,
        head: Option<Oid>,
        other: Oid,
        base: Oid,
    ) -> Result<bool, Error> {
        let merge = head.map(|head| self.merged_tree(head, other)).transpose()?;
        if let Some((tree, conflicts)) = merge.flatten() {
            let is_certain = conflicts.is_empty();
            origin.add_version(tree, self.paths_changed(head, tree)?);
            origin.add_combined(conflicts);
            Ok(is_certain)
        } else {
            let start = if base == other {
                origin.head
            } else {
                Some(base)
            };
            origin.versions.push(other);
            origin.add_combined(self.paths_changed(start, other)?);
            Ok(false)
        }
    }

    /// Combines the changes in two trees or commits that both started at `base`. The result
    /// has the format of [`Self::merged_tree`].
    pub(super) fn combined_tree(
        &self,
        base: Oid,
        ours: Oid,
        theirs: Oid,
    ) -> Result<Option<(Oid, BTreeSet<PathBuf>)>, Error> {
        // Git 2.38 accepts only commits, and it finds their common commit itself.
        let base = self.temporary_commit(base, None)?;
        let ours = self.temporary_commit(ours, Some(base))?;
        let theirs = self.temporary_commit(theirs, Some(base))?;
        self.merged_tree(ours, theirs)
    }

    /// Writes a commit with the files of a tree or of another commit. Nothing refers to it,
    /// so Git deletes it later.
    fn temporary_commit(&self, files: Oid, parent: Option<Oid>) -> Result<Oid, Error> {
        let tree = self.resolve(&format!("{files}^{{tree}}"))?;
        let parent = parent.map(|id| format!("parent {id}\n"));
        let parent = parent.unwrap_or_default();
        let content = format!("tree {tree}\n{parent}author {AUTHOR}\ncommitter {AUTHOR}\n\n");
        let call = self.call(["hash-object", "-w", "--stdin", "-t", "commit"]);
        let command = call.display();
        let id = call.input(content).text()?.parse();
        id.map_err(|_| Error::UnknownOutput { command })
    }

    /// Returns the files that Git writes for a merge, and the paths with a conflict. The
    /// result is `None` without a common commit.
    fn merged_tree(
        &self,
        ours: Oid,
        theirs: Oid,
    ) -> Result<Option<(Oid, BTreeSet<PathBuf>)>, Error> {
        let options = ["--write-tree", "--name-only", "--no-messages", "-z"];
        let call = self.call(["merge-tree"]).args(options);
        let mut fields = Vec::new();
        let result = call
            .args([ours.to_string(), theirs.to_string()])
            .for_each_record(0, &Control::default(), |field| {
                fields.push(field.to_vec());
                ControlFlow::Continue(())
            });
        match result {
            // Git also reports an error for a conflict, but only after the result.
            Ok(()) | Err(Error::Command { .. }) => {}
            Err(error) => return Err(error),
        }
        let Some((tree, conflicts)) = fields.split_first() else {
            return Ok(None);
        };
        let tree = String::from_utf8_lossy(tree).parse().ok();
        Ok(tree.map(|tree| (tree, parse_paths(&conflicts.join(&0)))))
    }

    /// Returns the best common commit of two branches. A shallow clone can have none.
    fn common_commit(&self, left: Oid, right: Oid) -> Result<Option<Oid>, Error> {
        let ids = [left.to_string(), right.to_string()];
        let base = self.call(["merge-base"]).args(ids).text_if_found()?;
        Ok(base.and_then(|id| id.parse().ok()))
    }

    /// Lists the commits that a rebase applies again.
    pub(super) fn rebased_commits(
        &self,
        onto: Option<Oid>,
        head: Option<Oid>,
    ) -> Result<Vec<Oid>, Error> {
        let Some(head) = head else {
            return Ok(Vec::new());
        };
        let excluded = onto.map(|onto| format!("^{onto}"));
        let call = self
            .call(["rev-list", "--no-merges", &head.to_string()])
            .args(excluded);
        let command = call.display();
        let ids: Option<_> = call.text()?.lines().map(|id| id.parse().ok()).collect();
        ids.ok_or(Error::UnknownOutput { command })
    }

    /// Returns commits with their first parents. The oldest commit of a shallow clone has
    /// no parent.
    pub(super) fn with_parents(&self, ids: &[Oid]) -> Result<Vec<(Oid, Option<Oid>)>, Error> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let call = self
            .call(["rev-list", "--no-walk=unsorted", "--parents", "--stdin"])
            .input(lines(ids));
        let command = call.display();
        let commit = |line: &str| {
            let mut ids = line.split(' ').map(|id| id.parse().ok());
            Some((ids.next()??, ids.next().flatten()))
        };
        let commits: Option<_> = call.text()?.lines().map(commit).collect();
        commits.ok_or(Error::UnknownOutput { command })
    }

    /// Lists the files that change if Git applies commits to the commit `head`.
    fn paths_in_copies(&self, ids: &[Oid], head: Option<Oid>) -> Result<BTreeSet<PathBuf>, Error> {
        let commits = self.with_parents(ids)?;
        let (roots, others): (Vec<_>, Vec<_>) = commits
            .into_iter()
            .partition(|(_, parent)| parent.is_none());
        let others: Vec<_> = others.into_iter().map(|(id, _)| id).collect();
        let mut paths = self.paths_in_commits(&others)?;
        // Git adds all files of a commit without a parent. It skips the equal ones.
        for (id, _) in roots {
            paths.extend(self.paths_changed(head, id)?);
        }
        Ok(paths)
    }

    /// Lists the files that commits changed.
    fn paths_in_commits(&self, ids: &[Oid]) -> Result<BTreeSet<PathBuf>, Error> {
        let output = self
            .call(["diff-tree", "--stdin", "-r", "-z", "--root"])
            .args(["--no-commit-id", "--name-only", "--no-renames"])
            .input(lines(ids))
            .output()?;
        Ok(parse_paths(&output))
    }

    /// Lists the files that differ between two commits. Without the first one, all files
    /// are new.
    fn paths_changed(&self, from: Option<Oid>, to: Oid) -> Result<BTreeSet<PathBuf>, Error> {
        match from {
            Some(from) => Ok(self.changes_between(from, to)?.into_keys().collect()),
            None => self.paths_in_tree(&to.to_string()),
        }
    }

    /// Returns the hash of a file without content.
    fn empty_file(&self) -> Result<Oid, Error> {
        let call = self.call(["hash-object", "--stdin"]);
        let command = call.display();
        let id = call.text()?.parse();
        id.map_err(|_| Error::UnknownOutput { command })
    }

    /// Replaces the conflicts that the operation cannot have left by the version of the
    /// current branch. They come from the user, for example from another stash.
    ///
    /// An undo then finds another version in the index. It refuses to replace the file, or it
    /// leaves the file alone.
    pub(super) fn remove_later_conflicts(
        &self,
        before: &IndexState,
        after: &mut IndexState,
        origin: &Origin,
    ) -> Result<(), Error> {
        let known = conflicts(&before.unmerged);
        let mut later = conflicts(&after.unmerged);
        later
            .retain(|path, entries| known.get(path) != Some(entries) && !origin.can_conflict(path));
        if later.is_empty() {
            return Ok(());
        }
        after.retain_conflicts(|path| !later.contains_key(path));
        for entries in later.values_mut() {
            entries.retain(|entry| entry.stage == OURS);
            for entry in entries {
                entry.stage = 0;
            }
        }
        let index = TemporaryIndex::from_tree(self, after.tree)?;
        index.set_entries(&later, after.tree)?;
        after.tree = index.write_tree()?;
        Ok(())
    }

    /// Returns the tree `after` an operation without the versions that the operation cannot
    /// have written.
    ///
    /// The other files get their version `before` the operation, so an undo leaves them
    /// alone. If the operation changed such a file, the result contains the version of the
    /// operation. An undo then finds another version, and refuses to replace it.
    ///
    /// The versions `after` a complete operation do not matter. The user can have checked out
    /// another branch in the meantime.
    pub(super) fn without_later_changes(
        &self,
        before: Oid,
        after: Oid,
        part: Part,
        origin: &Origin,
    ) -> Result<Oid, Error> {
        let mut changes = self.changes_between(before, after)?;
        let mut results = BTreeMap::new();
        if let Some(completion) = &origin.completion {
            let is_known = |path: &PathBuf| {
                origin.writes(path)
                    && !origin.combined.contains(path)
                    && !completion.uncertain.contains(path)
            };
            let result = match part {
                Part::Index => completion.index,
                Part::Files => completion.files,
            };
            changes.retain(|path, _| !is_known(path));
            let differences = self.changes_between(result, after)?.into_iter();
            results.extend(
                differences
                    .filter(|(path, _)| is_known(path))
                    .map(|(path, (version, _))| (path, Vec::from_iter(version))),
            );
        }
        if changes.is_empty() && results.is_empty() {
            return Ok(after);
        }
        let count = changes.len();
        let (mut written, mut others): (BTreeMap<_, _>, BTreeMap<_, _>) = changes
            .into_iter()
            .partition(|(path, _)| origin.writes(path));
        // An undo loses nothing if it replaces a deleted file or an empty one. Git can end
        // between the creation of a file and its first write.
        let empty = self.empty_file()?;
        written.retain(|_, (_, after)| after.as_ref().is_some_and(|entry| entry.id != empty));
        if origin.is_started {
            written.retain(|path, _| !origin.combined.contains(path));
        }
        let mut versions: BTreeMap<PathBuf, Vec<Entry>> = BTreeMap::new();
        for tree in &origin.versions {
            if written.is_empty() {
                break;
            }
            let mut different = self.changes_between(*tree, after)?;
            written.retain(|path, (before, _)| {
                let Some((version, _)) = different.remove(path) else {
                    return false;
                };
                if version != *before {
                    versions.insert(path.clone(), Vec::from_iter(version));
                }
                true
            });
        }
        for tree in &origin.temporary {
            if others.is_empty() {
                break;
            }
            let different = self.changes_between(*tree, after)?;
            others.retain(|path, _| different.contains_key(path));
        }
        if !origin.is_started && written.len() + others.len() == count {
            // Nothing shows that the operation started.
            return Ok(before);
        }
        written.retain(|path, _| !origin.combined.contains(path));
        if written.is_empty() && others.is_empty() && results.is_empty() {
            return Ok(after);
        }
        let entries = written
            .into_iter()
            .chain(others)
            .map(|(path, (before, _))| {
                let version = versions.remove(&path);
                (path, version.unwrap_or_else(|| Vec::from_iter(before)))
            })
            .chain(results)
            .collect();
        let index = TemporaryIndex::from_tree(self, after)?;
        index.set_entries(&entries, after)?;
        index.write_tree()
    }
}

fn ids(sources: &[Source]) -> Vec<Oid> {
    sources.iter().map(|source| source.id).collect()
}
