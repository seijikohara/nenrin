//! The file with the operations that the user can undo.

use std::{
    collections::BTreeSet,
    fs::{self, File, TryLockError},
    io::{self, Write as _},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use crate::{
    Error, Oid, Repository,
    change::Change,
    flush::flush,
    interruption::{Interruption, InterruptionKind, Mark, read_if_exists},
    recovery::{ExpectedCommit, Running},
    snapshot::{Footprint, Snapshot},
};

/// The format of the file. A file with another format counts as damaged.
const VERSION: u32 = 1;
/// The number of operations in the file. Older operations disappear.
const MAX_ENTRIES: usize = 100;

/// The permission to change a working tree. Only one thread of all processes has it.
#[derive(Debug)]
pub(crate) struct JournalLock(pub(crate) File);

impl Drop for JournalLock {
    fn drop(&mut self) {
        // The end of the file is not enough. A process that another thread starts has a copy of
        // the file until its program runs, and the copy would keep the lock.
        if let Err(error) = self.0.unlock() {
            log::warn!("Cannot release the list of operations: {error}");
        }
    }
}

/// The operations in a working tree.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Journal {
    version: u32,
    next_id: u64,
    /// The complete operations. The newest is the last. The operations that are
    /// undone follow the other operations.
    pub entries: Vec<Record>,
    /// The operation that Git interrupted.
    pub pending: Option<Pending>,
    /// The operation that runs. It stays in the file if the app ends before the
    /// operation does. Earlier versions of the app do not know the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<Running>,
    /// The operation that ended together with the app while Git waits for the user. It
    /// becomes a complete operation after the end of the interrupted operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unfinished: Option<Running>,
}

/// A complete operation.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Record {
    pub id: u64,
    pub title: String,
    pub commands: Vec<String>,
    /// The time in seconds since 1970.
    pub performed_at: i64,
    pub is_undone: bool,
    /// Whether the app ended before the operation did. The state after the operation is
    /// then the one that the next reading found.
    #[serde(default)]
    pub is_unfinished: bool,
    /// Whether the files in the change leave out the new ones that can be older than the
    /// operation. Earlier versions of the app included them.
    #[serde(default)]
    pub leaves_out_older_files: bool,
    /// Why the operation has no way back. `None` means that the change is known.
    #[serde(default)]
    pub obstacle: Option<String>,
    pub change: Change,
}

/// An operation that started, and whose result is not known yet.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Attempt {
    pub id: u64,
    pub title: String,
    pub commands: Vec<String>,
    /// The time in seconds since 1970.
    pub started_at: i64,
    pub footprint: Footprint,
    /// The paths without a file at which the operation can create files. A run that
    /// ends early can leave files that the index does not contain.
    #[serde(default)]
    pub created: Vec<PathBuf>,
    /// The files that Git did not track before the operation. A folder without a tracked
    /// file is one entry. `None` means that the names are unknown. Earlier versions of the
    /// app did not write them.
    #[serde(default)]
    pub untracked_names: Option<Vec<PathBuf>>,
    /// The commit that the operation leads to. `None` means that it is unknown, or that the
    /// journal contains the files.
    #[serde(default)]
    pub result: Option<ExpectedCommit>,
    pub before: Snapshot,
}

/// An operation that waits for the user.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Pending {
    pub kind: InterruptionKind,
    /// The first versions of the app did not write the mark.
    #[serde(default)]
    pub mark: Option<Mark>,
    /// Whether the app ended during a step. An abort then does not always lead to the state
    /// before the operation.
    #[serde(default)]
    pub had_early_end: bool,
    pub attempt: Attempt,
}

impl Pending {
    /// Returns whether Git still waits for the same operation. The user can end an operation
    /// in a terminal, and start another one. An operation without a mark counts as another
    /// one, because an undo could remove later work.
    pub fn waits_at(&self, interruption: Option<&Interruption>) -> bool {
        interruption
            .is_some_and(|end| end.kind == self.kind && end.mark.is_some() && end.mark == self.mark)
    }
}

impl Default for Journal {
    fn default() -> Self {
        Self {
            version: VERSION,
            next_id: 1,
            entries: Vec::new(),
            pending: None,
            running: None,
            unfinished: None,
        }
    }
}

