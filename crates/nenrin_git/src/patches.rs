//! The state before an application of patches from emails.
//!
//! Another program starts `git am`, so the journal does not contain the state before it.
//! Git remembers the commit, and it refuses to start with staged changes or with changes
//! in the files of a patch. Both facts lead back to the complete state.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::PathBuf,
};

use crate::{
    Error, Oid, Repository,
    interruption::read_if_exists,
    journal::{Attempt, now},
    snapshot::{
        Entry, FileFootprint, Footprint, IndexState, Snapshot, StashFootprint, TemporaryIndex,
        conflicts, parse_paths,
    },
};

/// The name of the operation in the list of operations.
const TITLE: &str = "Apply patches";
/// The folder with the state of the application.
const FOLDER: &str = "rebase-apply";
/// The name of the commit before the first patch. An abort returns to the same commit.
const START: &str = "ORIG_HEAD";
/// The file with the number of all patches. Git writes the file once, after [`START`].
const LAST_NUMBER: &str = "last";

impl Repository {
    /// Returns whether an undo and an abort can remove all patches of the interrupted
    /// application. Another command, such as a reset, can replace the name of the commit
    /// before the first patch.
    ///
    /// # Errors
    ///
    /// Returns an error if Git cannot read the repository.
    pub fn knows_start_of_patches(&self) -> Result<bool, Error> {
        Ok(self.commits_of_patches()?.is_some())
    }

    /// Describes an interrupted application of patches as an operation with the number
    /// `id`. Returns `None` if the state before it is unknown.
    pub(crate) fn attempt_of_patches(&self, id: u64) -> Result<Option<Attempt>, Error> {
        let Some((start, head)) = self.commits_of_patches()? else {
            return Ok(None);
        };
        let paths = self.paths_in_patches()?;
        let untracked: Vec<_> = paths.iter().cloned().collect();
        let files = FileFootprint::Checkout;
        let current = self.capture(&files, &untracked, None)?;
        let index = current.index.clone();
        let before = self.before_patches(current, start, head)?;
        Ok(Some(Attempt {
            id,
            title: TITLE.to_owned(),
            commands: Vec::new(),
            started_at: now(),
            footprint: Footprint {
                refs: BTreeSet::new(),
                stashes: StashFootprint::OnlyAutostash,
                files,
            },
            created: self.paths_without_file(&paths, &before)?,
            result: None,
            untracked_names: Some(self.untracked_before_patches(
                &before,
                index.as_ref(),
                &paths,
            )?),
            before,
        }))
    }

    /// Returns the commit before the first patch and the current commit.
    fn commits_of_patches(&self) -> Result<Option<(Oid, Oid)>, Error> {
        let Some(head) = self.head()?.commit() else {
            return Ok(None);
        };
        if !self.has_original_start()? {
            return Ok(None);
        }
        let start = self
            .call(["rev-parse", "--quiet", "--verify"])
            .args([format!("{START}^{{commit}}")])
            .text_if_found()?;
        let Some(start) = start.and_then(|id| id.parse::<Oid>().ok()) else {
            return Ok(None);
        };
        // A start on another branch is not the commit before the patches.
        let ids = [start.to_string(), head.to_string()];
        let ancestor = self.call(["merge-base", "--is-ancestor"]).args(ids);
        Ok(ancestor.text_if_found()?.map(|_| (start, head)))
    }

