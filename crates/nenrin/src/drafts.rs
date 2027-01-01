//! The texts that the user wrote, but that no commit and no file contains yet.
//!
//! The app has at most one draft for each worktree. A file keeps the drafts until the
//! next start.

use std::{
    collections::BTreeMap,
    fs,
    io::{self, BufWriter, Write},
    os::unix::fs::DirBuilderExt as _,
    path::{Path, PathBuf},
};

use nenrin_git::{Oid, Operation};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

/// The path of the file in the home folder.
const FILE: &str = "Library/Application Support/Nenrin/drafts.json";
/// A text can be confidential, so other users have no access.
const FOLDER_MODE: u32 = 0o700;

/// The versions of a file with a conflict in the index: the common ancestor, "ours", and
/// "theirs". Another conflict in the same file has other versions.
pub type ConflictId = [Option<Oid>; 3];

/// The texts that the user wrote in a worktree.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    /// The message for the next new commit.
    pub message: String,
    /// The changed message of an existing commit.
    pub amended: Option<AmendedMessage>,
    /// The edited texts for files with conflicts. An older version of the app wrote none.
    #[serde(default)]
    pub results: BTreeMap<PathBuf, EditedResult>,
    /// The edited texts whose conflicts ended. The user copies or discards them.
    #[serde(default)]
    pub kept: Vec<KeptText>,
}

/// A text that replaces the content of a file with conflicts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditedResult {
    /// The conflict that the text resolves. An older version of the app did not write it.
    #[serde(default)]
    pub conflict: Option<ConflictId>,
    /// The content of the file on the disk when the user started.
    pub original: String,
    /// The text in the editor, which has neither a byte order mark nor carriage returns.
    pub text: String,
}

/// An edited text that no conflict needs any more.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptText {
    /// The file that had the conflict.
    pub path: PathBuf,
    pub text: String,
}

/// A message that replaces the message of a commit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AmendedMessage {
    /// The commit before the change. The message does not fit another commit.
    pub id: Oid,
    pub message: String,
}

/// Returns whether the operation discards the edited results. The user agreed to the loss.
///
/// The end of a search for a faulty commit has no step. It asks nothing and keeps the
/// conflicts, so the results stay.
pub fn discards_results(operation: &Operation) -> bool {
    matches!(operation, Operation::Abort { step: Some(_) })
}

/// The drafts for the folders of the worktrees.
#[derive(Debug, Default)]
pub struct Drafts {
    /// `None` means that the drafts disappear with the app.
    file: Option<PathBuf>,
    drafts: BTreeMap<PathBuf, Draft>,
    /// The file does not contain the latest drafts, because the app cannot write it.
    is_unsaved: bool,
    /// The file contains texts that the app cannot read. It needs another name before
    /// the app writes a new file.
    is_unreadable: bool,
}

/// Returns the file of the app. `None` means that the user has no home folder.
pub fn file() -> Option<PathBuf> {
    Some(std::env::home_dir()?.join(FILE))
}

impl Draft {
    /// Returns whether the user wrote no text.
    fn is_empty(&self) -> bool {
        self.message.trim().is_empty()
            && self.amended.is_none()
            && self.results.is_empty()
            && self.kept.is_empty()
    }
}

impl Drafts {
    /// Reads the drafts, and saves all changes to the same file.
    ///
    /// The app starts without drafts if the file is not readable. The file then gets
    /// another name, so the next change does not replace it.
    pub fn open(file: PathBuf) -> Self {
        let mut is_unreadable = false;
        let drafts = read(&file).unwrap_or_else(|error| {
            let path = file.display();
            log::error!("the texts in {path} are not readable: {error}");
            if let Err(error) = set_aside(&file) {
                log::error!("the file {path} keeps its name: {error}");
                is_unreadable = true;
            }
            BTreeMap::new()
        });
        Self {
            file: Some(file),
            drafts,
            is_unsaved: false,
            is_unreadable,
        }
    }

    /// Returns whether no worktree has a draft.
    pub fn is_empty(&self) -> bool {
        self.drafts.is_empty()
    }

    /// Returns the draft for a worktree.
    pub fn get(&self, worktree: &Path) -> Option<&Draft> {
        self.drafts.get(worktree)
    }

    /// Returns whether `draft` is the known draft for a worktree.
    pub fn has(&self, worktree: &Path, draft: &Draft) -> bool {
        self.drafts.get(worktree) == Some(draft).filter(|draft| !draft.is_empty())
    }

