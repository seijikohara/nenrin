//! The state of a repository at one moment.
//!
//! Trees in the object database hold the content of the index and of the files.
//! A temporary index builds the trees, so the real index does not change.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs::{self, File},
    io,
    os::unix::ffi::OsStrExt as _,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use tempfile::TempDir;

use crate::{
    Control, Error, Head, Oid, Repository,
    disk::{file_id, has_entries, has_file, is_trackable, lowercase},
    git::{Call, path_from_bytes},
    invocation::nul_separated,
};

/// The mode of a submodule in a tree.
const SUBMODULE_MODE: &str = "160000";
/// The mode that Git reports for a missing file.
const NO_MODE: &str = "000000";
/// The stage of the version in the current branch if a file has a conflict.
pub(crate) const OURS: u8 = 2;
/// The stage of the version in the other branch if a file has a conflict.
pub(crate) const THEIRS: u8 = 3;
/// Settings for a temporary index.
const TEMPORARY_INDEX_SETTINGS: [&str; 6] = [
    // A warning about line breaks must not end the run.
    "-c",
    "core.safecrlf=false",
    // The hook for changes of the index must not run.
    "-c",
    "core.hooksPath=/dev/null",
    // Git must not store a part of the index in the repository.
    "-c",
    "core.splitIndex=false",
];

/// The parts of a repository that an operation can change.
///
/// Other changes come from the user or from another program. A snapshot does not
/// contain them, or the comparison of two snapshots ignores them.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Footprint {
    /// The full names of branches and tags, in addition to the current branch.
    pub refs: BTreeSet<String>,
    pub stashes: StashFootprint,
    pub files: FileFootprint,
}

/// The stashes that an operation can change. All working trees share the list, so another
/// app can change it at the same time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum StashFootprint {
    None,
    /// Git can add the changes that it put aside if they conflict afterwards.
    OnlyAutostash,
    /// The operation adds one stash with the uncommitted changes.
    New {
        includes_untracked: bool,
    },
    /// The operation deletes the stash with the commit.
    Deleted(Oid),
    /// Nothing shows which stashes the operation changed. Earlier versions of the app used
    /// the value for all operations with stashes.
    Any,
}

/// The files that an operation can change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum FileFootprint {
    /// Only branches, tags, or stashes.
    None,
    /// The index and the current commit, but no files.
    Index,
    /// The given files, but not the index.
    Paths(BTreeSet<PathBuf>),
    /// Files that change together with the index, as in a checkout.
    Checkout,
    /// All files.
    All,
}

impl FileFootprint {
    /// Returns whether the operation can change the index.
    pub fn has_index(&self) -> bool {
        matches!(self, Self::Index | Self::Checkout | Self::All)
    }

    /// Returns whether the operation can change files that its arguments do not contain.
    pub fn has_other_files(&self) -> bool {
        matches!(self, Self::Checkout | Self::All)
    }

    /// Returns the files that a run can have changed if it ended early. Git writes the
    /// index after the files. So the index cannot show which files Git changed.
    pub fn after_early_end(&self) -> Self {
        match self {
            Self::Checkout => Self::All,
            _ => self.clone(),
        }
    }
}

/// The state of a repository at one moment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Snapshot {
    pub head: Position,
    /// The objects of the branches and the tags by their full names.
    pub refs: BTreeMap<String, Oid>,
    /// The settings of the branches by the short names of the branches.
    pub settings: BTreeMap<String, Vec<Setting>>,
    pub stashes: Vec<StashRecord>,
    pub index: Option<IndexState>,
    /// The tree with the content of the files.
    pub files: Option<Oid>,
}

impl Snapshot {
    /// Returns whether the branch exists. The current branch can have no commit.
    pub fn has_branch(&self, name: &str) -> bool {
        self.refs.contains_key(&branch_ref(name)) || self.head.branch.as_deref() == Some(name)
    }
}

/// The branch and the commit that are checked out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Position {
    pub branch: Option<String>,
    pub commit: Option<Oid>,
}

