//! The changes that an undo makes, for the question before it.

use std::{collections::BTreeSet, path::PathBuf};

use crate::{Error, Oid, Repository, change::Change, restore::Remaining, snapshot::Position};

/// The number of commits whose descriptions a preview contains.
const MAX_SUBJECTS: usize = 5;

/// Everything that an undo changes in the current state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UndoPreview {
    /// The branch or the commit that is checked out now, and the one after the undo. `None`
    /// means that both are the same.
    pub position: Option<(String, String)>,
    /// The current name of a branch, and the name after the undo.
    pub renamed_branch: Option<(String, String)>,
    /// The branches and the tags that move, appear, or disappear.
    pub references: Vec<MovedReference>,
    /// The files that disappear from the disk.
    pub deleted_files: Vec<PathBuf>,
    /// The files that get another content, and the files that return.
    pub changed_files: Vec<PathBuf>,
    /// The files that stay as they are, but whose staged version changes.
    pub staged_files: Vec<PathBuf>,
    /// The number of stashes that return to the list.
    pub stashes: usize,
}

/// A name that refers to another commit after an undo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MovedReference {
    /// What the name is.
    pub kind: ReferenceKind,
    /// The short name, such as `main`.
    pub name: String,
    /// The commit before the undo. `None` means that the undo creates the name.
    pub current: Option<Oid>,
    /// The commit after the undo. `None` means that the undo deletes the name.
    pub target: Option<Oid>,
    /// The number of commits that the name does not contain any more. If the undo deletes the
    /// name, only the commits without another name count.
    pub removed_commits: usize,
    /// The first lines of the newest removed commits. The newest is the first.
    pub subjects: Vec<String>,
}

/// What a [`MovedReference`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReferenceKind {
    /// A local branch.
    Branch,
    /// A tag.
    Tag,
    /// The current commit without a branch. The name is empty.
    DetachedHead,
}

impl Repository {
    /// Describes what a change leads to. The function first checks that the change is
    /// possible.
    pub(crate) fn preview(&self, change: &Change) -> Result<UndoPreview, Error> {
        let remaining = self.check(change)?;
        let target = change.head.as_ref().map(|head| &head.after);
        let target = target.filter(|target| **target != remaining.position);
        let label = |position: &Position| match (&position.branch, position.commit) {
            (Some(branch), _) => branch.clone(),
            (None, Some(commit)) => commit.short(),
            (None, None) => String::new(),
        };
        let labels = target.map(|target| (label(&remaining.position), label(target)));
        let stashes = match &change.stashes {
            Some(stashes) => {
                let current = self.stash_records()?;
                let is_missing = |id| current.iter().all(|stash| stash.id != id);
                let after = stashes.after.iter();
                after.filter(|stash| is_missing(stash.id)).count()
            }
            None => 0,
        };
        let files = &remaining.files;
        let on_disk: BTreeSet<_> = files.removals.iter().chain(&files.writes).collect();
        let staged = remaining.index.keys();
        let staged = staged.filter(|path| !on_disk.contains(path));
        Ok(UndoPreview {
            position: labels.filter(|(current, target)| current != target),
            renamed_branch: remaining.renamed_branch.map(|rename| {
                let names = &rename.names;
                (names.before.clone(), names.after.clone())
            }),
            references: self.moved_references(&remaining, target)?,
            deleted_files: files.removals.clone(),
            changed_files: files.writes.clone(),
            staged_files: staged.cloned().collect(),
            stashes,
        })
    }

    fn moved_references(
        &self,
        remaining: &Remaining<'_>,
        target: Option<&Position>,
    ) -> Result<Vec<MovedReference>, Error> {
        let current = self.references()?;
        // The names that remain after the undo, with their new commits.
        let kept = current.iter().filter_map(|(name, id)| {
            let change = remaining.refs.get(name);
            change.map_or(Some(*id), |change| change.after)
        });
        let created = remaining.refs.values().filter_map(|change| change.after);
        let kept = kept.chain(created);
        let kept: Vec<_> = kept.chain(target.and_then(|it| it.commit)).collect();
        let mut references = Vec::new();
        for (name, change) in &remaining.refs {
            let (kind, name) = match name.strip_prefix("refs/tags/") {
                Some(tag) => (ReferenceKind::Tag, tag),
                None => {
                    let branch = name.strip_prefix("refs/heads/").unwrap_or(name);
                    (ReferenceKind::Branch, branch)
                }
            };
            let others = match change.after {
                Some(target) => vec![target],
                None => kept.clone(),
            };
            references.push(self.moved_reference(
                kind,
                name,
                change.before,
                change.after,
                &others,
            )?);
        }
        // Without a branch, only the position leads to the newest commits.
        if let (
            Position {
                branch: None,
                commit,
            },
            Some(target),
        ) = (&remaining.position, target)
            && *commit != target.commit
        {
            let kind = ReferenceKind::DetachedHead;
            references.push(self.moved_reference(kind, "", *commit, target.commit, &kept)?);
        }
        Ok(references)
    }

    /// Describes a name that moves from `current` to `target`. `others` are the commits that
    /// still lead to the earlier ones.
    fn moved_reference(
        &self,
        kind: ReferenceKind,
        name: &str,
        current: Option<Oid>,
        target: Option<Oid>,
        others: &[Oid],
    ) -> Result<MovedReference, Error> {
        let mut reference = MovedReference {
            kind,
            name: name.to_owned(),
            current,
            target,
            removed_commits: 0,
            subjects: Vec::new(),
        };
        let Some(current) = current else {
            return Ok(reference);
        };
        // A tag can also name a file.
        let commit = self.call(["rev-parse", "--quiet", "--verify"]);
        let commit = commit.args([format!("{current}^{{commit}}")]);
        let Some(commit) = commit.text_if_found()? else {
            return Ok(reference);
        };
        let others = others.iter().map(|id| format!("^{id}\n"));
        let input: String = [format!("{commit}\n")].into_iter().chain(others).collect();
        let options: &[&str] = match target {
            Some(_) if kind != ReferenceKind::DetachedHead => &[],
            _ => &["--not", "--remotes"],
        };
        let count = self.call(["rev-list", "--count", "--stdin"]).args(options);
        let command = count.display();
        let count = count.input(input.clone()).text()?;
        reference.removed_commits = count
            .parse()
            .map_err(|_| Error::UnknownOutput { command })?;
        if reference.removed_commits > 0 {
            let limit = format!("--max-count={MAX_SUBJECTS}");
            let log = self.call(["log", "--format=%s", &limit, "--stdin"]);
            let subjects = log.args(options).input(input).text()?;
            reference.subjects = subjects.lines().map(str::to_owned).collect();
        }
        Ok(reference)
    }
}