    /// Returns whether [`START`] still has the value from the start of the application.
    ///
    /// Other commands, such as a reset and a merge, also write the name. The storage format
    /// `reftable` has no file with a time, so the answer is `false`.
    fn has_original_start(&self) -> Result<bool, Error> {
        let changed_at = |file: PathBuf| {
            let time = fs::metadata(self.git_folder().join(file)).and_then(|data| data.modified());
            match time {
                Ok(time) => Ok(Some(time)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(error),
            }
        };
        let start = changed_at(START.into())?;
        let last = changed_at([FOLDER, LAST_NUMBER].iter().collect())?;
        Ok(start.is_some_and(|start| last.is_some_and(|last| start <= last)))
    }

    /// Removes the effects of the patches from a snapshot.
    fn before_patches(
        &self,
        mut snapshot: Snapshot,
        start: Oid,
        head: Oid,
    ) -> Result<Snapshot, Error> {
        if let (Some(index), Some(files)) = (&mut snapshot.index, &mut snapshot.files) {
            let mut versions: BTreeMap<PathBuf, Vec<Entry>> = BTreeMap::new();
            for tree in [head, index.tree] {
                for (path, (version, _)) in self.changes_between(start, tree)? {
                    versions.insert(path, Vec::from_iter(version));
                }
            }
            for path in conflicts(&index.unmerged).into_keys() {
                versions.entry(path).or_default();
            }
            if !versions.is_empty() {
                let tree = TemporaryIndex::from_tree(self, *files)?;
                tree.set_entries(&versions, *files)?;
                *files = tree.write_tree()?;
            }
            *index = IndexState {
                tree: self.resolve(&format!("{start}^{{tree}}"))?,
                unmerged: Vec::new(),
            };
        }
        if let Some(name) = snapshot.head.branch_ref() {
            snapshot.refs.insert(name, start);
        }
        snapshot.head.commit = Some(start);
        Ok(snapshot)
    }

    /// Lists the files that Git possibly did not track before the first patch.
    ///
    /// Git refuses to replace an untracked file by a patch. A new file in the index comes from
    /// the user if no patch contains it, and it can be older than the patches.
    fn untracked_before_patches(
        &self,
        before: &Snapshot,
        current: Option<&IndexState>,
        patches: &BTreeSet<PathBuf>,
    ) -> Result<Vec<PathBuf>, Error> {
        let mut names = self.untracked_names()?;
        if let (Some(before), Some(current)) = (&before.index, current) {
            let changes = self.index_changes(before, current)?.into_iter();
            let new = changes.filter(|(_, (before, _))| before.is_empty());
            let new = new.map(|(path, _)| path);
            names.extend(new.filter(|path| !patches.contains(path)));
        }
        Ok(names)
    }

    /// Lists the files in all patches, also in the ones that Git has applied.
    fn paths_in_patches(&self) -> Result<BTreeSet<PathBuf>, Error> {
        let folder = self.git_folder().join(FOLDER);
        let read = |name: &str| read_if_exists(&folder.join(name));
        let number = |name: &str| -> Result<usize, Error> {
            let text = read(name)?.unwrap_or_default();
            Ok(String::from_utf8_lossy(&text).trim().parse().unwrap_or(0))
        };
        // The emails can contain encoded text. Git has decoded only the current patch.
        let current = read("patch")?.unwrap_or_default();
        let mut all = current.clone();
        let next = number("next")?;
        let numbers = 1..=number(LAST_NUMBER)?;
        for number in numbers.filter(|number| *number != next) {
            all.push(b'\n');
            all.extend(read(&format!("{number:04}"))?.unwrap_or_default());
        }
        // The user can select another folder for the files. Git quotes each option.
        let options = read("apply-opt")?.unwrap_or_default();
        let options = String::from_utf8_lossy(&options).into_owned();
        let options: Vec<_> = options.split('\'').skip(1).step_by(2).collect();
        for patches in [all, current] {
            let call = self.call(["apply", "--numstat", "-z", "--whitespace=nowarn"]);
            match call.args(&options).input(patches).output() {
                Ok(output) => return Ok(paths_in_numbers(&output)),
                Err(Error::Command { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(BTreeSet::new())
    }
}

/// Reads records such as `1<TAB>0<TAB>src/main.rs<NUL>`.
fn paths_in_numbers(output: &[u8]) -> BTreeSet<PathBuf> {
    let mut paths = Vec::new();
    for record in output.split_inclusive(|byte| *byte == 0) {
        let path = record.splitn(3, |byte| *byte == b'\t').nth(2);
        paths.extend_from_slice(path.unwrap_or_default());
    }
    parse_paths(&paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Control,
        testing::{TestRepository, proceed, skip, undo},
    };

    /// Applies three patches. Git stops at the second one.
    fn stopped_at_the_second_patch() -> TestRepository {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Start");
        test.git(&["switch", "--create", "feature"]);
        test.commit_file("b.txt", "", "First");
        test.commit_file("a.txt", "two\n", "Second");
        test.commit_file("c.txt", "", "Third");
        test.git(&["switch", "main"]);
        test.commit_file("a.txt", "three\n", "Change the same line");
        let patches = test.beside("patches");
        let text = test.git(&["format-patch", "--stdout", "main..feature"]);
        fs::write(&patches, text).unwrap();
        let call = test.repository().call(["am", "--3way"]).args([&patches]);
        call.output().unwrap_err();
        test
    }

    #[test]
    fn an_undo_removes_all_patches() {
        let test = stopped_at_the_second_patch();
        let repository = test.repository();
        assert!(repository.knows_start_of_patches().unwrap());
        let start = test.tip("main~1");
        let skip = repository.perform(&skip(repository), &Control::default());
        skip.result.unwrap();
        assert_eq!(test.tip("main~2"), start);
        undo(repository).unwrap();
        assert_eq!(test.tip("main"), start);
    }

    #[test]
    fn a_reset_during_the_application_prevents_an_incomplete_undo() {
        for (reset, ends) in [
            (&["reset"][..], skip as fn(&Repository) -> _),
            (&["reset", "--hard", "HEAD~1"], skip),
            (&["reset", "--mixed"], proceed),
        ] {
            let test = stopped_at_the_second_patch();
            let repository = test.repository();
            test.git(reset);
            assert!(!repository.knows_start_of_patches().unwrap(), "{reset:?}");
            test.write("a.txt", "resolved\n");
            test.git(&["add", "a.txt"]);
            let end = repository.perform(&ends(repository), &Control::default());
            end.result.unwrap();
            assert_eq!(repository.journal().unwrap(), [], "{reset:?}");
        }
    }

    #[test]
    fn a_path_can_contain_a_tab() {
        let paths = paths_in_numbers(b"1\t0\ta\tb.txt\0-\t-\timage.png\0");
        assert_eq!(paths, ["a\tb.txt", "image.png"].map(PathBuf::from).into());
    }
}
