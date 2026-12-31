//! The operations that did not end before the app did.
//!
//! The journal contains an operation before its first change. If the app ends too early,
//! the operation stays in the file. The next reading finds it, and adds the state that it
//! left. This state contains only what the operation can have done, so an undo refuses to
//! remove later work.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Command,
};

use serde::{Deserialize, Serialize};

use crate::{
    Error, Head, JournalEntry, Oid, Operation, Repository,
    change::{AUTOSTASH_MESSAGE, Change},
    interruption::{Interruption, InterruptionKind, read_if_exists},
    journal::{Attempt, Journal, Pending, Record},
    plan::Plan,
    restore::OBJECTS_ARE_MISSING,
    snapshot::{FileFootprint, Position, Snapshot, StashFootprint, StashRecord},
    undo::{obstacle, other_operation, waiting_for},
};

use content::{Content, Part, Progress};
use names::NameChange;
use rest::Rest;
use stashes::StashChange;
use trace::{ReflogEntry, Trace};

mod content;
mod names;
mod rest;
mod stashes;
mod trace;

/// The file with the number of the Git process that runs an operation.
const PROCESS_FILE: &str = "git-process";
/// The request for a problem that hides the result of an operation.
const SOLVE_THE_PROBLEM: &str = "Solve the following problem, and try again";
/// The program of macOS that describes a process.
const PROCESS_STATUS: &str = "/bin/ps";

/// An operation that runs, or that ended together with the app.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Running {
    pub attempt: Attempt,
    /// The untracked files that the operation can replace or delete.
    untracked: Vec<PathBuf>,
    /// The commits with the content that the operation writes.
    sources: Vec<Oid>,
    contents: Vec<Content>,
    names: NameChange,
    stashes: StashChange,
    rename: Option<(String, String)>,
    trace: Trace,
    /// The position before the run. It differs from [`Attempt::before`] in a later step of
    /// an interrupted operation.
    head: Position,
    /// The interrupted operation that the user continues or ends.
    step_of: Option<(InterruptionKind, String)>,
    /// The commit with the changes that Git put aside in an earlier step.
    autostash: Option<Oid>,
    /// The files before a step of an interrupted operation.
    step_files: Option<Snapshot>,
    /// Whether the run leaves the interrupted operation as it is, as a new entry in the
    /// index does.
    keeps_interruption: bool,
    /// Whether Git can interrupt the operation.
    can_wait: bool,
    /// The state that the operation left. `None` means that the operation runs, or that
    /// nobody has read the journal since the app ended.
    pub left: Option<Snapshot>,
}

/// The state before a run of Git, in addition to the state before the operation.
pub(crate) struct StepStart<'a> {
    pub head: Position,
    /// The interrupted operation that the run continues or ends.
    pub interruption: Option<&'a Interruption>,
    pub autostash: Option<Oid>,
    pub files: Option<&'a Snapshot>,
}

/// What the reflog shows about the position after an operation.
#[derive(Default)]
struct Movement {
    /// Whether the operation moved the position.
    has_moved: bool,
    /// Whether the user returned to the commit before the operation, for example with an
    /// abort.
    has_returned: bool,
    /// Whether the user worked on after the return.
    is_over: bool,
}

impl Running {
    /// Returns whether the kind and the identity of an interrupted operation belong to this
    /// one. The start can still differ.
    fn has_identity_of(&self, interruption: &Interruption) -> bool {
        let Interruption { kind, identity, .. } = interruption;
        match &self.step_of {
            // A run that ends early can leave only a part of the files.
            _ if identity.is_empty() => self.can_wait,
            Some(step) => (kind, identity) == (&step.0, &step.1),
            None if !self.contents.iter().any(|content| content.can_cause(*kind)) => false,
            // The identity of a rebase and of a sequence contains the start.
            None if interruption.start.is_some() => true,
            None => {
                let mut ids = identity.split_whitespace();
                ids.any(|id| id.parse().is_ok_and(|id| self.sources.contains(&id)))
            }
        }
    }

