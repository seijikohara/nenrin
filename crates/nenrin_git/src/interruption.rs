//! The operation that Git interrupted, and that waits for the user.

use std::{
    collections::BTreeSet,
    fs,
    hash::{DefaultHasher, Hash as _, Hasher as _},
    io,
    os::unix::fs::MetadataExt as _,
    path::Path,
    time::UNIX_EPOCH,
};

use serde::{Deserialize, Serialize};

use crate::{
    Control, Error, Oid, Repository,
    change::AUTOSTASH_MESSAGE,
    journal::now,
    snapshot::{Snapshot, StashRecord},
};

/// The files that change with every step of an interrupted operation.
const STEP_FILES: [&str; 8] = [
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "rebase-merge/done",
    "rebase-apply/next",
    // The number does not identify a patch from an email.
    "rebase-apply/author-script",
    "rebase-apply/final-commit",
    "sequencer/todo",
];

/// A number that identifies the commit at which an interrupted operation waits. The
/// next commit, and every other operation, has another number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepId(u64);

/// The identity of the file or the folder in which Git keeps an interrupted operation.
///
/// Git creates it once at the start of the operation, and deletes it at the end. The same
/// operation has another mark after an abort and a new start.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Mark {
    inode: u64,
    /// The time of the creation in seconds since 1970, and the nanoseconds.
    created_at: (u64, u32),
}

impl Mark {
    /// Returns `None` if the file does not exist.
    fn read(path: &Path) -> io::Result<Option<Self>> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let time = metadata.created()?.duration_since(UNIX_EPOCH);
        let time = time.unwrap_or_default();
        Ok(Some(Self {
            inode: metadata.ino(),
            created_at: (time.as_secs(), time.subsec_nanos()),
        }))
    }
}

/// The kind of an interrupted operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) enum InterruptionKind {
    Merge,
    Rebase,
    CherryPick,
    Revert,
    /// The application of patches from emails with `git am`.
    Patches,
}

impl InterruptionKind {
    /// Returns the name of the Git command.
    pub fn command(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Rebase => "rebase",
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
            Self::Patches => "am",
        }
    }

    /// Returns the name for the user.
    pub fn label(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Rebase => "rebase",
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
            Self::Patches => "application of patches",
        }
    }
}

/// The file with the commit before the copy or the reversal of several commits.
const SEQUENCE_START: &str = "sequencer/head";
/// The name of the commit with the changes that a merge put aside.
const MERGE_AUTOSTASH: &str = "MERGE_AUTOSTASH";
/// The files with the changes that a rebase put aside.
const REBASE_AUTOSTASHES: [&str; 2] = ["rebase-merge/autostash", "rebase-apply/autostash"];

/// An interrupted operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Interruption {
    pub kind: InterruptionKind,
    /// A text that is the same in all steps of the operation. It contains [`Self::start`]
    /// or the commit that Git combines with the branch. A rebase has both.
    pub identity: String,
    /// The mark is `None` if Git keeps the operation in no file of its own.
    pub mark: Option<Mark>,
    /// Whether Git can continue and abort the operation. A run that ends early can
    /// leave only a part of the files that Git needs.
    pub is_usable: bool,
    /// Whether Git stopped at a commit. Otherwise Git refused to apply the next
    /// commit of a sequence.
    pub has_commit: bool,
    /// The current commit.
    pub head: Option<Oid>,
    /// The commit before the operation, if Git recorded it. Git records no commit for a
    /// merge and for the copy or the reversal of a single commit. It moves the branch only
    /// at the end of these operations.
    pub start: Option<Oid>,
    /// The content of [`STEP_FILES`].
    step: Vec<Option<String>>,
}

impl Interruption {
    pub fn step_id(&self) -> StepId {
        let mut hasher = DefaultHasher::new();
        (self.kind, &self.identity, self.head, &self.step).hash(&mut hasher);
        StepId(hasher.finish())
    }
}

