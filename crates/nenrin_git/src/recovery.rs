//! The operations that did not end before the app did.
//!
//! The journal contains an operation before its first change. If the app ends too early,
//! the operation stays in the file. The next reading records the state that it finds as
//! the state after the operation.
//!
//! The state can also contain later work of the user, and nothing shows the difference.
//! The window therefore shows the changes before an undo, and a redo returns to the same
//! state.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Command,
};

use serde::{Deserialize, Serialize};

use crate::{
    Error, JournalEntry, Oid, Operation, Repository,
    change::{Change, NewFiles, Rename},
    interruption::{Interruption, read_if_exists},
    journal::{Attempt, Journal, Pending, Record},
    plan::Plan,
    snapshot::{FileFootprint, Position, Snapshot, StashFootprint, StashRecord},
    undo::{obstacle, waiting_for},
};

/// The file with the number of the Git process that runs an operation.
const PROCESS_FILE: &str = "git-process";
/// The request for a problem that hides the result of an operation.
const SOLVE_THE_PROBLEM: &str = "Solve the following problem, and try again";
/// Explains why an operation without a record of the files has no way back.
const UNKNOWN_COMMIT: &str = "The current commit is not the result of the operation, and Nenrin \
                              recorded no files. Find the previous commit with `git reflog`";
/// The program of macOS that describes a process.
const PROCESS_STATUS: &str = "/bin/ps";

/// The commit that an operation leads to. The operation changes only the commit and the
/// index, so the journal contains no files.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum ExpectedCommit {
    /// A new commit with the staged files. The field contains its parents.
    New(Vec<Oid>),
    /// The target of a reset.
    Target(Oid),
}

/// An operation that runs, or that ended together with the app.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Running {
    pub attempt: Attempt,
    /// The untracked files that the operation can replace or delete.
    untracked: Vec<PathBuf>,
    /// The old and the new name of a branch.
    rename: Option<(String, String)>,
    /// The commit with the changes that Git put aside in an earlier step.
    autostash: Option<Oid>,
}

impl Running {
    /// Returns whether the operation changes neither the files nor the current commit. An
    /// interrupted operation then has no influence on the result.
    fn is_independent(&self) -> bool {
        self.attempt.footprint.files == FileFootprint::None
    }
}

impl From<Pending> for Running {
    fn from(Pending { attempt, .. }: Pending) -> Self {
        Self {
            attempt,
            untracked: Vec::new(),
            rename: None,
            autostash: None,
        }
    }
}

impl Repository {
    /// Adds an operation to the journal before its first change. `autostash` is the commit
    /// with the changes that Git put aside in an earlier step.
    pub(crate) fn announce(
        &self,
        journal: &mut Journal,
        operation: &Operation,
        plan: &Plan,
        attempt: Attempt,
        autostash: Option<Oid>,
    ) -> Result<(), Error> {
        let Attempt {
            before, footprint, ..
        } = &attempt;
        // Nothing refers to these objects after the operation.
        let refs = footprint.refs.iter();
        let mut objects: BTreeSet<_> = refs
            .filter_map(|name| before.refs.get(name).copied())
            .collect();
        if let Operation::ApplyStash { id, .. } | Operation::DropStash { id } = operation {
            objects.insert(*id);
        }
        if let Err(error) = self.renew_objects(&objects) {
            // The journal reports the objects that Git deletes too early.
            log::warn!("Cannot renew the state before the operation: {error}");
        }
        journal.running = Some(Running {
            attempt,
            untracked: plan.untracked.clone(),
            rename: operation.rename(),
            autostash,
        });
        self.write_journal(journal)
    }

    /// Returns the file for the number of the Git process that runs an operation.
    pub(crate) fn process_file(&self) -> PathBuf {
        self.git_folder().join("nenrin").join(PROCESS_FILE)
    }