impl Journal {
    /// Returns the number for a new operation.
    pub fn new_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Returns whether an operation runs, or whether it ended together with the app.
    pub fn has_early_end(&self) -> bool {
        let pending = self.pending.as_ref();
        self.running.is_some()
            || self.unfinished.is_some()
            || pending.is_some_and(|pending| pending.had_early_end)
    }

    /// Adds an operation. The operations that are undone cannot be repeated
    /// afterwards.
    pub fn push(&mut self, record: Record) {
        self.entries.retain(|entry| !entry.is_undone);
        self.entries.push(record);
        let excess = self.entries.len().saturating_sub(MAX_ENTRIES);
        self.entries.drain(..excess);
    }
}

/// Returns the time in seconds since 1970.
pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64)
}

impl Repository {
    /// Returns the folder for the files of this crate.
    pub(crate) fn data_folder(&self) -> io::Result<PathBuf> {
        let folder = self.git_folder().join("nenrin");
        fs::create_dir_all(&folder)?;
        Ok(folder)
    }

    /// Waits until no other thread changes this working tree.
    pub(crate) fn lock_journal(&self) -> Result<JournalLock, Error> {
        let file = File::create(self.data_folder()?.join("lock"))?;
        file.lock()?;
        Ok(JournalLock(file))
    }

    /// Returns `None` if another thread changes this working tree.
    pub(crate) fn try_lock_journal(&self) -> Result<Option<JournalLock>, Error> {
        let file = File::create(self.data_folder()?.join("lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(JournalLock(file))),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error.into()),
        }
    }

    /// Reads the operations. A damaged file counts as empty, because it must not
    /// block new operations.
    pub(crate) fn read_journal(&self) -> Result<Journal, Error> {
        let path = self.git_folder().join("nenrin/journal.json");
        let Some(content) = read_if_exists(&path)? else {
            return Ok(Journal::default());
        };
        match serde_json::from_slice::<Journal>(&content) {
            Ok(journal) if journal.version == VERSION => return Ok(journal),
            Ok(journal) => log::warn!(
                "Ignored {}: the version {} is unknown",
                path.display(),
                journal.version
            ),
            Err(error) => log::warn!("Ignored {}: {error}", path.display()),
        }
        Ok(Journal::default())
    }

    /// Replaces the file in one step, so a crash leaves a complete file.
    pub(crate) fn write_journal(&self, journal: &Journal) -> Result<(), Error> {
        let folder = self.data_folder()?;
        let mut file = NamedTempFile::new_in(&folder)?;
        serde_json::to_writer(&mut file, journal).map_err(io::Error::from)?;
        file.flush()?;
        flush(file.as_file())?;
        file.persist(folder.join("journal.json"))
            .map_err(|error| error.error)?;
        Ok(())
    }

    /// Makes Git treat old objects as new.
    ///
    /// Git deletes objects that nothing refers to and that are older than two
    /// weeks. A commit of a deleted branch can be older. Git keeps everything that
    /// a new object refers to.
    pub(crate) fn renew_objects(&self, objects: &BTreeSet<Oid>) -> Result<(), Error> {
        if objects.is_empty() {
            return Ok(());
        }
        let call = self
            .call(["cat-file", "--batch"])
            .input(object_list(objects));
        let command = call.display();
        let output = call.output()?;
        let mut rest = output.as_slice();
        for _ in objects {
            let (kind, content, next) = split_object(rest).ok_or_else(|| Error::UnknownOutput {
                command: command.clone(),
            })?;
            // Git sets the time of an object that it would write again.
            self.call(["hash-object", "-w", "--literally", "--stdin", "-t", kind])
                .input(content)
                .output()?;
            rest = next;
        }
        Ok(())
    }
}

/// Returns the list of objects in the format that `git cat-file` reads.
pub(crate) fn object_list(objects: &BTreeSet<Oid>) -> String {
    objects.iter().map(|id| format!("{id}\n")).collect()
}

/// Splits the output of `git cat-file --batch` into the type and the content of
/// the first object, and the remaining objects.
fn split_object(output: &[u8]) -> Option<(&str, &[u8], &[u8])> {
    let end = output.iter().position(|byte| *byte == b'\n')?;
    let header = std::str::from_utf8(&output[..end]).ok()?;
    let [_, kind, length] = header.split(' ').collect::<Vec<_>>()[..] else {
        return None;
    };
    let (content, rest) = output[end + 1..].split_at_checked(length.parse().ok()?)?;
    Some((kind, content, rest.strip_prefix(b"\n")?))
}