impl Position {
    /// Returns the full name of the branch.
    pub fn branch_ref(&self) -> Option<String> {
        self.branch.as_deref().map(branch_ref)
    }
}

impl From<Head> for Position {
    fn from(head: Head) -> Self {
        Self {
            branch: head.branch().map(str::to_owned),
            commit: head.commit(),
        }
    }
}

/// A setting of a branch, such as `remote` with the value `origin`.
pub(crate) type Setting = (String, String);

/// An entry in the list of stashes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StashRecord {
    pub id: Oid,
    pub message: String,
    /// The time in seconds since 1970.
    pub stored_at: i64,
}

/// The content of an index.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct IndexState {
    /// The entries without a conflict.
    pub tree: Oid,
    /// The entries with a conflict in the format of `git ls-files --unmerged`.
    pub unmerged: Vec<String>,
}

/// A file in a tree or in an index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub mode: String,
    pub id: Oid,
    /// The version in a conflict. The number is 0 without a conflict.
    pub stage: u8,
}

impl Entry {
    fn new(mode: &str, id: &str, stage: &str) -> Option<Self> {
        Some(Self {
            mode: mode.to_owned(),
            id: id.parse().ok()?,
            stage: stage.parse().ok()?,
        })
    }

    pub fn is_submodule(&self) -> bool {
        self.mode == SUBMODULE_MODE
    }
}

/// The versions of a file before and after a change.
pub(crate) type FileChange = (Option<Entry>, Option<Entry>);
/// The entries of a file in the index before and after a change. A file with a
/// conflict has more than one entry.
pub(crate) type IndexChange = (Vec<Entry>, Vec<Entry>);

/// Groups the entries with a conflict by their paths.
pub(crate) fn conflicts(unmerged: &[String]) -> BTreeMap<PathBuf, Vec<Entry>> {
    let mut conflicts: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for (path, entry) in unmerged.iter().filter_map(|line| parse_unmerged(line)) {
        conflicts.entry(path).or_default().push(entry);
    }
    conflicts
}

/// Reads a line such as `100644 <hash> 2<TAB>src/main.rs`.
fn parse_unmerged(line: &str) -> Option<(PathBuf, Entry)> {
    let (entry, path) = line.split_once('\t')?;
    let mut fields = entry.split(' ');
    let entry = Entry::new(fields.next()?, fields.next()?, fields.next()?)?;
    Some((path.into(), entry))
}

/// Returns the full name of a branch.
pub(crate) fn branch_ref(name: &str) -> String {
    format!("refs/heads/{name}")
}

/// Returns the full name of a tag.
pub(crate) fn tag_ref(name: &str) -> String {
    format!("refs/tags/{name}")
}

impl Repository {
    /// Records the parts of the repository that an operation can change.
    ///
    /// `untracked` contains more files that the operation can change. `earlier` is
    /// the snapshot before the operation. The new snapshot also contains the
    /// earlier files that Git does not track any more.
    pub(crate) fn capture(
        &self,
        footprint: &FileFootprint,
        untracked: &[PathBuf],
        earlier: Option<&Snapshot>,
    ) -> Result<Snapshot, Error> {
        let index = footprint
            .has_index()
            .then(|| self.index_state())
            .transpose()?;
        let files = match footprint {
            FileFootprint::None | FileFootprint::Index => None,
            FileFootprint::Paths(paths) => {
                let index = TemporaryIndex::empty(self)?;
                index.add(&self.existing_files(paths.iter().cloned())?)?;
                Some(index.write_tree()?)
            }
            FileFootprint::Checkout | FileFootprint::All => {
                let earlier = match earlier.and_then(|snapshot| snapshot.files) {
                    Some(tree) => self.paths_in_tree(&tree.to_string())?,
                    None => BTreeSet::new(),
                };
                let untracked = untracked.iter().cloned().chain(earlier);
                Some(self.tree_of_files(untracked)?)
            }
        };
        Ok(Snapshot {
            head: self.head()?.into(),
            refs: self.references()?,
            settings: self.branch_settings()?,
            stashes: self.stash_records()?,
            index,
            files,
        })
    }