    /// Describes the operation as one that waits for the user.
    fn wait(&self, end: &Interruption) -> Pending {
        Pending {
            kind: end.kind,
            mark: end.mark,
            attempt: self.attempt.clone(),
        }
    }

    /// Returns the objects that show the result of the operation, and the objects that an
    /// undo needs.
    fn objects(&self) -> BTreeSet<Oid> {
        let states = [Some(&self.attempt.before), self.step_files.as_ref()];
        let mut objects: BTreeSet<_> = self.sources.iter().copied().collect();
        objects.extend(self.contents.iter().flat_map(Content::objects));
        objects.extend(self.head.commit.into_iter().chain(self.autostash));
        for state in states.into_iter().chain([self.left.as_ref()]).flatten() {
            objects.extend(state.head.commit);
            objects.extend(state.stashes.iter().map(|stash| stash.id));
            objects.extend(state.index.iter().map(|index| index.tree));
            objects.extend(state.files);
        }
        objects
    }

    fn into_record(self, change: Change) -> Record {
        Record {
            id: self.attempt.id,
            title: self.attempt.title,
            commands: self.attempt.commands,
            performed_at: self.attempt.started_at,
            is_undone: false,
            change,
        }
    }
}

impl Repository {
    /// Adds an operation to the journal before its first change.
    pub(crate) fn announce(
        &self,
        journal: &mut Journal,
        operation: &Operation,
        plan: &Plan,
        attempt: Attempt,
        start: StepStart<'_>,
    ) -> Result<(), Error> {
        let running = self.describe(operation, plan, attempt, start)?;
        let Attempt {
            before, footprint, ..
        } = &running.attempt;
        // Nothing refers to these objects after the operation.
        let mut objects: BTreeSet<_> = footprint
            .refs
            .iter()
            .filter_map(|name| before.refs.get(name).copied())
            .collect();
        if footprint.stashes == StashFootprint::Any {
            objects.extend(&running.sources);
        }
        if let Err(error) = self.renew_objects(&objects) {
            // The journal reports the objects that Git deletes too early.
            log::warn!("Cannot renew the state before the operation: {error}");
        }
        journal.running = Some(running);
        self.write_journal(journal)
    }

    /// Describes a run of Git before its first change.
    fn describe(
        &self,
        operation: &Operation,
        plan: &Plan,
        attempt: Attempt,
        start: StepStart<'_>,
    ) -> Result<Running, Error> {
        let files = plan.footprint.as_ref().map(|footprint| &footprint.files);
        let changes_only_files = matches!(files, None | Some(FileFootprint::Paths(_)));
        let is_waiting = start.interruption.is_some();
        let keeps_interruption = is_waiting && !operation.is_step() && changes_only_files;
        // Such a run never becomes an entry of its own, so nobody reads its content. The
        // files also differ from the state before the interrupted operation.
        let step = start.interruption.filter(|_| !keeps_interruption);
        let rest = step.map(|step| self.rest(step)).transpose()?;
        let (rest, before) = (rest.as_ref(), &attempt.before);
        let is_rebase = matches!(rest, Some(Rest::Rebase { .. }));
        let contents = if keeps_interruption {
            Vec::new()
        } else {
            self.contents(operation, plan, before, rest)?
        };
        Ok(Running {
            untracked: plan.untracked.clone(),
            sources: plan.sources.clone(),
            contents,
            names: self.name_change(operation, plan, is_rebase)?,
            stashes: self.stash_change(operation, before)?,
            rename: operation.rename(),
            trace: self.trace(operation, plan, before, &start, rest)?,
            head: start.head,
            step_of: start
                .interruption
                .map(|step| (step.kind, step.identity.clone())),
            autostash: start.autostash,
            step_files: start.files.cloned(),
            keeps_interruption,
            can_wait: is_waiting || operation.can_wait(),
            left: None,
            attempt,
        })
    }

