//! The state before an application of patches from emails.
//!
//! Another program starts `git am`, so the journal does not contain the state before it.
//! Git remembers the commit, and it refuses to start with staged changes or with changes
//! in the files of a patch. Both facts lead back to the complete state.

use std::{
    collections::{BTreeMap, BTreeSet},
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

impl Repository {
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
            before,
        }))
    }

    /// Returns the commit before the first patch and the current commit.
    fn commits_of_patches(&self) -> Result<Option<(Oid, Oid)>, Error> {
        let Some(head) = self.head()?.commit() else {
            return Ok(None);
        };
        // An abort returns to the same commit.
        let start = self
            .call(["rev-parse", "--quiet", "--verify", "ORIG_HEAD^{commit}"])
            .text_if_found()?;
        let Some(start) = start.and_then(|id| id.parse::<Oid>().ok()) else {
            return Ok(None);
        };
        // Other commands, such as a reset, also write the name.
        let ids = [start.to_string(), head.to_string()];
        let ancestor = self.call(["merge-base", "--is-ancestor"]).args(ids);
        Ok(ancestor.text_if_found()?.map(|_| (start, head)))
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

    /// Lists the files in the current patch and in the patches after it.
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
        for number in number("next")? + 1..=number("last")? {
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

    #[test]
    fn a_path_can_contain_a_tab() {
        let paths = paths_in_numbers(b"1\t0\ta\tb.txt\0-\t-\timage.png\0");
        assert_eq!(paths, ["a\tb.txt", "image.png"].map(PathBuf::from).into());
    }
}