    /// Reads the objects of the branches and the tags. The list contains no symbolic names,
    /// because they follow another branch.
    pub(crate) fn references(&self) -> Result<BTreeMap<String, Oid>, Error> {
        const FORMAT: &str = "--format=%(refname)%00%(objectname)%00%(symref)";
        let call = self.call(["for-each-ref", FORMAT, "refs/heads", "refs/tags"]);
        let command = call.display();
        let mut references = BTreeMap::new();
        for line in call.text()?.lines() {
            let fields: Vec<&str> = line.split('\0').collect();
            let [name, id, target] = fields[..] else {
                return Err(Error::UnknownOutput { command });
            };
            let Ok(id) = id.parse() else {
                return Err(Error::UnknownOutput { command });
            };
            if target.is_empty() {
                references.insert(name.to_owned(), id);
            }
        }
        Ok(references)
    }

    /// Reads the settings of all branches, such as the upstream.
    pub(crate) fn branch_settings(&self) -> Result<BTreeMap<String, Vec<Setting>>, Error> {
        let output = self
            .call(["config", "--local", "-z", "--get-regexp", r"^branch\."])
            .text_if_found()?
            .unwrap_or_default();
        let mut settings: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for record in output.split_terminator('\0') {
            let (key, value) = record.split_once('\n').unwrap_or((record, "true"));
            // The name of the branch can contain dots.
            let name = key.strip_prefix("branch.").unwrap_or(key);
            if let Some((branch, setting)) = name.rsplit_once('.') {
                let setting = (setting.to_owned(), value.to_owned());
                settings.entry(branch.to_owned()).or_default().push(setting);
            }
        }
        Ok(settings)
    }

    /// Reads the list of stashes. The newest stash is the first.
    pub(crate) fn stash_records(&self) -> Result<Vec<StashRecord>, Error> {
        let call = self.call([
            "stash",
            "list",
            "-z",
            "--date=unix",
            "--format=%H%x00%gd%x00%gs",
        ]);
        let command = call.display();
        let output = call.text()?;
        let fields: Vec<&str> = output.split_terminator('\0').collect();
        fields
            .chunks(3)
            .map(|fields| {
                let [id, position, message] = fields else {
                    return None;
                };
                // The position is a text such as `stash@{1700000000}`.
                let time = position.split_once('{')?.1.strip_suffix('}')?;
                Some(StashRecord {
                    id: id.parse().ok()?,
                    message: (*message).to_owned(),
                    stored_at: time.parse().ok()?,
                })
            })
            .collect::<Option<_>>()
            .ok_or(Error::UnknownOutput { command })
    }

    /// Reads the index.
    pub(crate) fn index_state(&self) -> Result<IndexState, Error> {
        let unmerged = self.unmerged_entries()?;
        let index = TemporaryIndex::copy(self)?;
        // A tree cannot contain more than one version of a file.
        index.remove(conflicts(&unmerged).keys())?;
        let tree = index.write_tree()?;
        Ok(IndexState { tree, unmerged })
    }

    /// Lists the entries of the index with a conflict.
    pub(crate) fn unmerged_entries(&self) -> Result<Vec<String>, Error> {
        let call = self.call(["ls-files", "--unmerged", "-z"]);
        let command = call.display();
        call.output()?
            .split(|byte| *byte == 0)
            .filter(|record| !record.is_empty())
            .map(|record| {
                // macOS accepts only valid text in the names of files.
                let line = String::from_utf8(record.to_vec()).ok()?;
                parse_unmerged(&line).is_some().then_some(line)
            })
            .collect::<Option<_>>()
            .ok_or(Error::UnknownOutput { command })
    }