    /// Returns whether Git interrupted this operation, and not one of another app.
    fn owns(&self, running: &Running, end: &Interruption) -> Result<bool, Error> {
        if !running.has_identity_of(end) {
            return Ok(false);
        }
        // A run that ends early can leave a rebase without its start.
        let is_partial = end.start.is_none()
            && (end.identity.is_empty() || end.kind == InterruptionKind::Rebase);
        if is_partial || self.has_start(end, &running.attempt.before)? {
            return Ok(true);
        }
        // Git moves the branch before it deletes the name of the other commit.
        let (own, later) = self.entries_since(running)?;
        let last = own
            .last()
            .filter(|_| later.is_empty() && end.start.is_none());
        Ok(last.is_some_and(|entry| Some(entry.id) == end.head))
    }

    /// Returns the interrupted operation if it is this one.
    fn own_interruption<'a>(
        &self,
        running: &Running,
        interruption: Option<&'a Interruption>,
    ) -> Result<Option<&'a Interruption>, Error> {
        Ok(match interruption {
            Some(end) if self.owns(running, end)? => Some(end),
            _ => None,
        })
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

    /// Reads the operations, and finds the operation that ended together with the app. The
    /// text explains why the user cannot return to the state before it now.
    pub(crate) fn current_journal(&self) -> Result<(Journal, Option<String>), Error> {
        let mut journal = self.read_journal()?;
        if journal.running.is_none() {
            return Ok((journal, None));
        }
        // An operation that runs in this window or in another one holds the lock.
        let Some(_lock) = self.try_lock_journal()? else {
            journal.running = None;
            return Ok((journal, None));
        };
        journal = self.read_journal()?;
        let result = self.check_end(&journal);
        let problem = result.and_then(|()| self.settle(&mut journal)).err();
        Ok((journal, problem.map(unreadable)))
    }

    /// Returns [`Error::NotPossible`] if Git still runs the operation of an app that ended.
    fn check_end(&self, journal: &Journal) -> Result<(), Error> {
        let running = journal.running.as_ref();
        if running.is_some_and(|running| running.left.is_none())
            && let Some(id) = self.running_process()?
        {
            return Err(Error::NotPossible(format!(
                "Git still runs the operation. Wait until the process {id} ends"
            )));
        }
        Ok(())
    }

    /// Adds the state that an operation left to the journal. The operation ended together
    /// with the app. The caller holds the lock.
    ///
    /// Returns [`Error::NotPossible`] if Git deleted a part of the states.
    fn settle(&self, journal: &mut Journal) -> Result<(), Error> {
        let result = self.find_result(journal);
        let lost = match &journal.running {
            Some(running) if result.is_err() => self.lost_state(running)?,
            _ => None,
        };
        lost.map_or(result, |text| Err(Error::NotPossible(text)))
    }

    fn find_result(&self, journal: &mut Journal) -> Result<(), Error> {
        let Some(running) = &mut journal.running else {
            return Ok(());
        };
        if running.left.is_some() {
            return Ok(());
        }
        log::info!("“{}” ended together with the app", running.attempt.title);
        let before = &running.attempt.before;
        let trees = before.index.iter().map(|index| index.tree);
        let objects = trees.chain(before.files).collect();
        if !self.missing_objects(&objects)?.is_empty() {
            return Err(Error::NotPossible(OBJECTS_ARE_MISSING.to_owned()));
        }
        let interruption = self.interruption()?;
        let own = self.own_interruption(running, interruption.as_ref())?;
        if running.keeps_interruption {
            // The list of operations does not contain the run itself.
            journal.pending = own.map(|end| running.wait(end));
            journal.running = None;
            return self.write_journal(journal);
        }
        let mut keeps_autostash = true;
        if let Some(id) = running.autostash
            && self.autostash()? != Some(id)
        {
            self.keep_autostash(id)?;
            keeps_autostash = false;
        }
        if let Some(end) = own
            && (keeps_autostash && self.waits_after_early_end(running, end)?)
        {
            journal.pending = Some(running.wait(end));
            journal.running = None;
            return self.write_journal(journal);
        }
        journal.pending = None;
        if interruption.is_none() && running.attempt.footprint.files.has_index() {
            // The rest would block the next operation, or it would hide changes.
            self.leave_interruption()?;
        }
        let has_other = interruption.is_some() && own.is_none();
        running.left = Some(self.state_after(running, own.is_some(), has_other)?);
        if own.is_none() && self.change_until_end(running)?.is_empty() {
            journal.running = None;
        }
        self.write_journal(journal)
    }

    /// Returns whether Git reached a point at which it waits for the user. Otherwise it
    /// ended in the middle of a step, and it cannot continue without a loss.
    fn waits_after_early_end(&self, running: &Running, end: &Interruption) -> Result<bool, Error> {
        let Attempt {
            before, created, ..
        } = &running.attempt;
        // A rebase returns to the branch before it deletes its files.
        if end.kind == InterruptionKind::Rebase && self.head()?.branch().is_some() {
            return Ok(false);
        }
        let mut paths = created.clone();
        if let Some(files) = before.files {
            paths.extend(self.paths_in_tree(&files.to_string())?);
        }
        let start = running.step_files.as_ref().unwrap_or(before);
        if !self.has_known_commit(start, end)? {
            return Ok(false);
        }
        let mut unstaged = self.unstaged_since(start, &paths)?;
        if unstaged.is_empty() {
            return Ok(true);
        }
        // The user can have changed files in the meantime.
        let progress = Progress {
            commit: end.head,
            has_moved: false,
            is_interrupted: true,
            has_autostash: false,
            is_started: true,
            has_lost_stash: false,
        };
        let origin = self.origin(running, &progress)?;
        unstaged.retain(|path| origin.writes(path));
        let writes_index_first = match end.kind {
            InterruptionKind::Merge => true,
            InterruptionKind::CherryPick | InterruptionKind::Revert => end.has_commit,
            InterruptionKind::Rebase | InterruptionKind::Patches => false,
        };
        if writes_index_first && let Some(index) = &start.index {
            // Git names the commit after it wrote the files and the index.
            let staged = self.index_changes(index, &self.index_state()?)?;
            unstaged.retain(|path| !staged.contains_key(path));
        }
        Ok(unstaged.is_empty())
    }

    /// Reads the state after an operation without the later work of the user.
    /// `is_interrupted` means that Git still waits for the operation, and `has_other` means
    /// that Git waits for another one.
    fn state_after(
        &self,
        running: &Running,
        is_interrupted: bool,
        has_other: bool,
    ) -> Result<Snapshot, Error> {
        let Attempt {
            footprint,
            created,
            before,
            ..
        } = &running.attempt;
        let untracked = [running.untracked.as_slice(), created].concat();
        let files = footprint.files.after_early_end();
        let mut after = self.capture(&files, &untracked, Some(before))?;
        let movement = if files.has_index() {
            self.remove_later_commits(running, &mut after)?
        } else {
            Movement::default()
        };
        self.remove_later_names(running, &mut after)?;
        self.remove_later_stashes(running, &mut after)?;
        if movement.is_over || movement.has_returned && has_other {
            // All other files come from the later work.
            after.index.clone_from(&before.index);
            after.files = before.files;
            return Ok(after);
        }
        let has_moved = movement.has_moved;
        let is_step = running.step_of.is_some();
        let is_new = |stash: &StashRecord| !before.stashes.contains(stash);
        // An abort forgets the changes before it puts them back.
        let has_autostash = running.autostash.is_some()
            || self.autostash()?.is_some()
            || after.stashes.iter().any(is_new);
        let origin = self.origin(
            running,
            &Progress {
                commit: after.head.commit,
                has_moved,
                is_interrupted,
                has_autostash,
                is_started: has_moved
                    || is_interrupted
                    || is_step
                    || after.stashes != before.stashes,
                has_lost_stash: matches!(running.stashes, StashChange::Creation(_))
                    && !after.stashes.iter().any(is_new),
            },
        )?;
        if let (Some(before), Some(after)) = (before.files, &mut after.files) {
            *after = self.without_later_changes(before, *after, Part::Files, &origin)?;
        }
        if let (Some(before), Some(after)) = (&before.index, &mut after.index) {
            self.remove_later_conflicts(before, after, &origin)?;
            after.tree =
                self.without_later_changes(before.tree, after.tree, Part::Index, &origin)?;
        }
        Ok(after)
    }

    /// Replaces the position by the last one that the operation reached. A later commit
    /// comes from the user, and an undo must not remove it.
    fn remove_later_commits(
        &self,
        running: &Running,
        after: &mut Snapshot,
    ) -> Result<Movement, Error> {
        let original = &running.attempt.before.head;
        let (own, later) = self.entries_since(running)?;
        let returns = |entry: &ReflogEntry| entry.returns_to(original.commit);
        let last = own.last().filter(|_| !later.iter().any(returns));
        let commit = match last {
            Some(entry) => Some(entry.id),
            // The user returned to the state before the operation.
            None if !own.is_empty() || later.iter().any(returns) => original.commit,
            None => running.head.commit,
        };
        // Git writes the reflog before it moves the branch.
        let known: BTreeSet<_> = own.iter().map(|entry| entry.id).collect();
        let is_known = |id: Option<Oid>| {
            id == original.commit
                || id == running.head.commit
                || id.is_some_and(|id| known.contains(&id))
        };
        if let Some(name) = original.branch_ref()
            && !is_known(after.refs.get(&name).copied())
        {
            let is_moved = match last {
                Some(entry) if entry.is_rebase() => entry.ends_rebase(),
                Some(entry) => !entry.is_switch(),
                None => true,
            };
            match commit.filter(|_| is_moved).or(original.commit) {
                Some(id) => after.refs.insert(name, id),
                None => after.refs.remove(&name),
            };
        }
        if !later.is_empty() || !is_known(after.head.commit) {
            let branch = match last {
                Some(entry) if entry.is_switch() => {
                    let names = running.attempt.footprint.refs.iter();
                    let mut names = names.filter_map(|name| name.strip_prefix("refs/heads/"));
                    names.next().map(str::to_owned)
                }
                Some(entry) if entry.is_rebase() && !entry.ends_rebase() => None,
                _ => original.branch.clone(),
            };
            after.head = Position { branch, commit };
        }
        // A stash does not move the position, but it adds the same entry as a return.
        let can_end = running.can_wait && running.trace.is_visible();
        let mut rest = later.iter().skip_while(|entry| !returns(entry));
        Ok(Movement {
            has_moved: last.is_some(),
            has_returned: can_end && later.iter().any(returns),
            is_over: can_end && rest.any(|entry| !returns(entry)),
        })
    }

    /// Returns what an operation changed before it ended together with the app.
    fn change_until_end(&self, running: &Running) -> Result<Change, Error> {
        let Attempt {
            before, footprint, ..
        } = &running.attempt;
        let after = running.left.as_ref().unwrap_or(before);
        let mut footprint = footprint.clone();
        footprint.files = footprint.files.after_early_end();
        // The state contains only the stashes of the operation.
        footprint.stashes = StashFootprint::Any;
        Ok(Change {
            renamed_branch: running.renamed_branch(after),
            ..self.change(before.clone(), after.clone(), &footprint, None)?
        })
    }

    /// Describes the operation that ended together with the app. `problem` explains why
    /// its result is unknown.
    pub(crate) fn unfinished_entry(
        &self,
        running: &Running,
        problem: Option<String>,
        interruption: Option<&Interruption>,
    ) -> Result<JournalEntry, Error> {
        let obstacle = match (problem, interruption) {
            (Some(problem), _) => Some(problem),
            (None, Some(end)) if !self.owns(running, end)? => Some(waiting_for(end.kind)),
            _ => self.obstacle_to(running)?,
        };
        Ok(JournalEntry {
            is_unfinished: true,
            ..JournalEntry::waiting(&running.attempt, obstacle)
        })
    }

    /// Explains why the state before an operation is not available any more.
    fn obstacle_to(&self, running: &Running) -> Result<Option<String>, Error> {
        let objects = self.change_until_end(running)?.objects();
        let missing = self.missing_objects(&objects)?;
        Ok(obstacle(running.attempt.started_at, &objects, &missing))
    }

    /// Returns whether an undo can end an operation that Git did not complete. The user can
    /// have added a commit in a terminal, and the undo would remove it.
    pub(crate) fn has_way_back(&self, running: &Running) -> Result<bool, Error> {
        let position = Some(Position::from(self.head()?));
        let left = running.left.as_ref().map(|left| left.head.clone());
        let is_known = position == left || position.as_ref() == Some(&running.attempt.before.head);
        Ok(is_known && self.obstacle_to(running)?.is_none())
    }

    /// Moves the operation that ended together with the app to the complete operations, so
    /// an undo can reverse it. The function first checks that the undo is possible.
    pub(crate) fn prepare_recovery(
        &self,
        journal: &mut Journal,
        id: u64,
        head: &Head,
    ) -> Result<(), Error> {
        self.check_end(journal)?;
        self.settle(journal)
            .map_err(|error| Error::NotPossible(unreadable(error)))?;
        let Some(running) = &mut journal.running else {
            return Ok(());
        };
        if running.attempt.id != id {
            return Err(other_operation(
                &running.attempt.title,
                "the newest operation",
            ));
        }
        let entry = self.unfinished_entry(running, None, self.interruption()?.as_ref())?;
        if let Some(obstacle) = entry.obstacle {
            return Err(Error::NotPossible(obstacle));
        }
        self.check_position(head, running.left.as_ref().map(|left| &left.head))?;
        self.check(&self.change_until_end(running)?.reversed())?;
        if running.attempt.footprint.files.has_index() {
            let known = self.stash_records()?;
            self.leave_interruption()?;
            // Git moves the changes that it put aside to a new stash.
            let stashes = self.stash_records()?.into_iter();
            let new = stashes
                .filter(|stash| stash.message == AUTOSTASH_MESSAGE && !known.contains(stash));
            if let Some(left) = &mut running.left {
                left.stashes.splice(..0, new);
            }
        }
        self.complete_unfinished(journal)?;
        self.write_journal(journal)
    }

    fn complete_unfinished(&self, journal: &mut Journal) -> Result<(), Error> {
        if let Some(running) = &journal.running {
            let change = self.change_until_end(running)?;
            let running = journal.running.take();
            if let Some(running) = running.filter(|_| !change.is_empty()) {
                journal.push(running.into_record(change));
            }
        }
        Ok(())
    }

    /// Prepares the journal for the next operation. An operation that ended together with
    /// the app gets an entry with the changes that it made. It stays in its place if Git
    /// still waits for it.
    pub(crate) fn make_room(&self, journal: &mut Journal) -> Result<(), Error> {
        if journal.running.is_none() {
            return Ok(());
        }
        self.check_end(journal)?;
        let Err(error) = self.settle_or_complete(journal) else {
            return Ok(());
        };
        let Some(running) = &journal.running else {
            return Err(error);
        };
        let title = &running.attempt.title;
        if self.lost_state(running)?.is_some() {
            // An old operation must not block all others.
            log::error!("Cannot find the result of “{title}”: {error}");
            journal.running = None;
            return Ok(());
        }
        Err(Error::NotPossible(format!(
            "Nenrin cannot read the result of “{title}”, so no other operation can start. \
             {SOLVE_THE_PROBLEM}: {error}"
        )))
    }

    /// Finds the state that an operation left, and records the operation if Git does not
    /// wait for it.
    fn settle_or_complete(&self, journal: &mut Journal) -> Result<(), Error> {
        self.settle(journal)?;
        if let Some(running) = &journal.running {
            let interruption = self.interruption()?;
            let own = self.own_interruption(running, interruption.as_ref())?;
            if own.is_some() {
                return Ok(());
            }
        }
        self.complete_unfinished(journal)
    }

    /// Explains why the result of an operation, or the state before it, does not exist any
    /// more. The result is `None` if another problem hides it.
    fn lost_state(&self, running: &Running) -> Result<Option<String>, Error> {
        let objects = running.objects();
        let missing = self.missing_objects(&objects)?;
        Ok(obstacle(running.attempt.started_at, &objects, &missing))
    }
}

/// Explains why nobody can read the result of an operation.
fn unreadable(error: Error) -> String {
    match error {
        Error::NotPossible(text) => text,
        error => format!("Nenrin cannot read the result. {SOLVE_THE_PROBLEM}: {error}"),
    }
}