    /// Replaces the draft for a worktree. A draft without a text removes it.
    ///
    /// # Errors
    ///
    /// The function fails if the file is not writable, or if an unreadable file
    /// cannot get another name. The draft then stays only until the end of the app.
    /// The next call tries again, also with the same draft.
    pub fn set(&mut self, worktree: &Path, draft: Draft) -> io::Result<()> {
        if !self.has(worktree, &draft) {
            self.is_unsaved = true;
            if draft.is_empty() {
                self.drafts.remove(worktree);
            } else {
                self.drafts.insert(worktree.to_owned(), draft);
            }
        }
        if self.is_unsaved
            && let Some(file) = &self.file
        {
            if self.is_unreadable {
                set_aside(file)?;
                self.is_unreadable = false;
            }
            self.write(file)?;
        }
        self.is_unsaved = false;
        Ok(())
    }

    /// Replaces the file in one step, so a crash leaves a complete file.
    fn write(&self, file: &Path) -> io::Result<()> {
        let folder = create_folder(file)?;
        // Only the user can read the new file. The rename keeps this permission.
        let new = NamedTempFile::new_in(folder)?;
        write_to(&new, &self.drafts)?;
        new.persist(file)?;
        Ok(())
    }
}

/// Creates the folder of a file in the data of the app, and returns the folder.
///
/// # Errors
///
/// The function fails if the user has no permission for the folder.
pub fn create_folder(file: &Path) -> io::Result<&Path> {
    let folder = file.parent().unwrap_or(Path::new("/"));
    fs::DirBuilder::new()
        .recursive(true)
        .mode(FOLDER_MODE)
        .create(folder)?;
    Ok(folder)
}

/// Writes the drafts with few calls. The library writes each part of a text on its own,
/// and the window waits for the end.
fn write_to(output: impl Write, drafts: &BTreeMap<PathBuf, Draft>) -> io::Result<()> {
    let mut output = BufWriter::new(output);
    serde_json::to_writer(&mut output, drafts)?;
    // Without this call, a failure would stay unknown.
    output.flush()
}

fn read(file: &Path) -> io::Result<BTreeMap<PathBuf, Draft>> {
    let content = match fs::read(file) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => return Err(error),
    };
    Ok(serde_json::from_slice(&content)?)
}