    /// Writes a tree with the tracked files and with more files as they are on
    /// the disk. Submodules keep the commit in the index.
    fn tree_of_files(&self, untracked: impl Iterator<Item = PathBuf>) -> Result<Oid, Error> {
        let index = TemporaryIndex::copy(self)?;
        let tracked = self.tracked_files()?;
        // The user can tell Git to ignore changes of a file. A checkout can
        // replace such a file, so the tree must contain the changes.
        let (visible, missing) = self.split_by_existence(
            tracked
                .iter()
                .filter(|(_, tag)| is_hidden(**tag))
                .map(|(path, _)| path.clone()),
        )?;
        index.update(["--no-assume-unchanged"], &visible)?;
        index.update(["--no-skip-worktree"], &visible)?;
        index.remove(&missing)?;
        // Git compares the times of the files, so it reads only few files.
        let changed =
            index.paths(["diff-files", "--name-only", "-z", "--ignore-submodules=all"])?;
        let (existing, missing) = self.split_by_existence(changed)?;
        index.add(&existing)?;
        index.remove(&missing)?;

        let mut untracked =
            self.existing_files(untracked.filter(|path| !tracked.contains_key(path)))?;
        if !untracked.is_empty() {
            // A tracked file can have the same name in another case.
            let names: BTreeMap<_, _> =
                tracked.keys().map(|path| (lowercase(path), path)).collect();
            let id = |path: &Path| file_id(self.root(), path);
            untracked.retain(|path| {
                names
                    .get(&lowercase(path))
                    .is_none_or(|tracked| id(tracked) != id(path))
            });
        }
        index.add(&untracked)?;
        index.write_tree()
    }

    /// Returns whether a stash contains the uncommitted changes of a snapshot.
    ///
    /// With `includes_untracked`, the stash must also contain all untracked files of the
    /// snapshot. Otherwise it must contain none, because Git does not put them aside for an
    /// operation. A file that the user removed only from the index is a part of the changes.
    pub(crate) fn contains_changes(
        &self,
        stash: Oid,
        before: &Snapshot,
        includes_untracked: bool,
    ) -> Result<bool, Error> {
        let (Some(index), Some(files)) = (&before.index, before.files) else {
            return Ok(false);
        };
        if !self.missing_objects(&BTreeSet::from([stash]))?.is_empty() {
            return Ok(false);
        }
        // The parents contain the commit and the index at the time of the stash. The third
        // parent contains the untracked files. It is optional.
        let (staged, stored) = match self.parents(stash)?[..] {
            [commit, index] if Some(commit) == before.head.commit => (index, None),
            [commit, index, files] if Some(commit) == before.head.commit => (index, Some(files)),
            _ => return Ok(false),
        };
        if self.resolve(&format!("{staged}^{{tree}}"))? != index.tree {
            return Ok(false);
        }
        let unstaged = self.changes_between(index.tree, files)?;
        let is_untracked = |path: &PathBuf| matches!(unstaged.get(path), Some((None, _)));
        let mut different = self.changes_between(stash, files)?;
        // The untracked files that only the third parent can contain.
        let mut separate = BTreeSet::new();
        if !different.is_empty() {
            let tags = self.tracked_files()?;
            different.retain(|path, (stashed, _)| {
                if stashed.is_none() && is_untracked(path) {
                    separate.insert(path.clone());
                    return false;
                }
                // Git does not notice changes of hidden files, but a snapshot contains them.
                !tags.get(path).is_some_and(|tag| is_hidden(*tag))
            });
        }
        if !different.is_empty() {
            return Ok(false);
        }
        let Some(stored) = stored else {
            return Ok(!includes_untracked || separate.is_empty());
        };
        // All files in the tree have their content from the snapshot, and no file is missing.
        let others = self.changes_between(stored, files)?;
        let mut others = others.iter();
        Ok(includes_untracked
            && others.all(|(path, (it, _))| it.is_none() && !separate.contains(path)))
    }