    /// Returns the Git process of the last operation if it still runs. The user can force
    /// the app to quit, but Git then continues.
    fn running_process(&self) -> Result<Option<u32>, Error> {
        let Some(content) = read_if_exists(&self.process_file())? else {
            return Ok(None);
        };
        let Ok(id) = String::from_utf8_lossy(&content).trim().parse::<u32>() else {
            return Ok(None);
        };
        let output = Command::new(PROCESS_STATUS)
            .args(["-o", "comm=", "-p", &id.to_string()])
            .output()?;
        // macOS can give the number to another program later.
        let program = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        let is_git = Path::new(&program).file_name() == self.git().program().file_name();
        Ok(is_git.then_some(id))
    }

    /// Reads the operations, and finds the result of the operation that ended together with
    /// the app. The text explains why the result is unknown.
    pub(crate) fn current_journal(&self) -> Result<(Journal, Option<String>), Error> {
        let mut journal = self.read_journal()?;
        if !journal.has_early_end() {
            return Ok((journal, None));
        }
        // An operation that runs in this window or in another one holds the lock.
        let Some(_lock) = self.try_lock_journal()? else {
            journal.running = None;
            return Ok((journal, None));
        };
        journal = self.read_journal()?;
        let problem = self.settle(&mut journal).err();
        Ok((journal, problem.map(|error| error.to_string())))
    }

    /// Returns [`Error::NotPossible`] if Git still runs the operation of an app that ended.
    fn check_end(&self, journal: &Journal) -> Result<(), Error> {
        if journal.running.is_some()
            && let Some(id) = self.running_process()?
        {
            return Err(Error::NotPossible(format!(
                "Git still runs the operation. Wait until the process {id} ends"
            )));
        }
        Ok(())
    }

    /// Records the result of an operation that ended together with the app. The operation
    /// stays in its place while Git waits for the user. The caller holds the lock.
    ///
    /// Returns [`Error::NotPossible`] if Git still runs the operation, or if the result is
    /// not readable.
    pub(crate) fn settle(&self, journal: &mut Journal) -> Result<(), Error> {
        if !journal.has_early_end() {
            return Ok(());
        }
        self.check_end(journal)?;
        let Err(error) = self.record_early_end(journal) else {
            return Ok(());
        };
        Err(Error::NotPossible(match self.lost_state(journal)? {
            Some(text) => text,
            None => format!("Nenrin cannot read the result. {SOLVE_THE_PROBLEM}: {error}"),
        }))
    }

    fn record_early_end(&self, journal: &mut Journal) -> Result<(), Error> {
        let interruption = self.interruption()?;
        if let Some(running) = journal.running.clone() {
            log::info!("“{}” ended together with the app", running.attempt.title);
            if let Some(id) = running.autostash
                && self.autostash()? != Some(id)
            {
                self.keep_autostash(id)?;
                // Git does not put the changes back when it ends the operation.
                journal.pending = None;
            }
            if running.is_independent() {
                self.record_result(journal, running)?;
            } else {
                wait(journal, running, interruption.as_ref());
            }
            journal.running = None;
        }
        let ended = |pending: &mut Pending| {
            pending.had_early_end && !pending.waits_at(interruption.as_ref())
        };
        if let Some(pending) = journal.pending.take_if(ended) {
            journal.unfinished = Some(pending.into());
        }
        if interruption.is_none()
            && let Some(unfinished) = journal.unfinished.clone()
        {
            if unfinished.attempt.footprint.files.has_index() {
                // The rest would block the next operation, or it would hide changes.
                self.leave_interruption()?;
            }
            self.record_result(journal, unfinished)?;
            journal.unfinished = None;
        }
        self.write_journal(journal)
    }

