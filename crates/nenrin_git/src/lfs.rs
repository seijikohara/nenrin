//! Files in Git LFS. Git contains only a pointer to the content of such a file.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    path::{Path, PathBuf},
};

use crate::{
    Error, Oid, Repository,
    journal::object_list,
    snapshot::{OURS, THEIRS, conflicts},
};

/// The start of every pointer.
const FIRST_LINE: &str = "version https://git-lfs.github.com/spec/v1";
/// The start of the line with the hash of the content.
const HASH_START: &str = "oid sha256:";
/// The number of digits of the hash.
const HASH_LENGTH: usize = 64;
/// The start of the line with the size of the content.
const SIZE_START: &str = "size ";
/// The start of a line with the hash of an extension.
const EXTENSION_START: &str = "ext-";
/// The number of bytes of the longest pointer. Git LFS has the same limit.
const MAX_POINTER_LENGTH: usize = 1024;

/// The content of a file that Git LFS stores.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LfsFile {
    /// The SHA-256 hash.
    pub hash: String,
    /// The number of bytes.
    pub size: u64,
}

impl LfsFile {
    /// Reads the lines of a pointer. Returns `None` for another text.
    pub(crate) fn parse<'a>(lines: impl IntoIterator<Item = &'a [u8]>) -> Option<Self> {
        let mut lines = lines.into_iter().map(|line| std::str::from_utf8(line).ok());
        if lines.next()?? != FIRST_LINE {
            return None;
        }
        let (mut hash, mut size) = (None, None);
        for line in lines {
            let line = line?;
            if let Some(text) = line.strip_prefix(HASH_START) {
                hash = Some(text).filter(|text| is_hash(text)).map(str::to_owned);
            } else if let Some(text) = line.strip_prefix(SIZE_START) {
                size = text.parse().ok();
            } else if !line.starts_with(EXTENSION_START) {
                return None;
            }
        }
        Some(Self {
            hash: hash?,
            size: size?,
        })
    }
}

impl Repository {
    /// Returns both versions of a file with a conflict if at least one of them is in Git
    /// LFS. The current branch has the first one.
    ///
    /// # Errors
    ///
    /// Returns an error if Git cannot read the index.
    pub fn lfs_files_in_conflict(
        &self,
        path: &Path,
    ) -> Result<Option<[Option<LfsFile>; 2]>, Error> {
        let mut conflicts = conflicts(&self.unmerged_entries()?);
        let entries = conflicts.remove(path).unwrap_or_default();
        let version = |stage: u8| entries.iter().find(|entry| entry.stage == stage);
        let versions = [OURS, THEIRS].map(|stage| version(stage).map(|entry| entry.id));
        let mut files = self.lfs_files(&versions.into_iter().flatten().collect())?;
        let versions = versions.map(|id| files.remove(&id?));
        Ok(versions.iter().any(Option::is_some).then_some(versions))
    }

    /// Returns [`Error::NotPossible`] if Git LFS cannot supply the content of files.
    ///
    /// Git deletes the current version of a file before it asks Git LFS for the other one.
    /// The command `git lfs prune` deletes content that no commit contains.
    pub(crate) fn check_lfs_files(&self, files: &BTreeMap<PathBuf, Oid>) -> Result<(), Error> {
        let pointers = self.lfs_files(&files.values().copied().collect())?;
        for (path, id) in files {
            let Some(file) = pointers.get(id) else {
                continue;
            };
            if self.stored_file(file).exists() {
                continue;
            }
            // Git LFS can download the content, or it can use another folder.
            let mut option = OsString::from("--path=");
            option.push(path);
            let id = id.to_string();
            let call = self.call(["cat-file", "--filters"]).args([option]);
            match call.args([&id]).output_up_to(0) {
                Ok(_) => {}
                Err(Error::Command { message, .. }) => {
                    return Err(Error::NotPossible(format!(
                        "Git LFS cannot read the content of {}, so nothing changed. {message}",
                        path.display()
                    )));
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Returns the usual path of the content in the folder of Git LFS.
    fn stored_file(&self, file: &LfsFile) -> PathBuf {
        let folder = self.common_folder().join("lfs/objects");
        let hash = &file.hash;
        folder.join(&hash[..2]).join(&hash[2..4]).join(hash)
    }

    /// Finds the pointers of Git LFS among files.
    fn lfs_files(&self, ids: &BTreeSet<Oid>) -> Result<BTreeMap<Oid, LfsFile>, Error> {
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let call = self.call(["cat-file", "--batch-check=%(objectname) %(objectsize)"]);
        let sizes = call.input(object_list(ids)).text()?;
        let small: BTreeSet<Oid> = sizes
            .lines()
            .filter_map(|line| {
                let (id, size) = line.split_once(' ')?;
                let is_small = size.parse::<usize>().ok()? <= MAX_POINTER_LENGTH;
                is_small.then(|| id.parse().ok())?
            })
            .collect();
        if small.is_empty() {
            return Ok(BTreeMap::new());
        }
        let call = self
            .call(["cat-file", "--batch"])
            .input(object_list(&small));
        let command = call.display();
        let output = call.output()?;
        read_pointers(&output).ok_or(Error::UnknownOutput { command })
    }
}

/// Reads the output of `git cat-file --batch`: a line such as `<hash> blob 130`, the
/// content, and a line break for each file.
fn read_pointers(mut output: &[u8]) -> Option<BTreeMap<Oid, LfsFile>> {
    let mut files = BTreeMap::new();
    while !output.is_empty() {
        let end = output.iter().position(|byte| *byte == b'\n')?;
        let mut header = std::str::from_utf8(&output[..end]).ok()?.split(' ');
        let id = header.next()?.parse().ok()?;
        let length: usize = header.nth(1)?.parse().ok()?;
        let (content, rest) = output[end + 1..].split_at_checked(length)?;
        let content = content.strip_suffix(b"\n").unwrap_or(content);
        if let Some(file) = LfsFile::parse(content.split(|byte| *byte == b'\n')) {
            files.insert(id, file);
        }
        output = rest.strip_prefix(b"\n")?;
    }
    Some(files)
}

fn is_hash(text: &str) -> bool {
    text.len() == HASH_LENGTH && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}