    /// Lists the parents of a commit.
    pub(crate) fn parents(&self, id: Oid) -> Result<Vec<Oid>, Error> {
        let call = self.call(["rev-parse", &format!("{id}^@")]);
        let command = call.display();
        let ids = call.text()?.lines().map(|id| id.parse().ok()).collect();
        Option::ok_or(ids, Error::UnknownOutput { command })
    }

    /// Lists the files in the index with the tags of `git ls-files -v`.
    fn tracked_files(&self) -> Result<BTreeMap<PathBuf, u8>, Error> {
        let output = self.call(["ls-files", "-v", "-z"]).output()?;
        Ok(output
            .split(|byte| *byte == 0)
            .filter_map(|record| match record {
                [tag, b' ', path @ ..] => Some((path_from_bytes(path), *tag)),
                _ => None,
            })
            .collect())
    }

    /// Lists the files that Git does not track, also the ones that it ignores. A folder
    /// without a tracked file is one entry, so its size does not matter.
    ///
    /// The list also contains the submodules with a file, because Git does not list the files in
    /// them. The user can replace a submodule by a usual folder with the same files.
    pub(crate) fn untracked_names(&self) -> Result<Vec<PathBuf>, Error> {
        let mut names = self.paths(["ls-files", "--others", "--directory", "-z"])?;
        let index = self.call(["ls-files", "--stage", "-z"]).output()?;
        for submodule in parse_entries(&index).1 {
            // Git can create files in an empty folder. An undo must delete them.
            if has_entries(self.root(), &submodule)? {
                names.insert(submodule);
            }
        }
        Ok(names.into_iter().collect())
    }

    /// Returns the paths with a file.
    fn existing_files(
        &self,
        paths: impl IntoIterator<Item = PathBuf>,
    ) -> Result<Vec<PathBuf>, Error> {
        let paths = paths.into_iter().filter(|path| is_trackable(path));
        Ok(self.split_by_existence(paths)?.0)
    }

    /// Separates the paths with a file from the paths without a file.
    fn split_by_existence(
        &self,
        paths: impl IntoIterator<Item = PathBuf>,
    ) -> io::Result<(Vec<PathBuf>, Vec<PathBuf>)> {
        let (mut existing, mut missing) = (Vec::new(), Vec::new());
        for path in paths {
            if has_file(self.root(), &path)? {
                existing.push(path);
            } else {
                missing.push(path);
            }
        }
        Ok((existing, missing))
    }

    /// Lists the files of a commit or a tree.
    pub(crate) fn paths_in_tree(&self, name: &str) -> Result<BTreeSet<PathBuf>, Error> {
        self.paths(["ls-tree", "-r", "-z", "--name-only", "--full-tree", name])
    }

    /// Reads paths that end with NUL.
    pub(crate) fn paths<I>(&self, arguments: I) -> Result<BTreeSet<PathBuf>, Error>
    where
        I: IntoIterator<Item: Into<OsString>>,
    {
        self.call(arguments)
            .output()
            .map(|output| parse_paths(&output))
    }

    /// Compares two trees.
    pub(crate) fn changes_between(
        &self,
        before: Oid,
        after: Oid,
    ) -> Result<BTreeMap<PathBuf, FileChange>, Error> {
        if before == after {
            return Ok(BTreeMap::new());
        }
        parse_changes(
            self.call(["diff-tree", "-r", "-z", "--raw", "--no-renames"])
                .args(["--ignore-submodules=none"])
                .args([before.to_string(), after.to_string()]),
        )
    }

    /// Compares two states of the index.
    pub(crate) fn index_changes(
        &self,
        before: &IndexState,
        after: &IndexState,
    ) -> Result<BTreeMap<PathBuf, IndexChange>, Error> {
        let mut changes: BTreeMap<PathBuf, IndexChange> = self
            .changes_between(before.tree, after.tree)?
            .into_iter()
            .map(|(path, (before, after))| (path, (Vec::from_iter(before), Vec::from_iter(after))))
            .collect();
        for (path, entries) in conflicts(&before.unmerged) {
            changes.entry(path).or_default().0 = entries;
        }
        for (path, entries) in conflicts(&after.unmerged) {
            changes.entry(path).or_default().1 = entries;
        }
        changes.retain(|_, (before, after)| before != after);
        Ok(changes)
    }
}