    /// Adds the commands of a step to the operation that ended together with the app. Returns
    /// the new entry if the step ended the operation, and if the operation changed a part of
    /// the repository.
    pub(crate) fn add_step(
        &self,
        journal: &mut Journal,
        commands: Vec<String>,
    ) -> Result<Option<JournalEntry>, Error> {
        if let Some(unfinished) = &mut journal.unfinished {
            unfinished.attempt.commands = commands;
        }
        let newest = |journal: &Journal| journal.entries.last().map(|record| record.id);
        let previous = newest(journal);
        self.settle(journal)?;
        let new = journal
            .entries
            .last()
            .filter(|record| Some(record.id) != previous);
        Ok(new.map(|record| JournalEntry::new(record, None)))
    }

    /// Adds an operation to the complete operations. The current state is its result.
    fn record_result(&self, journal: &mut Journal, running: Running) -> Result<(), Error> {
        let Running {
            attempt,
            untracked,
            rename,
            ..
        } = running;
        let Attempt {
            title,
            commands,
            started_at,
            mut footprint,
            created,
            untracked_names,
            result,
            mut before,
            ..
        } = attempt;
        let new_files = NewFiles::new(&created, untracked_names.as_deref());
        footprint.files = footprint.files.after_early_end();
        let untracked = [untracked, created].concat();
        let after = self.capture(&footprint.files, &untracked, Some(&before))?;
        let is_unknown = footprint.files == FileFootprint::Index
            && !self.is_expected(&before, &after.head, result.as_ref())?;
        let renamed_branch = rename.and_then(|names| Rename::between(&before, &after, &names));
        // Nothing shows which stashes come from the operation. An undo deletes none of them,
        // and it returns the missing ones.
        footprint.stashes = StashFootprint::Any;
        before.stashes = with_missing(&before.stashes, &after.stashes);
        let change = Change {
            renamed_branch,
            ..self.change(before, after, &footprint, None, &new_files)?
        };
        if change.is_empty() {
            return Ok(());
        }
        if let Err(error) = self.renew_objects(&change.objects()) {
            // The journal reports the objects that Git deletes too early.
            log::warn!("Cannot renew the previous state: {error}");
        }
        let id = journal.new_id();
        journal.push(Record {
            id,
            title,
            commands,
            performed_at: started_at,
            is_undone: false,
            is_unfinished: true,
            leaves_out_older_files: true,
            obstacle: is_unknown.then(|| UNKNOWN_COMMIT.to_owned()),
            change,
        });
        Ok(())
    }

    /// Returns the commit that an operation without a record of the files leads to.
    ///
    /// The function never receives a commit in the middle of a rebase. A commit that replaces
    /// the empty first commit is a step of the rebase, and the journal contains the files.
    pub(crate) fn expected_commit(
        &self,
        operation: &Operation,
        before: &Snapshot,
    ) -> Result<Option<ExpectedCommit>, Error> {
        let current = before.head.commit;
        Ok(match (operation, current) {
            (Operation::Commit { amends: true, .. }, Some(current)) => {
                Some(ExpectedCommit::New(self.parents(current)?))
            }
            (Operation::Commit { .. }, _) => {
                Some(ExpectedCommit::New(current.into_iter().collect()))
            }
            (Operation::Reset { target, .. }, _) => {
                // Git explains why a target does not exist.
                let target = self.resolve(&format!("{target}^{{commit}}")).ok();
                target.map(ExpectedCommit::Target)
            }
            _ => None,
        })
    }

    /// Returns whether an operation without a record of the files explains the current
    /// position. The files on the disk belong to another commit after a later checkout. An
    /// undo would then put the old commit below the wrong files.
    fn is_expected(
        &self,
        before: &Snapshot,
        found: &Position,
        result: Option<&ExpectedCommit>,
    ) -> Result<bool, Error> {
        if before.head == *found {
            return Ok(true);
        }
        let (Some(commit), Some(result)) = (found.commit, result) else {
            return Ok(false);
        };
        if before.head.branch != found.branch {
            return Ok(false);
        }
        Ok(match result {
            ExpectedCommit::Target(target) => commit == *target,
            ExpectedCommit::New(parents) => {
                let tree = self.resolve(&format!("{commit}^{{tree}}"))?;
                let staged = before.index.as_ref().map(|index| index.tree);
                self.parents(commit)? == *parents && staged == Some(tree)
            }
        })
    }

