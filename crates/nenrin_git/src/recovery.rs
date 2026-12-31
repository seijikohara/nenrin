//! The operations that did not end before the app did.
//!
//! The journal contains an operation before its first change. If the app ends too early,
//! the operation stays in the file. The next reading finds it, and adds the state that it
//! left. This state contains only what the operation can have done, so an undo refuses to
//! remove later work.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Command,
};

use serde::{Deserialize, Serialize};

use crate::{
    Error, Head, JournalEntry, Oid, Operation, PatchTarget, Repository,
    change::{AUTOSTASH_MESSAGE, Change, Rename},
    interruption::{Interruption, InterruptionKind, read_if_exists},
    journal::{Attempt, Journal, Pending, Record},
    plan::Plan,
    restore::OBJECTS_ARE_MISSING,
    snapshot::{Entry, FileFootprint, Position, Snapshot, StashFootprint, TemporaryIndex},
    undo::{obstacle, other_operation, waiting_for},
};

/// The file with the number of the Git process that runs an operation.
const PROCESS_FILE: &str = "git-process";
/// The program of macOS that describes a process.
const PROCESS_STATUS: &str = "/bin/ps";
/// The first words of the entries that the steps of an interrupted operation add to the
/// reflog.
const STEP_ACTIONS: &[&str] = &[
    "am",
    "cherry-pick",
    "checkout",
    "commit",
    "merge",
    "rebase",
    "reset",
    "revert",
];

/// An operation that runs, or that ended together with the app.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Running {
    pub attempt: Attempt,
    /// The untracked files that the operation can replace or delete.
    untracked: Vec<PathBuf>,
    /// The commits with the content that the operation writes.
    sources: Vec<Oid>,
    /// Whether the operation can write content that no source contains.
    combines: bool,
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
    /// Whether Git can interrupt the operation.
    can_wait: bool,
    /// The state that the operation left. `None` means that the operation runs, or that
    /// nobody has read the journal since the app ended.
    pub left: Option<Snapshot>,
}

/// The state before a run of Git, in addition to the state before the operation.
pub(crate) struct StepStart<'a> {
    pub head: Position,
    /// The newest entry in the reflog of `HEAD`.
    pub newest_entry: Option<String>,
    /// The interrupted operation that the run continues or ends.
    pub interruption: Option<&'a Interruption>,
    pub autostash: Option<Oid>,
    pub files: Option<&'a Snapshot>,
}

/// The entries that an operation can add to the reflog of `HEAD`.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Trace {
    /// The newest entry before the operation.
    start: Option<String>,
    /// The possible first words.
    actions: Vec<String>,
    /// The text after the action, if the operation determines it.
    text: Option<String>,
    /// Whether Git can add more than one entry.
    is_sequence: bool,
}

/// The content that an operation can have written.
struct Origin {
    /// The commits and the trees with the versions that the operation writes.
    sources: Vec<Oid>,
    /// The files in which the operation can write other versions.
    combined: BTreeSet<PathBuf>,
    /// Whether the operation moved the position.
    has_moved: bool,
}

/// An entry in the reflog of `HEAD`.
struct ReflogEntry {
    id: Oid,
    /// The text, such as `commit: Add a login page`.
    message: String,
}

impl ReflogEntry {
    /// Reads a line such as `<hash> HEAD@{1700000000} commit: Add a login page`.
    fn parse(line: &str) -> Option<Self> {
        let (id, rest) = line.split_once(' ')?;
        let (_, message) = rest.split_once(' ').unwrap_or((rest, ""));
        Some(Self {
            id: id.parse().ok()?,
            message: message.to_owned(),
        })
    }
}

impl Trace {
    /// Returns whether the operation can have written an entry. `position` counts the
    /// earlier entries of the operation.
    fn explains(&self, position: usize, entry: &ReflogEntry) -> bool {
        let action = entry.message.split([' ', ':']).next().unwrap_or_default();
        let text = entry.message.split_once(": ").map(|(_, text)| text);
        (self.is_sequence || position == 0)
            && self.actions.iter().any(|known| known == action)
            && (self.text.is_none() || self.text.as_deref() == text)
    }
}

impl Operation {
    /// Returns the first words of the entries that Git adds to the reflog of `HEAD`.
    fn reflog_actions(&self) -> &'static [&'static str] {
        match self {
            Self::Commit { .. } => &["commit"],
            Self::SwitchBranch { .. } | Self::SwitchCommit { .. } | Self::CreateBranch { .. } => {
                &["checkout"]
            }
            Self::RenameBranch { .. } => &["Branch"],
            Self::Merge { .. } => &["merge"],
            Self::Rebase { .. } | Self::RebaseCommits { .. } => &["rebase"],
            Self::Pull { .. } => &["merge", "rebase"],
            Self::CherryPick { .. } => &["cherry-pick"],
            Self::Revert { .. } => &["revert"],
            Self::Reset { .. } | Self::SaveStash { .. } => &["reset"],
            _ => &[],
        }
    }

    /// Returns whether the operation can create several commits.
    fn is_sequence(&self) -> bool {
        matches!(
            self,
            Self::Rebase { .. }
                | Self::RebaseCommits { .. }
                | Self::Pull { .. }
                | Self::CherryPick { .. }
                | Self::Revert { .. }
        )
    }
}