impl Repository {
    /// Returns the operation that waits for the user in this working tree.
    pub(crate) fn interruption(&self) -> Result<Option<Interruption>, Error> {
        let exists = |name: &str| self.git_folder().join(name).exists();
        let sequence = self.step_text("sequencer/todo")?.unwrap_or_default();
        // A rebase uses the other files for its steps, so it comes first.
        let kind = if exists("rebase-apply/applying") {
            InterruptionKind::Patches
        } else if exists("rebase-merge") || exists("rebase-apply") {
            InterruptionKind::Rebase
        } else if sequence.starts_with("pick") || self.step_text("CHERRY_PICK_HEAD")?.is_some() {
            InterruptionKind::CherryPick
        } else if sequence.starts_with("revert") || self.step_text("REVERT_HEAD")?.is_some() {
            InterruptionKind::Revert
        } else if exists("MERGE_HEAD") {
            InterruptionKind::Merge
        } else {
            return Ok(None);
        };
        let mark = match kind {
            InterruptionKind::Rebase if exists("rebase-merge") => "rebase-merge",
            InterruptionKind::Rebase | InterruptionKind::Patches => "rebase-apply",
            InterruptionKind::Merge => "MERGE_HEAD",
            // The other files change with every commit of a sequence.
            _ if exists("sequencer") => "sequencer",
            // The storage format `reftable` has no files for single commits.
            _ if self.has_reftable() => "MERGE_MSG",
            InterruptionKind::CherryPick => "CHERRY_PICK_HEAD",
            InterruptionKind::Revert => "REVERT_HEAD",
        };
        let names: &[&str] = match kind {
            InterruptionKind::Rebase if exists("rebase-merge") => {
                &["rebase-merge/orig-head", "rebase-merge/onto"]
            }
            InterruptionKind::Rebase => &["rebase-apply/orig-head", "rebase-apply/onto"],
            InterruptionKind::Patches => &["rebase-apply/last", "ORIG_HEAD"],
            // The other files change with every commit of a sequence.
            _ if exists(SEQUENCE_START) => &[SEQUENCE_START],
            InterruptionKind::Merge => &["MERGE_HEAD"],
            InterruptionKind::CherryPick => &["CHERRY_PICK_HEAD"],
            InterruptionKind::Revert => &["REVERT_HEAD"],
        };
        let start = match kind {
            InterruptionKind::Rebase => names.first(),
            InterruptionKind::Patches => names.last(),
            _ => names.first().filter(|name| **name == SEQUENCE_START),
        };
        let start = start.map(|name| self.step_text(name)).transpose()?;
        let needed: &[&str] = match kind {
            InterruptionKind::Rebase if exists("rebase-merge") => &[
                "rebase-merge/head-name",
                "rebase-merge/onto",
                "rebase-merge/orig-head",
                "rebase-merge/git-rebase-todo",
            ],
            InterruptionKind::Rebase => &[
                "rebase-apply/head-name",
                "rebase-apply/onto",
                "rebase-apply/orig-head",
                "rebase-apply/next",
            ],
            InterruptionKind::Patches => &["rebase-apply/next", "rebase-apply/last"],
            _ if exists("sequencer") => &[SEQUENCE_START, "sequencer/todo"],
            _ => &[],
        };
        let texts = |names: &[&str]| -> Result<Vec<_>, Error> {
            names.iter().map(|name| self.step_text(name)).collect()
        };
        Ok(Some(Interruption {
            kind,
            identity: texts(names)?
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" "),
            mark: Mark::read(&self.git_folder().join(mark))?,
            is_usable: needed.iter().all(|name| exists(name)),
            has_commit: match kind {
                InterruptionKind::CherryPick => self.step_text("CHERRY_PICK_HEAD")?.is_some(),
                InterruptionKind::Revert => self.step_text("REVERT_HEAD")?.is_some(),
                _ => true,
            },
            head: self.head()?.commit(),
            start: start.flatten().and_then(|id| id.parse().ok()),
            step: texts(&STEP_FILES)?,
        }))
    }

    /// Returns whether an interrupted operation started in the state `before`. The user can
    /// end an operation, work on, and start the same operation again.
    pub(crate) fn has_start(
        &self,
        interruption: &Interruption,
        before: &Snapshot,
    ) -> Result<bool, Error> {
        if interruption.start.or(interruption.head) != before.head.commit {
            return Ok(false);
        }
        // Without these changes, Git accepts no other changes in the files that it writes.
        match self.autostash()? {
            Some(id) => self.contains_changes(id, before, &BTreeSet::new()),
            None => Ok(true),
        }
    }

    /// Ends the interrupted operation without a change of the files and of the
    /// current commit. The changes that Git put aside become a stash.
    ///
    /// The function also removes the rest of an operation that is not complete
    /// enough for [`Self::interruption`]. Such a rest would block the next
    /// operation, or it would hide the changes.
    pub(crate) fn leave_interruption(&self) -> Result<(), Error> {
        let quit = |command: &str| {
            // The user cannot stop this run, so no hook must block it.
            self.call(["-c", "core.hooksPath=/dev/null", command, "--quit"])
                .run(&Control::default())
                .map(drop)
        };
        // A rebase that ends can leave the commit that it was applying. Git calls
        // the rest a cherry-pick.
        let mut previous = None;
        while let Some(Interruption { kind, .. }) = self.interruption()? {
            if previous.replace(kind) == Some(kind) {
                break;
            }
            quit(kind.command())?;
        }
        if self.git_folder().join("sequencer").exists() {
            quit(InterruptionKind::CherryPick.command())?;
        }
        if self.step_text(MERGE_AUTOSTASH)?.is_some() {
            quit(InterruptionKind::Merge.command())?;
        }
        Ok(())
    }

    /// Returns the commit with the uncommitted changes that Git puts back at the end
    /// of the interrupted operation.
    pub(crate) fn autostash(&self) -> Result<Option<Oid>, Error> {
        for name in REBASE_AUTOSTASHES.iter().chain(&[MERGE_AUTOSTASH]) {
            if let Some(id) = self.step_text(name)? {
                return Ok(id.parse().ok());
            }
        }
        Ok(None)
    }

    /// Adds changes that Git put aside to the stashes, unless the working tree
    /// contains them. An abort that ends early can forget the changes.
    pub(crate) fn keep_autostash(&self, id: Oid) -> Result<(), Error> {
        if self.stash_records()?.iter().any(|record| record.id == id) {
            return Ok(());
        }
        let own = self.paths([
            "diff-tree",
            "-r",
            "-z",
            "--name-only",
            &format!("{id}^1"),
            &id.to_string(),
        ])?;
        let different = self.paths(["diff", "-z", "--name-only", &id.to_string()])?;
        if own.is_disjoint(&different) {
            return Ok(());
        }
        self.store_stash(&StashRecord {
            id,
            message: AUTOSTASH_MESSAGE.to_owned(),
            stored_at: now(),
        })
    }

    /// Returns whether an abort returns to the commit before the operation. Git
    /// refuses to move the branch if the current commit is not the last one that
    /// Git itself recorded. For a single commit, Git records nothing, and it never
    /// moves the branch. `start` is the commit before the operation.
    pub(crate) fn is_reversible(
        &self,
        interruption: &Interruption,
        start: Option<Oid>,
    ) -> Result<bool, Error> {
        let file = match interruption.kind {
            InterruptionKind::Rebase => return Ok(true),
            InterruptionKind::Patches => "rebase-apply/abort-safety",
            _ => "sequencer/abort-safety",
        };
        Ok(match self.step_text(file)? {
            Some(expected) => Some(expected) == interruption.head.map(|id| id.to_string()),
            None => interruption.head == start,
        })
    }

    /// Reads a file with the progress of an operation.
    fn step_text(&self, name: &str) -> Result<Option<String>, Error> {
        if let Some(content) = read_if_exists(&self.git_folder().join(name))? {
            return Ok(Some(String::from_utf8_lossy(&content).trim().to_owned()));
        }
        // The storage format `reftable` has no files for single commits.
        if !name.contains('/') && self.has_reftable() {
            return self
                .call(["rev-parse", "--quiet", "--verify", name])
                .text_if_found();
        }
        Ok(None)
    }

    /// Returns whether Git keeps the branches in the storage format `reftable`.
    fn has_reftable(&self) -> bool {
        self.common_folder().join("reftable").exists()
    }

    /// Returns whether the user searches for a faulty commit with `git bisect`.
    pub(crate) fn is_bisecting(&self) -> bool {
        self.git_folder().join("BISECT_LOG").exists()
    }
}