/// Returns whether a tag of `git ls-files -v` means that Git ignores the changes of a file.
fn is_hidden(tag: u8) -> bool {
    tag == b'S' || tag.is_ascii_lowercase()
}

/// Reads paths that end with NUL.
pub(crate) fn parse_paths(output: &[u8]) -> BTreeSet<PathBuf> {
    output
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(path_from_bytes)
        .collect()
}

/// Reads the output of `git ls-files --stage` or `git ls-tree`. Returns all paths, and the
/// paths of the submodules. A record is a text such as `160000 <hash> 0<TAB>library<NUL>`.
pub(crate) fn parse_entries(output: &[u8]) -> (BTreeSet<PathBuf>, BTreeSet<PathBuf>) {
    let (mut paths, mut submodules) = (BTreeSet::new(), BTreeSet::new());
    for record in output.split(|byte| *byte == 0) {
        let Some(tab) = record.iter().position(|byte| *byte == b'\t') else {
            continue;
        };
        let path = path_from_bytes(&record[tab + 1..]);
        if record.starts_with(SUBMODULE_MODE.as_bytes()) {
            submodules.insert(path.clone());
        }
        paths.insert(path);
    }
    (paths, submodules)
}

/// Reads records such as `:100644 000000 <hash> <hash> D<NUL>src/main.rs<NUL>`.
pub(crate) fn parse_changes(call: Call<'_>) -> Result<BTreeMap<PathBuf, FileChange>, Error> {
    let command = call.display();
    let output = call.output()?;
    let fields: Vec<&[u8]> = output
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
        .collect();
    let entry = |mode: &str, id: &str| {
        if mode == NO_MODE {
            return Some(None);
        }
        Entry::new(mode, id, "0").map(Some)
    };
    fields
        .chunks(2)
        .map(|record| {
            let [header, path] = record else {
                return None;
            };
            let header = std::str::from_utf8(header).ok()?.strip_prefix(':')?;
            let fields: Vec<&str> = header.split(' ').collect();
            let [old_mode, new_mode, old_id, new_id, _] = fields[..] else {
                return None;
            };
            let change = (entry(old_mode, old_id)?, entry(new_mode, new_id)?);
            Some((path_from_bytes(path), change))
        })
        .collect::<Option<_>>()
        .ok_or(Error::UnknownOutput { command })
}

/// Returns the instructions of `git update-index --index-info` that replace all
/// entries of the given files.
///
/// Git expects a valid hash even for the removal of an entry. It ignores `filler`.
pub(crate) fn index_info(entries: &BTreeMap<PathBuf, Vec<Entry>>, filler: Oid) -> Vec<u8> {
    let mut text = Vec::new();
    let mut add = |entry: String, path: &Path| {
        text.extend_from_slice(entry.as_bytes());
        text.extend_from_slice(path.as_os_str().as_bytes());
        text.push(0);
    };
    // A folder can take the place of a file, so the removals come first.
    for path in entries.keys() {
        add(format!("0 {filler}\t"), path);
    }
    for (path, entries) in entries {
        for Entry { mode, id, stage } in entries {
            add(format!("{mode} {id} {stage}\t"), path);
        }
    }
    text
}

/// An index in a temporary folder.
pub(crate) struct TemporaryIndex<'a> {
    repository: &'a Repository,
    folder: TempDir,
}

impl<'a> TemporaryIndex<'a> {
    pub fn empty(repository: &'a Repository) -> Result<Self, Error> {
        Ok(Self {
            repository,
            folder: tempfile::tempdir()?,
        })
    }