/// Gives a file a name that no other file has, such as `drafts.damaged-2.json`.
fn set_aside(file: &Path) -> io::Result<()> {
    let mut name = file.with_extension("damaged.json");
    let mut number = 1;
    while fs::symlink_metadata(&name).is_ok() {
        number += 1;
        name = file.with_extension(format!("damaged-{number}.json"));
    }
    match fs::rename(file, name) {
        // The user can have moved the file in the meantime.
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn draft(message: &str) -> Draft {
        Draft {
            message: message.to_owned(),
            ..Draft::default()
        }
    }

    #[test]
    fn the_next_start_has_the_messages() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("Nenrin/drafts.json");
        let (first, second) = (Path::new("/work/first"), Path::new("/work/second"));

        let mut drafts = Drafts::open(file.clone());
        assert_eq!(drafts.get(first), None);
        let both = Draft {
            message: "Fix “é”\n\nThe reason".to_owned(),
            amended: Some(AmendedMessage {
                id: "1".repeat(40).parse().unwrap(),
                message: "Better".to_owned(),
            }),
            results: BTreeMap::from([(
                PathBuf::from("src/é.rs"),
                EditedResult {
                    conflict: Some([None, Some("2".repeat(40).parse().unwrap()), None]),
                    original: "\u{feff}one\r\n".to_owned(),
                    text: "two\n".to_owned(),
                },
            )]),
            kept: vec![KeptText {
                path: PathBuf::from("a.txt"),
                text: "three\n".to_owned(),
            }],
        };
        drafts.set(first, both.clone()).unwrap();
        drafts.set(second, draft("Add a file")).unwrap();
        drafts.set(second, draft(" \n")).unwrap();

        let drafts = Drafts::open(file.clone());
        assert_eq!(drafts.get(first), Some(&both));
        assert_eq!(drafts.get(second), None, "an empty message is no message");
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&file), 0o600);
        assert_eq!(mode(file.parent().unwrap()), FOLDER_MODE);
        // No temporary file stays.
        assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 1);
    }

    /// Counts the calls that a file would receive.
    #[derive(Default)]
    struct Output {
        calls: usize,
        bytes: usize,
        /// The size of the disk.
        limit: Option<usize>,
    }

    impl Write for &mut Output {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self
                .limit
                .is_some_and(|limit| self.bytes + bytes.len() > limit)
            {
                return Err(io::ErrorKind::StorageFull.into());
            }
            self.calls += 1;
            self.bytes += bytes.len();
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_long_text_needs_few_calls() {
        // JSON writes each end of a line in two characters.
        let text = "a line with \"quotes\"\n".repeat(10_000);
        let drafts = BTreeMap::from([(PathBuf::from("/work"), draft(&text))]);
        let mut output = Output::default();
        write_to(&mut output, &drafts).unwrap();
        assert!(output.bytes > text.len());
        assert!(output.calls < 100, "{} calls", output.calls);
    }

    #[test]
    fn a_full_disk_is_an_error() {
        let drafts = BTreeMap::from([(PathBuf::from("/work"), draft("Add a file"))]);
        let mut output = Output {
            limit: Some(1),
            ..Output::default()
        };
        // The text is shorter than a buffer, so only the last call can fail.
        let error = write_to(&mut output, &drafts).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
    }

    #[test]
    fn a_file_of_an_older_version_is_readable() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("drafts.json");
        fs::write(&file, r#"{"/work":{"message":"Text","amended":null}}"#).unwrap();
        let drafts = Drafts::open(file);
        assert_eq!(drafts.get(Path::new("/work")), Some(&draft("Text")));
    }

    #[test]
    fn a_damaged_file_gets_another_name() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("drafts.json");
        fs::write(&file, "{\"/work\":").unwrap();
        let mut drafts = Drafts::open(file.clone());
        drafts.set(Path::new("/work"), draft("New")).unwrap();
        let drafts = Drafts::open(file);
        assert_eq!(drafts.get(Path::new("/work")), Some(&draft("New")));
        let damaged = fs::read_to_string(folder.path().join("drafts.damaged.json"));
        assert_eq!(damaged.unwrap(), "{\"/work\":");
    }

    #[test]
    fn a_file_without_access_gets_another_name() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("drafts.json");
        fs::write(&file, "Old").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
        let mut drafts = Drafts::open(file.clone());
        drafts.set(Path::new("/work"), draft("New")).unwrap();
        let drafts = Drafts::open(file);
        assert_eq!(drafts.get(Path::new("/work")), Some(&draft("New")));
        let damaged = folder.path().join("drafts.damaged.json");
        fs::set_permissions(&damaged, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(fs::read_to_string(damaged).unwrap(), "Old");
    }

    #[test]
    fn a_second_damaged_file_does_not_replace_the_first_one() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("drafts.json");
        for content in ["first", "second", "third"] {
            fs::write(&file, content).unwrap();
            Drafts::open(file.clone());
        }
        for (name, content) in [
            ("drafts.damaged.json", "first"),
            ("drafts.damaged-2.json", "second"),
            ("drafts.damaged-3.json", "third"),
        ] {
            let damaged = fs::read_to_string(folder.path().join(name));
            assert_eq!(damaged.unwrap(), content);
        }
    }

    #[test]
    fn a_file_without_another_name_keeps_its_content() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("drafts.json");
        fs::write(&file, "Old").unwrap();
        let set_mode = |mode| {
            fs::set_permissions(folder.path(), fs::Permissions::from_mode(mode)).unwrap();
        };
        // The app can read the file, but not rename it.
        set_mode(0o500);
        let mut drafts = Drafts::open(file.clone());
        assert!(drafts.set(Path::new("/work"), draft("New")).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "Old");

        set_mode(0o700);
        drafts.set(Path::new("/work"), draft("New")).unwrap();
        let damaged = fs::read_to_string(folder.path().join("drafts.damaged.json"));
        assert_eq!(damaged.unwrap(), "Old");
        let drafts = Drafts::open(file);
        assert_eq!(drafts.get(Path::new("/work")), Some(&draft("New")));
    }

    #[test]
    fn a_failure_keeps_the_message_in_the_app() {
        let folder = tempfile::tempdir().unwrap();
        // A file is in the place of the folder.
        fs::write(folder.path().join("Nenrin"), "").unwrap();
        let mut drafts = Drafts::open(folder.path().join("Nenrin/drafts.json"));
        assert!(drafts.set(Path::new("/work"), draft("Text")).is_err());
        assert_eq!(drafts.get(Path::new("/work")), Some(&draft("Text")));
    }

    #[test]
    fn the_next_attempt_saves_the_same_message() {
        let folder = tempfile::tempdir().unwrap();
        let block = folder.path().join("Nenrin");
        fs::write(&block, "").unwrap();
        let file = block.join("drafts.json");
        let mut drafts = Drafts::open(file.clone());
        for _ in 0..2 {
            assert!(drafts.set(Path::new("/work"), draft("Text")).is_err());
        }
        fs::remove_file(&block).unwrap();
        drafts.set(Path::new("/work"), draft("Text")).unwrap();
        let drafts = Drafts::open(file);
        assert_eq!(drafts.get(Path::new("/work")), Some(&draft("Text")));
    }
}
