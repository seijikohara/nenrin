//! The state of a repository at one time.

use std::{
    collections::BTreeMap,
    panic,
    path::PathBuf,
    thread::{self, ScopedJoinHandle},
};

use nenrin_git::{
    Branch, Error, JournalEntry, Operation, Person, PullMode, Refs, Remote, Repository, Stash,
    Status, WebPages, Worktree,
};

use crate::drafts::ConflictId;

/// Git keeps the addresses of the submodules in this file.
const SUBMODULE_FILE: &str = ".gitmodules";

/// Everything that several parts of the window need to know about a repository.
#[derive(Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub status: Status,
    /// The versions of each file with a conflict. A file can be missing if its conflict
    /// ended during the reading.
    pub conflict_ids: BTreeMap<PathBuf, ConflictId>,
    pub refs: Refs,
    pub remotes: Vec<Remote>,
    pub worktrees: Vec<Worktree>,
    pub stashes: Vec<Stash>,
    /// The operations. The first entry is the latest one.
    pub journal: Vec<JournalEntry>,
    /// The author of new commits. `None` means that Git has no name or address.
    pub identity: Option<Person>,
    /// The full name of the branch that other branches start from, such as
    /// `refs/remotes/origin/main`.
    pub default_branch: Option<String>,
    /// Whether the files of the repository name submodules.
    pub has_submodules: bool,
}

impl Snapshot {
    /// Reads all parts at the same time. The function blocks.
    ///
    /// # Errors
    ///
    /// Returns the first error of Git.
    pub fn read(repository: &Repository) -> Result<Self, Error> {
        thread::scope(|scope| {
            let status = scope.spawn(|| -> Result<_, Error> {
                let status = repository.status()?;
                let has_conflict = status.changes.iter().any(|it| it.conflict.is_some());
                let ids = if has_conflict {
                    repository.conflict_versions()?
                } else {
                    BTreeMap::new()
                };
                Ok((status, ids))
            });
            let refs = scope.spawn(|| repository.refs());
            let remotes = scope.spawn(|| repository.remotes());
            let worktrees = scope.spawn(|| repository.worktrees());
            let stashes = scope.spawn(|| repository.stashes());
            let journal = scope.spawn(|| repository.journal());
            let identity = scope.spawn(|| repository.identity());
            let default_branch = scope.spawn(|| repository.default_branch());
            let (status, conflict_ids) = join(status)?;
            Ok(Self {
                status,
                conflict_ids,
                refs: join(refs)?,
                remotes: join(remotes)?,
                worktrees: join(worktrees)?,
                stashes: join(stashes)?,
                journal: join(journal)?,
                identity: join(identity)?,
                default_branch: join(default_branch)?,
                has_submodules: repository.root().join(SUBMODULE_FILE).is_file(),
            })
        })
    }

    /// Returns the current branch.
    pub fn branch(&self) -> Option<&Branch> {
        let name = self.status.head.branch()?;
        self.refs.branches.iter().find(|branch| branch.name == name)
    }

    /// Returns the pull into the current branch, from its upstream.
    pub fn pull(&self, mode: PullMode) -> Operation {
        let upstream = self.branch().and_then(|branch| branch.upstream.as_ref());
        Operation::Pull {
            mode,
            head: self.status.head.clone(),
            upstream: upstream.map(|upstream| upstream.name.clone()),
        }
    }

    /// Returns the web pages of the remote `origin`, or of the first remote.
    pub fn web_pages(&self) -> Option<WebPages> {
        let origin = self.remotes.iter().find(|remote| remote.name == "origin");
        WebPages::from_remote(&origin.or(self.remotes.first())?.url)
    }

    /// Returns the newest operation that is not undone. An obstacle can prevent the
    /// undo.
    pub fn newest(&self) -> Option<&JournalEntry> {
        self.journal.iter().find(|entry| !entry.is_undone)
    }

    /// Returns the operation that the last undo reversed. An obstacle can prevent the
    /// redo.
    pub fn last_undone(&self) -> Option<&JournalEntry> {
        let undone = self.journal.iter().take_while(|entry| entry.is_undone);
        undone.last()
    }

    /// Returns the operation that [`Repository::undo`] reverses.
    pub fn undoable(&self) -> Option<&JournalEntry> {
        self.newest().filter(|entry| entry.obstacle.is_none())
    }

    /// Returns the operation that [`Repository::redo`] repeats.
    pub fn redoable(&self) -> Option<&JournalEntry> {
        self.last_undone().filter(|entry| entry.obstacle.is_none())
    }

    /// Returns the number of files with a conflict.
    pub fn conflicts(&self) -> usize {
        self.status
            .changes
            .iter()
            .filter(|change| change.conflict.is_some())
            .count()
    }
}

/// Returns the result of a thread. A panic continues in the current thread.
fn join<T>(thread: ScopedJoinHandle<'_, T>) -> T {
    thread
        .join()
        .unwrap_or_else(|payload| panic::resume_unwind(payload))
}

#[cfg(test)]
mod tests {
    use nenrin_git::{
        Control, Operation,
        testing::{TestRepository, redo, undo},
    };

    use super::*;

    #[test]
    fn a_snapshot_contains_all_parts() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Add a file");
        test.write("a.txt", "two\n");
        let repository = test.repository();
        let snapshot = Snapshot::read(repository).unwrap();
        assert_eq!(snapshot.status.changes.len(), 1);
        assert_eq!(snapshot.refs.branches.len(), 1);
        assert_eq!(snapshot.worktrees.len(), 1);
        assert!(snapshot.identity.is_some());
        assert_eq!(snapshot.branch(), snapshot.refs.branches.first());
        assert_eq!(snapshot.undoable(), None);
        assert_eq!(snapshot, Snapshot::read(repository).unwrap());
    }

    #[test]
    fn undo_and_redo_have_a_target() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Add a file");
        let repository = test.repository();
        for name in ["first", "second"] {
            let operation = Operation::CreateBranch {
                name: name.to_owned(),
                start: "HEAD".to_owned(),
                switches: false,
            };
            repository
                .perform(&operation, &Control::default())
                .result
                .unwrap();
        }
        let titles = |snapshot: &Snapshot| {
            let title = |entry: Option<&JournalEntry>| entry.map(|entry| entry.title.clone());
            (title(snapshot.undoable()), title(snapshot.redoable()))
        };
        let read = || titles(&Snapshot::read(repository).unwrap());
        let first = || Some("Create the branch first".to_owned());
        let second = || Some("Create the branch second".to_owned());
        assert_eq!(read(), (second(), None));
        undo(repository).unwrap();
        assert_eq!(read(), (first(), second()));
        undo(repository).unwrap();
        assert_eq!(read(), (None, first()));
        redo(repository).unwrap();
        assert_eq!(read(), (first(), second()));
    }
}