impl Running {
    /// Describes an operation before its first change.
    pub fn new(operation: &Operation, plan: &Plan, attempt: Attempt, start: StepStart<'_>) -> Self {
        let is_step = start.interruption.is_some();
        let actions = if is_step {
            STEP_ACTIONS
        } else {
            operation.reflog_actions()
        };
        let text = match operation {
            Operation::Commit { message, .. } if !is_step => {
                message.trim().lines().next().map(str::to_owned)
            }
            _ => None,
        };
        let discards_lines = matches!(
            operation,
            Operation::ApplyLines {
                target: PatchTarget::Discard,
                ..
            }
        );
        let can_wait = is_step || operation.can_wait();
        Self {
            attempt,
            untracked: plan.untracked.clone(),
            sources: plan.sources.clone(),
            combines: can_wait || discards_lines,
            rename: operation.rename(),
            trace: Trace {
                start: start.newest_entry,
                actions: actions.iter().map(|&action| action.to_owned()).collect(),
                text,
                is_sequence: is_step || operation.is_sequence(),
            },
            head: start.head,
            step_of: start
                .interruption
                .map(|step| (step.kind, step.identity.clone())),
            autostash: start.autostash,
            step_files: start.files.cloned(),
            can_wait,
            left: None,
        }
    }

    /// Returns whether Git interrupted this operation, and not one of another app.
    pub fn owns(&self, interruption: &Interruption) -> bool {
        let Interruption { kind, identity, .. } = interruption;
        match &self.step_of {
            // A run that ends early can leave only a part of the files.
            _ if identity.is_empty() => self.can_wait,
            Some(step) => (kind, identity) == (&step.0, &step.1),
            None => {
                let start = self.attempt.before.head.commit;
                let known: BTreeSet<_> = self.sources.iter().copied().chain(start).collect();
                let mut ids = identity.split_whitespace();
                self.can_wait && ids.any(|id| id.parse().is_ok_and(|id| known.contains(&id)))
            }
        }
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
    pub(crate) fn announce(&self, journal: &mut Journal, running: Running) -> Result<(), Error> {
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
        Ok((journal, problem.map(|error| error.to_string())))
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
    fn settle(&self, journal: &mut Journal) -> Result<(), Error> {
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
        let own = interruption.as_ref().filter(|end| running.owns(end));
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
            journal.pending = Some(Pending {
                kind: end.kind,
                identity: end.identity.clone(),
                attempt: running.attempt.clone(),
            });
            journal.running = None;
            return self.write_journal(journal);
        }
        journal.pending = None;
        if interruption.is_none() && running.attempt.footprint.files.has_index() {
            // The rest would block the next operation, or it would hide changes.
            self.leave_interruption()?;
        }
        running.left = Some(self.state_after(running, interruption.is_some())?);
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
        self.can_continue(running.step_files.as_ref().unwrap_or(before), end, &paths)
    }

    /// Reads the state after an operation without the later work of the user.
    fn state_after(&self, running: &Running, is_interrupted: bool) -> Result<Snapshot, Error> {
        let Attempt {
            footprint,
            created,
            before,
            ..
        } = &running.attempt;
        let untracked = [running.untracked.as_slice(), created].concat();
        let files = footprint.files.after_early_end();
        let mut after = self.capture(&files, &untracked, Some(before))?;
        let has_moved = self.remove_later_commits(running, &mut after)?;
        self.remove_later_refs(running, &mut after)?;
        self.remove_later_stashes(running, &mut after)?;

        let mut sources = running.sources.clone();
        sources.extend(after.head.commit.filter(|_| has_moved));
        if matches!(files, FileFootprint::Paths(_)) {
            // The files return to the version in the index.
            sources.push(self.index_state()?.tree);
        }
        let combined = match before.head.commit.zip(before.files) {
            _ if !running.combines => BTreeSet::new(),
            Some((commit, files)) if running.step_of.is_none() || !is_interrupted => {
                let mut paths: BTreeSet<_> =
                    self.changes_between(commit, files)?.into_keys().collect();
                // Git moves the branch after it wrote the files. Until then, no commit
                // contains the content that Git combined.
                if !has_moved || is_interrupted {
                    paths.extend(self.combined_paths(commit, &running.sources)?);
                }
                paths
            }
            _ => return Ok(after),
        };
        let origin = Origin {
            sources,
            combined,
            has_moved,
        };
        if let (Some(before), Some(after)) = (before.files, &mut after.files) {
            *after = self.without_later_changes(before, *after, &origin)?;
        }
        if let (Some(before), Some(after)) = (&before.index, &mut after.index) {
            after.tree = self.without_later_changes(before.tree, after.tree, &origin)?;
            if !running.combines && !after.unmerged.is_empty() {
                after.unmerged.clone_from(&before.unmerged);
            }
        }
        Ok(after)
    }

    /// Lists the files in which an operation can combine `sources` with the commit `head`.
    fn combined_paths(&self, head: Oid, sources: &[Oid]) -> Result<BTreeSet<PathBuf>, Error> {
        let mut paths = BTreeSet::new();
        for source in sources {
            // Git keeps the current version of a file that only the current branch changed.
            let ids = [head.to_string(), source.to_string()];
            let base = self.call(["merge-base"]).args(ids).text_if_found()?;
            match base.and_then(|id| id.parse().ok()) {
                Some(base) => paths.extend(self.changes_between(base, *source)?.into_keys()),
                None => paths.extend(self.paths_in_tree(&source.to_string())?),
            }
            let parent = self.resolve(&format!("{source}^1"));
            // A revert applies the version of the parent. The first commit has none.
            if let Ok(parent) = parent {
                paths.extend(self.changes_between(parent, *source)?.into_keys());
            }
        }
        Ok(paths)
    }

    /// Replaces the position by the last one that the operation reached. A later commit
    /// comes from the user, and an undo must not remove it. Returns whether the operation
    /// moved the position.
    fn remove_later_commits(&self, running: &Running, after: &mut Snapshot) -> Result<bool, Error> {
        let (start, trace) = (&running.head, &running.trace);
        let entries = self.reflog_since(trace.start.as_deref())?;
        let own = entries.iter().enumerate();
        let own = own.take_while(|(position, entry)| trace.explains(*position, entry));
        let own = own.map(|(_, entry)| entry.id).collect::<Vec<_>>();
        let commit = own.last().copied().or(start.commit);
        if own.len() == entries.len() && commit == after.head.commit {
            return Ok(!own.is_empty());
        }
        let is_switch = trace.actions.iter().any(|action| action == "checkout");
        let branch = start.branch.clone();
        let branch = branch.filter(|_| own.is_empty() || !is_switch);
        after.head = Position { branch, commit };
        if let Some(name) = after.head.branch_ref() {
            match commit {
                Some(commit) => after.refs.insert(name, commit),
                None => after.refs.remove(&name),
            };
        }
        Ok(!own.is_empty())
    }

    /// Removes the branches and the tags with a commit that the operation cannot have
    /// given them. An undo then refuses to move them, or it leaves them alone.
    fn remove_later_refs(&self, running: &Running, after: &mut Snapshot) -> Result<(), Error> {
        let Attempt {
            before, footprint, ..
        } = &running.attempt;
        let current = after.head.branch_ref();
        for name in &footprint.refs {
            let id = after.refs.get(name);
            let is_known = id.is_none_or(|id| running.sources.contains(id))
                || id == before.refs.get(name)
                || current.as_ref() == Some(name)
                || name.starts_with("refs/tags/")
                || running.combines && self.is_moved_by_rebase(name)?;
            if !is_known {
                after.refs.remove(name);
            }
        }
        Ok(())
    }

    /// Returns whether a rebase was the last operation that moved a branch.
    fn is_moved_by_rebase(&self, name: &str) -> Result<bool, Error> {
        let call = self.call(["log", "--walk-reflogs", "--max-count=1", "--format=%gs"]);
        let message = call.args([name]).text()?;
        Ok(message.contains("rebase"))
    }

    /// Removes the stashes that the operation cannot have created.
    fn remove_later_stashes(&self, running: &Running, after: &mut Snapshot) -> Result<(), Error> {
        let before = &running.attempt.before;
        let mut later = BTreeSet::new();
        for stash in &after.stashes {
            let is_known = before.stashes.iter().any(|other| other.id == stash.id)
                || stash.message == AUTOSTASH_MESSAGE
                || !running.can_wait && self.contains_changes(stash.id, running)?;
            if !is_known {
                later.insert(stash.id);
            }
        }
        after.stashes.retain(|stash| !later.contains(&stash.id));
        Ok(())
    }

    /// Returns whether a stash contains the files as they were before the operation.
    fn contains_changes(&self, stash: Oid, running: &Running) -> Result<bool, Error> {
        let Some(files) = running.attempt.before.files else {
            return Ok(false);
        };
        let different = self.changes_between(stash, files)?;
        // A stash contains the untracked files in another commit.
        Ok(different
            .keys()
            .all(|path| running.untracked.contains(path)))
    }

    /// Returns the newest entry in the reflog of `HEAD`.
    pub(crate) fn newest_reflog_entry(&self) -> Result<Option<String>, Error> {
        let text = self.reflog(&["--max-count=1"])?;
        Ok((!text.is_empty()).then_some(text))
    }

    /// Reads the reflog of `HEAD`. The newest entry is the first.
    fn reflog(&self, options: &[&str]) -> Result<String, Error> {
        let call = self.call(["log", "--walk-reflogs", "--date=unix"]);
        let call = call.args(["--format=%H %gd %gs"]).args(options);
        match call.args(["HEAD"]).text() {
            // A new repository has no commit.
            Err(Error::Command { .. }) => Ok(String::new()),
            result => result,
        }
    }

    /// Reads the entries after `start` in the reflog of `HEAD`. The oldest is the first.
    fn reflog_since(&self, start: Option<&str>) -> Result<Vec<ReflogEntry>, Error> {
        let text = self.reflog(&[])?;
        let entries = text.lines().take_while(|line| Some(*line) != start);
        let mut entries: Vec<_> = entries.filter_map(ReflogEntry::parse).collect();
        entries.reverse();
        Ok(entries)
    }

    /// Returns the tree after an operation without the versions that the operation cannot
    /// have written.
    ///
    /// If the operation changes such a file, the result contains the version of the
    /// operation. An undo then finds another version, and refuses to replace it.
    fn without_later_changes(
        &self,
        before: Oid,
        after: Oid,
        origin: &Origin,
    ) -> Result<Oid, Error> {
        let mut later = self.changes_between(before, after)?;
        let count = later.len();
        // An undo that brings a deleted file back loses nothing.
        later.retain(|path, (_, after)| after.is_some() && !origin.combined.contains(path));
        let mut versions: BTreeMap<PathBuf, Vec<Entry>> = BTreeMap::new();
        for source in &origin.sources {
            if later.is_empty() {
                break;
            }
            let mut different = self.changes_between(*source, after)?;
            later.retain(|path, (before, _)| {
                let Some((version, _)) = different.remove(path) else {
                    return false;
                };
                if version != *before {
                    versions.insert(path.clone(), Vec::from_iter(version));
                }
                true
            });
        }
        if later.is_empty() {
            return Ok(after);
        }
        if later.len() == count && !origin.has_moved {
            // Nothing shows that the operation started.
            return Ok(before);
        }
        let entries = later
            .into_iter()
            .map(|(path, (before, _))| {
                let version = versions.remove(&path);
                (path, version.unwrap_or_else(|| Vec::from_iter(before)))
            })
            .collect();
        let index = TemporaryIndex::from_tree(self, after)?;
        index.set_entries(&entries, after)?;
        index.write_tree()
    }

    /// Returns what an operation changed before it ended together with the app.
    fn change_until_end(&self, running: &Running) -> Result<Change, Error> {
        let Attempt {
            before, footprint, ..
        } = &running.attempt;
        let after = running.left.as_ref().unwrap_or(before);
        let mut footprint = footprint.clone();
        footprint.files = footprint.files.after_early_end();
        let names = running.rename.as_ref();
        Ok(Change {
            renamed_branch: names.and_then(|names| Rename::between(before, after, names)),
            ..self.change(before.clone(), after.clone(), &footprint)?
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
        let other = interruption.filter(|end| !running.owns(end));
        let obstacle = match problem.or_else(|| other.map(|end| waiting_for(end.kind))) {
            Some(obstacle) => Some(obstacle),
            None => {
                let objects = self.change_until_end(running)?.objects();
                let missing = self.missing_objects(&objects)?;
                obstacle(running.attempt.started_at, &objects, &missing)
            }
        };
        Ok(JournalEntry {
            is_unfinished: true,
            ..JournalEntry::waiting(&running.attempt, obstacle)
        })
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
        self.settle(journal)?;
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
            self.leave_interruption()?;
            // Git moves the changes that it put aside to a new stash.
            let stashes = self.stash_records()?;
            if let Some(left) = &mut running.left {
                let known = left.stashes.clone();
                let new = stashes
                    .into_iter()
                    .filter(|stash| stash.message == AUTOSTASH_MESSAGE && !known.contains(stash));
                left.stashes = new.chain(known.iter().cloned()).collect();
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
        if let Err(error) = self.settle(journal) {
            // An old operation must not block all others.
            log::error!("Cannot find the result of the last operation: {error}");
            journal.running = None;
        }
        let interruption = self.interruption()?;
        let waits = |running: &Running| interruption.as_ref().is_some_and(|end| running.owns(end));
        if !journal.running.as_ref().is_some_and(waits)
            && let Err(error) = self.complete_unfinished(journal)
        {
            log::error!("Cannot record the last operation: {error}");
            journal.running = None;
        }
        Ok(())
    }
}
