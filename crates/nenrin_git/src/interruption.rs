//! The operation that Git interrupted, and that waits for the user.

use std::{
    collections::BTreeSet,
    fs,
    hash::{DefaultHasher, Hash as _, Hasher as _},
    io,
    path::Path,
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
        if !name.contains('/') && self.common_folder().join("reftable").exists() {
            return self
                .call(["rev-parse", "--quiet", "--verify", name])
                .text_if_found();
        }
        Ok(None)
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
    use super::*;
    use crate::testing::TestRepository;

    /// Starts an operation that has a conflict.
    fn conflict(format: &str, arguments: &[&str]) -> (TestRepository, Repository) {
        let test = TestRepository::new();
        let path = test.beside(format);
        let option = format!("--ref-format={format}");
        test.git(&["init", &option, &path.to_string_lossy()]);
        let commit = |content: &str| {
            fs::write(path.join("a.txt"), content).unwrap();
            test.git_in(&path, &["add", "--all"]);
            test.git_in(&path, &["commit", "--message", content]);
        };
        commit("start");
        test.git_in(&path, &["switch", "--create", "feature"]);
        commit("feature");
        test.git_in(&path, &["switch", "main"]);
        commit("main");
        let repository = Repository::open(test.repository().git(), &path).unwrap();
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