pub(crate) fn read_if_exists(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(content) => Ok(Some(content)),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;
    use crate::testing::TestRepository;

    /// Creates a repository with another storage format for the branches.
    fn create(test: &TestRepository, format: &str) -> Repository {
        let path = test.beside(format);
        let option = format!("--ref-format={format}");
        test.git(&["init", &option, &path.to_string_lossy()]);
        Repository::open(test.repository().git(), &path).unwrap()
    }

    /// Starts an operation that has a conflict.
    fn conflict(format: &str, arguments: &[&str]) -> (TestRepository, Repository) {
        let test = TestRepository::new();
        let repository = create(&test, format);
        let path = repository.root();
        let commit = |content: &str| {
            fs::write(path.join("a.txt"), content).unwrap();
            test.git_in(path, &["add", "--all"]);
            test.git_in(path, &["commit", "--message", content]);
        };
        commit("start");
        test.git_in(path, &["switch", "--create", "feature"]);
        commit("feature");
        test.git_in(path, &["switch", "main"]);
        commit("main");
        assert_eq!(repository.interruption().unwrap(), None);
        repository.call(arguments).output().unwrap_err();
        (test, repository)
    }

    #[test]
    fn finds_the_kind_in_all_storage_formats() {
        use InterruptionKind::{CherryPick, Merge, Rebase, Revert};
        for format in ["files", "reftable"] {
            for (kind, arguments) in [
                (Merge, &["merge", "feature"][..]),
                (Rebase, &["rebase", "feature"]),
                (Rebase, &["rebase", "--apply", "feature"]),
                (CherryPick, &["cherry-pick", "feature"]),
                (CherryPick, &["cherry-pick", "feature", "feature~1"]),
                (Revert, &["revert", "--no-edit", "HEAD~1"]),
            ] {
                let (_test, repository) = conflict(format, arguments);
                let interruption = repository.interruption().unwrap().unwrap();
                assert_eq!(interruption.kind, kind, "{format} {arguments:?}");
                let start = repository.resolve("main").unwrap();
                let has_start = kind == Rebase || arguments.contains(&"feature~1");
                let expected = has_start.then_some(start);
                assert_eq!(interruption.start, expected, "{format} {arguments:?}");
                assert!(!interruption.identity.is_empty(), "{format} {arguments:?}");
                let status = repository.status().unwrap();
                assert!(status.in_progress.is_some(), "{format} {arguments:?}");
                assert_eq!(status.step, Some(interruption.step_id()));
                let abort = [kind.command(), "--abort"];
                repository.call(abort).output().unwrap();
                assert_eq!(repository.interruption().unwrap(), None);
            }
        }
    }

    /// Checks that the mark stays the same until the operation ends, and that the same
    /// operation has another mark after a new start.
    fn check_marks(format: &str) {
        for (arguments, has_second_step) in [
            (&["merge", "feature"][..], false),
            (&["rebase", "--autostash", "feature"], true),
            (&["rebase", "--apply", "--autostash", "feature"], true),
            (&["cherry-pick", "feature"], false),
            (&["cherry-pick", "feature~1", "feature"], true),
            (&["revert", "--no-edit", "HEAD~1"], false),
            (&["revert", "--no-edit", "HEAD~1", "HEAD"], true),
            (&["am", "--3way"], true),
        ] {
            let test = TestRepository::new();
            let repository = create(&test, format);
            let path = repository.root();
            let write = |name: &str, content: &str| fs::write(path.join(name), content).unwrap();
            let commit = |content: &str| {
                write("a.txt", content);
                test.git_in(path, &["commit", "--all", "--message", content]);
            };
            write("other.txt", "other\n");
            write("a.txt", "start\n");
            test.git_in(path, &["add", "--all"]);
            commit("start\n");
            test.git_in(path, &["switch", "--create", "feature"]);
            commit("feature 1\n");
            commit("feature 2\n");
            test.git_in(path, &["switch", "main"]);
            commit("main 1\n");
            commit("main 2\n");
            let patches = format!("--output-directory={}", test.beside("patches").display());
            let patches = test.git_in(path, &["format-patch", &patches, "main..feature"]);
            let command = arguments[0];
            let run = |arguments: &[&str]| {
                let call = repository.call(["-c", "core.editor=true"]);
                call.args(arguments).output().is_ok()
            };
            let start = || {
                let is_rebase = command == "rebase";
                write("other.txt", if is_rebase { "changed\n" } else { "other\n" });
                let patches = patches.lines().filter(|_| command == "am");
                let arguments: Vec<_> = arguments.iter().copied().chain(patches).collect();
                assert!(!run(&arguments), "{format} {arguments:?}");
                repository.interruption().unwrap().unwrap().mark.unwrap()
            };
            let mark = start();
            let check = |step: &str| {
                let end = repository.interruption().unwrap();
                let current = end.and_then(|end| end.mark);
                assert_eq!(current, Some(mark), "{format} {arguments:?}: {step}");
            };
            assert!(run(&["status"]));
            repository.status().unwrap();
            check("status");
            assert!(!run(&[command, "--continue"]));
            check("refused continue");
            write("a.txt", "resolved\n");
            assert!(run(&["add", "a.txt"]));
            check("resolution");
            let hooks = repository.git_folder().join("hooks");
            fs::create_dir_all(&hooks).unwrap();
            let hooks =
                ["pre-commit", "pre-merge-commit", "applypatch-msg"].map(|it| hooks.join(it));
            for hook in &hooks {
                fs::write(hook, "#!/bin/sh\nexit 1\n").unwrap();
                fs::set_permissions(hook, fs::Permissions::from_mode(0o755)).unwrap();
            }
            assert!(!run(&[command, "--continue"]));
            check("failed hook");
            for hook in &hooks {
                fs::remove_file(hook).unwrap();
            }
            assert_eq!(run(&[command, "--continue"]), !has_second_step);
            if has_second_step {
                check("continue");
                let skips = command != "am";
                write("a.txt", "resolved again\n");
                assert!(run(&["add", "a.txt"]));
                check("second resolution");
                run(&[command, if skips { "--skip" } else { "--continue" }]);
            }
            assert_eq!(repository.interruption().unwrap(), None);
            test.git_in(path, &["reset", "--hard"]);
            test.git_in(path, &["checkout", "-B", "main", "feature~2"]);
            commit("main 1\n");
            commit("main 2\n");
            let next = start();
            assert_ne!(next, mark, "{format} {arguments:?}");
            test.git_in(path, &[command, "--abort"]);
            assert_eq!(repository.interruption().unwrap(), None);
            assert_ne!(start(), next, "{format} {arguments:?}");
        }
    }

    #[test]
    fn the_mark_identifies_an_operation() {
        check_marks("files");
    }

    #[test]
    fn the_mark_identifies_an_operation_in_the_storage_format_reftable() {
        check_marks("reftable");
    }

    #[test]
    fn patches_have_another_identity_after_a_commit() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "start\n", "Start");
        test.git(&["switch", "--create", "feature"]);
        test.commit_file("a.txt", "feature\n", "Feature");
        test.git(&["switch", "main"]);
        test.commit_file("a.txt", "main\n", "Main");
        let repository = test.repository();
        let start = || {
            test.start_patches("main..feature");
            let interruption = repository.interruption().unwrap().unwrap();
            assert_eq!(interruption.kind, InterruptionKind::Patches);
            assert_eq!(interruption.start, Some(test.tip("main")));
            test.git(&["am", "--abort"]);
            interruption.identity
        };
        let first = start();
        assert_eq!(start(), first);
        test.commit_file("b.txt", "later\n", "Later work");
        assert_ne!(start(), first);
    }
}