    /// Copies the index of the working tree.
    pub fn copy(repository: &'a Repository) -> Result<Self, Error> {
        let copy = Self::empty(repository)?;
        let source = repository.git_folder().join("index");
        // A new repository has no index.
        if source.exists() {
            fs::copy(&source, copy.file())?;
            // Git compares the content of files that are as new as the index. A
            // newer index would hide a change in the same second.
            let time = fs::metadata(&source)?.modified()?;
            File::options()
                .write(true)
                .open(copy.file())?
                .set_modified(time)?;
        }
        Ok(copy)
    }

    /// Creates an index with the files of a tree.
    pub fn from_tree(repository: &'a Repository, tree: Oid) -> Result<Self, Error> {
        let index = Self::empty(repository)?;
        index
            .call(["read-tree", "--no-recurse-submodules", &tree.to_string()])
            .output()?;
        Ok(index)
    }

    fn file(&self) -> PathBuf {
        self.folder.path().join("index")
    }

    pub fn call<'b>(&self, arguments: impl IntoIterator<Item = &'b str>) -> Call<'a> {
        self.repository
            .call(TEMPORARY_INDEX_SETTINGS)
            .args(arguments)
            .env("GIT_INDEX_FILE", self.file())
    }

    fn paths<'b>(
        &self,
        arguments: impl IntoIterator<Item = &'b str>,
    ) -> Result<BTreeSet<PathBuf>, Error> {
        self.call(arguments)
            .output()
            .map(|output| parse_paths(&output))
    }

    /// Adds files with their content on the disk.
    pub fn add(&self, paths: &[PathBuf]) -> Result<(), Error> {
        self.update(["--add", "--replace"], paths)
    }

    pub fn remove<'b>(&self, paths: impl IntoIterator<Item = &'b PathBuf>) -> Result<(), Error> {
        self.update(["--force-remove"], paths)
    }

    fn update<'b, const N: usize>(
        &self,
        options: [&str; N],
        paths: impl IntoIterator<Item = &'b PathBuf>,
    ) -> Result<(), Error> {
        let paths = nul_separated(paths);
        if paths.is_empty() {
            return Ok(());
        }
        self.call(["update-index"])
            .args(options)
            .args(["-z", "--stdin"])
            .input(paths)
            .output()
            .map(drop)
    }

    /// Replaces all entries of the given files.
    pub fn set_entries(
        &self,
        entries: &BTreeMap<PathBuf, Vec<Entry>>,
        filler: Oid,
    ) -> Result<(), Error> {
        self.call(["update-index", "-z", "--index-info"])
            .input(index_info(entries, filler))
            .output()
            .map(drop)
    }

    /// Writes files from the index to the disk.
    pub fn write_files<'b>(
        &self,
        paths: impl IntoIterator<Item = &'b PathBuf>,
    ) -> Result<(), Error> {
        let paths = nul_separated(paths);
        if paths.is_empty() {
            return Ok(());
        }
        self.call(["checkout-index", "--force", "-z", "--stdin"])
            .input(paths)
            .run(&Control::default())
            .map(drop)
    }

    /// Writes files from the index to another folder, as a checkout writes them. A file is
    /// missing afterwards if its filter fails.
    pub fn copy_files(&self, paths: &[PathBuf], folder: &Path) {
        let mut prefix = OsString::from("--prefix=");
        prefix.push(folder);
        prefix.push("/");
        let call = self
            .call(["checkout-index", "--force", "-z", "--stdin"])
            .args([prefix])
            .input(nul_separated(paths));
        if let Err(error) = call.output() {
            if let [path] = paths {
                log::warn!("Git cannot write {} again: {error}", path.display());
                return;
            }
            // The first error ends the run. The other files need another one.
            let (first, second) = paths.split_at(paths.len() / 2);
            self.copy_files(first, folder);
            self.copy_files(second, folder);
        }
    }

    pub fn write_tree(&self) -> Result<Oid, Error> {
        let call = self.call(["write-tree"]);
        let command = call.display();
        call.text()?
            .parse()
            .map_err(|_| Error::UnknownOutput { command })
    }
}