    /// Lists the operations that ended together with the app, and that have no result yet.
    /// `problem` explains why the result is unknown.
    pub(crate) fn unfinished_entries(
        journal: &Journal,
        problem: Option<&String>,
        interruption: Option<&Interruption>,
    ) -> Vec<JournalEntry> {
        let waits = interruption.map(|interruption| waiting_for(interruption.kind));
        let obstacle = problem.cloned().or(waits);
        let running = journal.running.as_ref();
        let unfinished = journal.unfinished.as_ref().filter(|unfinished| {
            // A step belongs to the same operation.
            running.is_none_or(|running| running.attempt.id != unfinished.attempt.id)
        });
        let entries = running.into_iter().chain(unfinished);
        let entries = entries.map(|running| JournalEntry {
            is_unfinished: true,
            ..JournalEntry::waiting(&running.attempt, obstacle.clone())
        });
        entries.collect()
    }

    /// Prepares the journal for the next operation. An operation that ended together with
    /// the app gets an entry. It stays in its place if Git waits for the user.
    pub(crate) fn make_room(&self, journal: &mut Journal) -> Result<(), Error> {
        self.check_end(journal)?;
        let Err(error) = self.settle(journal) else {
            return Ok(());
        };
        let running = journal.running.as_ref().or(journal.unfinished.as_ref());
        let title = running.map_or("", |running| &running.attempt.title);
        if self.lost_state(journal)?.is_some() {
            // An old operation must not block all others.
            log::error!("Cannot find the result of “{title}”: {error}");
            journal.running = None;
            journal.unfinished = None;
            return Ok(());
        }
        Err(Error::NotPossible(format!(
            "No operation can start after “{title}”. {error}"
        )))
    }

    /// Explains why the state before an operation does not exist any more. The result is
    /// `None` if another problem hides the result of the operation.
    fn lost_state(&self, journal: &Journal) -> Result<Option<String>, Error> {
        for running in journal.running.iter().chain(&journal.unfinished) {
            let Attempt {
                started_at, before, ..
            } = &running.attempt;
            let mut objects: BTreeSet<_> = before.head.commit.into_iter().collect();
            objects.extend(before.index.iter().map(|index| index.tree));
            objects.extend(before.files);
            let missing = self.missing_objects(&objects)?;
            if let Some(text) = obstacle(*started_at, &objects, &missing) {
                return Ok(Some(text));
            }
        }
        Ok(None)
    }
}

/// Keeps an operation in the journal until Git does not wait for the user any more.
fn wait(journal: &mut Journal, running: Running, interruption: Option<&Interruption>) {
    let attempt = running.attempt.clone();
    match (&mut journal.pending, &mut journal.unfinished) {
        // The mark shows that Git still waits for the same operation.
        (Some(pending), _) if pending.waits_at(interruption) => {
            pending.attempt = attempt;
            pending.had_early_end = true;
        }
        // The run was a step of the operation.
        (_, Some(unfinished)) if unfinished.attempt.id == attempt.id => {
            unfinished.attempt = attempt;
        }
        _ => {
            journal.pending = None;
            journal.unfinished = Some(running);
        }
    }
}

/// Adds the stashes that exist only in `before` to `found`. Each one gets its place above
/// the next older stash.
fn with_missing(before: &[StashRecord], found: &[StashRecord]) -> Vec<StashRecord> {
    let mut all = found.to_vec();
    for (index, stash) in before.iter().enumerate().rev() {
        let find = |id: Oid| all.iter().position(|other| other.id == id);
        if find(stash.id).is_none() {
            let older = before[index + 1..].iter().find_map(|older| find(older.id));
            all.insert(older.unwrap_or(all.len()), stash.clone());
        }
    }
    all
}
