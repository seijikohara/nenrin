//! Runs the operations of the user.

use std::{collections::BTreeSet, path::PathBuf};

use crate::{
    Control, Error, JournalEntry, Oid, Operation, Repository, ResetMode,
    change::{Change, NewFiles, Rename},
    interruption::{Interruption, InterruptionKind},
    invocation::Invocation,
    journal::{Attempt, Journal, Pending, Record, now},
    snapshot::{FileFootprint, Snapshot, conflicts},
    undo::waiting_for,
};

/// Explains how the user returns to the state before an operation that ended early.
const UNDO: &str = "An undo restores the previous state";

/// The result of an operation that did not fail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The operation is complete. The text contains the messages of Git.
    Done(String),
    /// The operation waits until the user resolves conflicts, or until the user
    /// changes a commit of a rebase.
    Interrupted(String),
}

/// What [`Repository::perform`] did.
#[derive(Debug)]
pub struct Execution {
    /// The messages of Git, or the reason for the end.
    pub result: Result<Outcome, Error>,
    /// The entry that the operation added to the list of operations. An operation
    /// without an effect on this Mac has none. A failed operation has one if it changed
    /// a part of the repository. A step of an operation that still waits belongs to the
    /// entry of that operation.
    pub entry: Option<JournalEntry>,
}

/// What [`Repository::record`] added to the journal.
#[derive(Default)]
struct Recorded {
    entry: Option<JournalEntry>,
    /// What remains of an operation that ended early.
    remains: Option<String>,
}

/// The end of a run of Git, as far as the journal needs it.
struct End<'a> {
    /// The operation that waits for the user.
    interruption: Option<Interruption>,
    /// Whether Git ended before the operation was complete.
    is_partial: bool,
    /// The untracked files that the run could replace or delete.
    untracked: &'a [PathBuf],
    /// Whether the run belongs to an operation that Git interrupted earlier.
    is_step: bool,
    /// Whether the app ended during an earlier step.
    had_early_end: bool,
    /// The commit with the changes that the interrupted operation put aside.
    autostash: Option<Oid>,
}

/// The state before a run of Git, as far as it explains the state afterwards.
struct Start {
    interruption: Option<Interruption>,
    had_conflicts: bool,
    /// The commit with the changes that Git put aside in an earlier step.
    autostash: Option<Oid>,
    /// The files before a step of an interrupted operation.
    files: Option<Snapshot>,
}

impl Repository {
    /// Changes the repository, and records the change for [`Self::undo`].
    ///
    /// Another window can perform operations at the same time. The result contains only
    /// the entry of this operation.
    ///
    /// # Errors
    ///
    /// The result is [`Error::Outdated`] if the repository differs from the state that the
    /// operation describes. Nothing changes then.
    ///
    /// The result is another error if Git rejects the operation, or if the user cancels it.
    /// The repository then has its previous state, except for the parts that Git
    /// had finished. The error explains these parts, and an undo reverses them. The
    /// uncommitted changes are in the working tree or in a stash.
    pub fn perform(&self, operation: &Operation, control: &Control) -> Execution {
        let mut entry = None;
        let result = self.run_and_record(operation, control, &mut entry);
        Execution { result, entry }
    }

    /// Stores the new entry in `entry`, also if the operation fails.
    fn run_and_record(
        &self,
        operation: &Operation,
        control: &Control,
        entry: &mut Option<JournalEntry>,
    ) -> Result<Outcome, Error> {
        operation.check_names()?;
        if operation.is_transfer() {
            return self.transfer(operation, control);
        }
        let mut commands = Vec::new();
        let mut messages = Vec::new();
        if let Some(preparation) = operation.preparation() {
            commands.push(preparation.display());
            messages.push(preparation.run(self, control)?);
        }

        let _lock = self.lock_journal()?;
        self.check_seen(operation)?;
        let mut journal = self.read_journal()?;
        self.make_room(&mut journal)?;
        let interruption = self.interruption()?;
        operation.check_step(interruption.as_ref())?;
        let is_waiting = |pending: &mut Pending| pending.waits_at(interruption.as_ref());
        journal.pending.take_if(|pending| !is_waiting(pending));
        let plan = self.plan(operation, interruption.as_ref())?;
        // The state between two steps of an interrupted operation is not complete.
        // The journal contains such an operation as a whole.
        let is_step = interruption.is_some() && !plan.is_independent();
        let mut attempt = match plan.footprint.clone() {
            _ if is_step => {
                let unfinished = journal.unfinished.as_ref().map(|running| &running.attempt);
                let pending = journal.pending.as_ref().map(|pending| &pending.attempt);
                let known = unfinished.or(pending).cloned();
                let kind = interruption.as_ref().map(|interruption| interruption.kind);
                // Another program always starts the application of patches.
                if known.is_none() && operation.is_step() && kind == Some(InterruptionKind::Patches)
                {
                    self.attempt_of_patches(journal.new_id())?
                } else {
                    known
                }
            }
            Some(footprint) => {
                let before = self.capture(&footprint.files, &plan.untracked, None)?;
                let has_other_files = footprint.files.has_other_files();
                let names = has_other_files.then(|| self.untracked_names());
                let is_index_only = footprint.files == FileFootprint::Index;
                let result = is_index_only.then(|| self.expected_commit(operation, &before));
                Some(Attempt {
                    id: journal.new_id(),
                    title: title(operation, before.head.branch.as_deref()),
                    commands: Vec::new(),
                    started_at: now(),
                    footprint,
                    created: self.paths_without_file(&plan.written, &before)?,
                    untracked_names: names.transpose()?,
                    result: result.transpose()?.flatten(),
                    before,
                })
            }
            None => None,
        };
        let start = Start {
            had_conflicts: operation.can_wait() && !self.unmerged_entries()?.is_empty(),
            autostash: self.autostash()?,
            files: match &attempt {
                Some(attempt) if is_step => {
                    Some(self.capture(&attempt.footprint.files, &attempt.created, None)?)
                }
                _ => None,
            },
            interruption,
        };

        if matches!(operation, Operation::Skip { .. } | Operation::Abort { .. })
            && let Err(error) = self.refresh_times()
        {
            // Git reports the problem itself if it cannot continue.
            log::warn!("Cannot refresh the index: {error}");
        }

        // The app can end before the operation does. The file then contains everything that
        // the way back needs.
        let process_file = self.process_file();
        let planned = plan.commands();
        if let Some(attempt) = attempt.clone().filter(|_| !planned.is_empty()) {
            let commands = [&attempt.commands, &commands]
                .into_iter()
                .flatten()
                .cloned();
            let attempt = Attempt {
                commands: commands.chain(planned).collect(),
                ..attempt
            };
            let autostash = start.autostash.filter(|_| is_step);
            self.announce(&mut journal, operation, &plan, attempt, autostash)?;
        }
        let mut run = |invocation: &Invocation, control: &Control| {
            commands.push(invocation.display());
            let call = invocation.call(self).process_file(process_file.clone());
            call.run(control)
        };
        let mut invocations = plan.invocations.iter();
        let mut result = invocations.try_for_each(|invocation| {
            messages.push(run(invocation, control)?);
            Ok(())
        });
        if let (Ok(()), Some((id, _))) = (&result, &plan.deleted_stash) {
            let deletion = self.drop_stash(*id, control, &mut run);
            result = deletion.map(|message| messages.push(message));
        }

        let mut end = self.interruption()?;
        // Another app can start an operation in the meantime. That one belongs neither
        // to the entry nor to the parts that a failure leaves.
        let can_interrupt = is_step || operation.can_wait();
        let waits = operation.can_wait()
            && self.waits(
                &start,
                end.as_ref(),
                attempt.as_ref(),
                result.as_ref().err(),
            )?;
        // A stopped operation must not wait for the user.
        let stays = waits
            || result.is_ok()
            || attempt.is_none()
            || self.is_unchanged(operation, &start, end.as_ref(), attempt.as_ref())?;
        if !plan.is_independent() && (end.is_none() || can_interrupt && !stays) {
            // The error of the operation itself explains more to the user.
            if let Err(error) = self.leave_interruption() {
                log::error!("Cannot leave the interrupted operation: {error}");
            }
            end = self.interruption()?;
        }
        if let Some(id) = start.autostash
            && result.is_err()
            && self.autostash()? != Some(id)
            && let Err(error) = self.keep_autostash(id)
        {
            log::error!("Cannot add the changes of the commit {id} to the stashes: {error}");
        }
        if let Some(attempt) = &mut attempt {
            attempt.commands.append(&mut commands);
            if is_step && end.is_none() && !operation.completes() {
                attempt.title = operation.title();
            }
        }
        // A failed operation can have finished some parts, such as the deletion of
        // the first of two branches, or the change of some files. The user can undo
        // these parts, too.
        let is_partial = result.is_err() && !waits;
        journal.running = None;
        let pending = journal.pending.take_if(|_| is_step);
        let early = pending.filter(|pending| pending.had_early_end);
        let had_early_end = early.is_some();
        if end.is_none() && matches!(operation, Operation::Abort { .. }) {
            // The abort did not always restore the state before the operation.
            journal.unfinished = early.map(Into::into).or(journal.unfinished);
        }
        let recorded = attempt.map_or(Ok(Recorded::default()), |attempt| {
            if is_step && journal.unfinished.is_some() {
                let entry = self.add_step(&mut journal, attempt.commands)?;
                let remains = entry
                    .as_ref()
                    .filter(|_| is_partial)
                    .map(|_| UNDO.to_owned());
                return Ok(Recorded { entry, remains });
            }
            let end = End {
                interruption: end.clone().filter(|_| can_interrupt),
                is_partial,
                untracked: &plan.untracked,
                is_step,
                had_early_end,
                autostash: start.autostash,
            };
            self.record(&mut journal, attempt, operation, end)
        });
        let recorded = recorded.map(|recorded| {
            let new = recorded.entry.filter(|_| !is_step || end.is_none());
            *entry = new.map(|entry| JournalEntry {
                obstacle: end.as_ref().map(|end| waiting_for(end.kind)),
                ..entry
            });
            recorded.remains
        });
        match result {
            Err(Error::Command { message, .. }) if waits => {
                recorded?;
                Ok(Outcome::Interrupted(message))
            }
            Err(error) => {
                let remains = recorded.unwrap_or_else(|error| {
                    log::error!("Cannot record the failed operation: {error}");
                    None
                });
                Err(match (error, remains, &end) {
                    (Error::Canceled, Some(remains), _) => Error::Stopped(remains),
                    (Error::Canceled, None, Some(end)) => {
                        Error::Stopped(self.explain_interruption(end)?)
                    }
                    (
                        Error::Command {
                            command, message, ..
                        },
                        remains,
                        _,
                    ) => Error::Command {
                        command,
                        message,
                        remains,
                    },
                    (error, ..) => error,
                })
            }
            Ok(()) => {
                recorded?;
                let text = joined(messages);
                Ok(if waits {
                    Outcome::Interrupted(text)
                } else {
                    Outcome::Done(text)
                })
            }
        }
    }

    /// Updates the times in the index of the files that have the same content as before.
    ///
    /// The user can have changed a file, and then returned it to its old content. Git would
    /// refuse to replace such a file at the end of a merge.
    fn refresh_times(&self) -> Result<(), Error> {
        // No hook expects a change of the index at this point.
        let options = ["-c", "core.hooksPath=/dev/null"];
        let call = self.call(options).args(["update-index", "-q", "--refresh"]);
        // The exit code 1 means that some files have changes or conflicts.
        call.text_if_found().map(drop)
    }

    /// Returns whether Git waits until the user resolves a conflict or changes a
    /// commit.
    ///
    /// Git returns the same exit code for a conflict and for an error. The state of
    /// the repository shows the difference.
    fn waits(
        &self,
        start: &Start,
        end: Option<&Interruption>,
        attempt: Option<&Attempt>,
        error: Option<&Error>,
    ) -> Result<bool, Error> {
        if matches!(error, Some(Error::Canceled)) {
            return Ok(false);
        }
        if !start.had_conflicts && !self.unmerged_entries()?.is_empty() {
            return Ok(true);
        }
        let Some(end) = end.filter(|end| Some(*end) != start.interruption.as_ref()) else {
            return Ok(false);
        };
        match attempt {
            Some(attempt) if error.is_some() => {
                let before = start.files.as_ref().unwrap_or(&attempt.before);
                self.can_continue(before, end, &attempt.created)
            }
            _ => Ok(true),
        }
    }

    /// Returns whether the user can complete an operation that failed without a
    /// conflict, for example because a hook refused a commit.
    ///
    /// `before` is the state before the run, and `created` contains the files that the run
    /// can create.
    fn can_continue(
        &self,
        before: &Snapshot,
        end: &Interruption,
        created: &[PathBuf],
    ) -> Result<bool, Error> {
        // Git writes the index after the files. A new difference means that Git ended in
        // the middle of a commit. An abort would then keep the changed files, or fail.
        Ok(self.has_known_commit(before, end)? && self.unstaged_since(before, created)?.is_empty())
    }

    /// Returns whether Git can continue and abort at the current commit.
    fn has_known_commit(&self, before: &Snapshot, end: &Interruption) -> Result<bool, Error> {
        // Git can refuse the first commit of a sequence, and nevertheless wait. An
        // abort would then delete the staged changes.
        let is_refused = !end.has_commit && end.head == before.head.commit;
        Ok(end.is_usable && !is_refused && self.is_reversible(end, before.head.commit)?)
    }

    /// Lists the files with new differences between the index and the disk. The result
    /// contains neither the files with a conflict nor the ones that Git wrote completely.
    fn unstaged_since(
        &self,
        before: &Snapshot,
        created: &[PathBuf],
    ) -> Result<BTreeSet<PathBuf>, Error> {
        let after = self.capture(&FileFootprint::Checkout, created, Some(before))?;
        let (Some(index_before), Some(files_before), Some(index), Some(files)) =
            (&before.index, before.files, after.index, after.files)
        else {
            return Ok(BTreeSet::new());
        };
        let mut unstaged = self.changes_between(index.tree, files)?;
        // The user resolves the conflicts in the files.
        for path in conflicts(&index.unmerged).keys() {
            unstaged.remove(path);
        }
        let unstaged_before = self.changes_between(index_before.tree, files_before)?;
        let changes = self.changes_between(files_before, files)?;
        unstaged
            .retain(|path, _| !unstaged_before.contains_key(path) || changes.contains_key(path));
        self.leave_out_files_from_git(index.tree, &mut unstaged)?;
        Ok(unstaged.into_keys().collect())
    }

    /// Returns whether an operation that ended early left the interrupted operation
    /// as it was.
    ///
    /// After a change, Git could leave out a commit when it continues. It could also
    /// refuse to abort because of the files that it changed itself.
    fn is_unchanged(
        &self,
        operation: &Operation,
        start: &Start,
        end: Option<&Interruption>,
        attempt: Option<&Attempt>,
    ) -> Result<bool, Error> {
        if start.interruption.is_none()
            || !end.is_some_and(|end| end.is_usable)
            || self.autostash()? != start.autostash
        {
            return Ok(false);
        }
        if !operation.is_step() {
            return Ok(true);
        }
        if end != start.interruption.as_ref() {
            return Ok(false);
        }
        Ok(match (attempt, &start.files) {
            // The commit of the user is the first part of the step. Until then, Git
            // changes no files.
            (Some(attempt), Some(before)) if !matches!(operation, Operation::Continue { .. }) => {
                let files = &attempt.footprint.files;
                let after = self.capture(files, &attempt.created, Some(before))?;
                after.index == before.index && after.files == before.files
            }
            _ => true,
        })
    }

    /// Returns the paths that have no file in a snapshot.
    pub(crate) fn paths_without_file(
        &self,
        paths: &BTreeSet<PathBuf>,
        snapshot: &Snapshot,
    ) -> Result<Vec<PathBuf>, Error> {
        let Some(tree) = snapshot.files.filter(|_| !paths.is_empty()) else {
            return Ok(Vec::new());
        };
        let files = self.paths_in_tree(&tree.to_string())?;
        Ok(paths.difference(&files).cloned().collect())
    }

    /// Exchanges commits with a remote.
    ///
    /// The run can take minutes, but it changes neither the files nor the local
    /// branches. The user can perform other operations in the meantime.
    fn transfer(&self, operation: &Operation, control: &Control) -> Result<Outcome, Error> {
        let messages = operation
            .invocations()
            .unwrap_or_default()
            .iter()
            .map(|invocation| invocation.run(self, control))
            .collect::<Result<_, _>>()?;
        Ok(Outcome::Done(joined(messages)))
    }

    /// Adds an operation to the journal if Git does not wait for the user. The result
    /// explains what remains of an operation that ended early.
    fn record(
        &self,
        journal: &mut Journal,
        attempt: Attempt,
        operation: &Operation,
        end: End<'_>,
    ) -> Result<Recorded, Error> {
        let mut recorded = Recorded::default();
        let (is_partial, had_early_end) = (end.is_partial, end.had_early_end);
        if let Some(end) = end.interruption {
            recorded.entry = Some(JournalEntry::waiting(&attempt, None));
            journal.pending = Some(Pending {
                kind: end.kind,
                mark: end.mark,
                had_early_end,
                attempt,
            });
        } else if !matches!(operation, Operation::Abort { .. }) || is_partial {
            let Attempt {
                mut footprint,
                before,
                created,
                untracked_names,
                ..
            } = attempt;
            let new_files = NewFiles::new(&created, untracked_names.as_deref());
            let mut untracked = end.untracked.to_vec();
            if is_partial {
                untracked.extend(created);
                footprint.files = footprint.files.after_early_end();
            }
            let mut after = self.capture(&footprint.files, &untracked, Some(&before))?;
            if end.is_step || operation.can_wait() {
                // All other operations change only the branches in their arguments.
                self.keep_other_moves(&before, &mut after, &footprint)?;
            }
            if let Operation::ApplyStash { id, .. } = operation {
                self.leave_out_saved_files(*id, &before, &mut after)?;
            }
            let autostash = if end.is_step {
                end.autostash
            } else {
                self.new_autostash(&before, &after)?
            };
            let names = operation.rename();
            let renamed_branch = names.and_then(|names| Rename::between(&before, &after, &names));
            let changes = if is_partial {
                self.explain_changes(operation, &before, &after)?
            } else {
                String::new()
            };
            let change = Change {
                renamed_branch,
                ..self.change(before, after, &footprint, autostash, &new_files)?
            };
            if !change.is_empty() {
                recorded.remains = is_partial.then_some(changes);
                if let Err(error) = self.renew_objects(&change.objects()) {
                    // The journal reports the objects that Git deletes too early.
                    log::warn!("Cannot renew the previous state: {error}");
                }
                let record = Record {
                    id: journal.new_id(),
                    title: attempt.title,
                    commands: attempt.commands,
                    performed_at: now(),
                    is_undone: false,
                    is_unfinished: false,
                    leaves_out_older_files: true,
                    obstacle: None,
                    change,
                };
                recorded.entry = Some(JournalEntry::new(&record, None));
                journal.push(record);
            }
        }
        self.write_journal(journal)?;
        Ok(recorded)
    }

    /// Explains where the uncommitted changes are after an operation that ended
    /// early, and how the user returns to the previous state.
    fn explain_changes(
        &self,
        operation: &Operation,
        before: &Snapshot,
        after: &Snapshot,
    ) -> Result<String, Error> {
        if !self.has_changes(before)? {
            return Ok(UNDO.to_owned());
        }
        let stash = after
            .stashes
            .iter()
            .find(|stash| !before.stashes.contains(stash));
        Ok(match stash {
            Some(stash) => format!(
                "Your uncommitted changes are in the stash “{}”. {UNDO}",
                stash.message
            ),
            None if operation.discards_changes() => {
                format!("{UNDO} together with your uncommitted changes")
            }
            None => format!("Your uncommitted changes are in the working tree. {UNDO}"),
        })
    }

    /// Returns whether a snapshot contains changes without a commit.
    fn has_changes(&self, snapshot: &Snapshot) -> Result<bool, Error> {
        let Some(index) = &snapshot.index else {
            return Ok(false);
        };
        if snapshot.files.is_some_and(|files| files != index.tree) || !index.unmerged.is_empty() {
            return Ok(true);
        }
        let Some(commit) = snapshot.head.commit else {
            return Ok(true);
        };
        let tree = self.call(["rev-parse", &format!("{commit}^{{tree}}")]);
        Ok(tree.text()? != index.tree.to_string())
    }

    /// Explains that the user stopped a step, but not the whole operation.
    fn explain_interruption(&self, interruption: &Interruption) -> Result<String, Error> {
        let mut text = waiting_for(interruption.kind);
        if self.autostash()?.is_some() {
            text.push_str(". Git then puts your uncommitted changes back");
        }
        Ok(text)
    }
}

/// Combines the messages of all runs of Git.
fn joined(mut messages: Vec<String>) -> String {
    messages.retain(|message| !message.is_empty());
    messages.join("\n")
}

impl Operation {
    /// Returns whether the operation only exchanges commits with a remote. Such an
    /// operation can run at the same time as other operations.
    pub fn is_transfer(&self) -> bool {
        matches!(
            self,
            Self::Fetch
                | Self::FetchRemote { .. }
                | Self::Push { .. }
                | Self::PushTag { .. }
                | Self::DeleteRemoteBranch(_)
        )
    }

    /// Returns the old and the new name of a branch.
    pub(crate) fn rename(&self) -> Option<(String, String)> {
        match self {
            Self::RenameBranch { from, to } => Some((from.clone(), to.clone())),
            _ => None,
        }
    }

    /// Returns whether Git can interrupt the operation because of a conflict.
    pub(crate) fn can_wait(&self) -> bool {
        matches!(
            self,
            Self::Merge { .. }
                | Self::Rebase { .. }
                | Self::RebaseCommits { .. }
                | Self::CherryPick { .. }
                | Self::Revert { .. }
                | Self::Pull { .. }
                | Self::ApplyStash { .. }
                | Self::Continue { .. }
                | Self::Skip { .. }
        )
    }

    /// Returns whether the operation removes uncommitted changes on purpose.
    fn discards_changes(&self) -> bool {
        matches!(
            self,
            Self::Discard { .. }
                | Self::Reset {
                    mode: ResetMode::Hard,
                    ..
                }
        )
    }

    /// Returns whether the operation is a step of an interrupted operation.
    pub(crate) fn is_step(&self) -> bool {
        matches!(
            self,
            Self::Continue { .. } | Self::Skip { .. } | Self::Abort { .. }
        )
    }

    /// Returns whether the operation is the last step of an interrupted operation.
    /// Other operations, such as a reset, end the interrupted operation without its
    /// result.
    fn completes(&self) -> bool {
        matches!(
            self,
            Self::Continue { .. } | Self::Skip { .. } | Self::Commit { .. }
        )
    }
}

/// Describes an operation for the journal. In contrast to [`Operation::title`],
/// the description of a merge contains the current branch.
fn title(operation: &Operation, branch: Option<&str>) -> String {
    match (operation, branch) {
        (Operation::Merge { .. }, Some(branch)) => {
            format!("{} into {branch}", operation.title())
        }
        _ => operation.title(),
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, sync::mpsc, thread, time::Duration};

    use super::*;
    use crate::{PullMode, RemoteBranchName, testing::TestRepository};

    fn perform(test: &TestRepository, operation: Operation) -> Result<Outcome, Error> {
        test.repository()
            .perform(&operation, &Control::default())
            .result
    }

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    fn origin(branch: &str) -> RemoteBranchName {
        RemoteBranchName {
            remote: "origin".to_owned(),
            branch: branch.to_owned(),
        }
    }

    fn push(branch: &str, replaces: Option<Oid>) -> Operation {
        Operation::Push {
            branch: branch.to_owned(),
            destination: origin("work"),
            replaces,
        }
    }

    #[test]
    fn a_transfer_does_not_wait_for_another_operation() {
        /// A transfer to a folder ends much earlier.
        const TIMEOUT: Duration = Duration::from_secs(20);
        let test = TestRepository::new();
        test.commit("Start");
        test.add_origin();
        let _lock = test.repository().lock_journal().unwrap();
        let (sender, results) = mpsc::channel();
        let repository = test.repository().clone();
        thread::spawn(move || {
            for operation in [push("main", None), Operation::Fetch] {
                let result = repository.perform(&operation, &Control::default()).result;
                sender.send(result.is_ok()).unwrap();
            }
        });
        for _ in 0..2 {
            assert_eq!(results.recv_timeout(TIMEOUT), Ok(true));
        }
    }

    #[test]
    fn files_with_unusual_names_enter_and_leave_the_index() {
        let test = TestRepository::new();
        let names = ["-a", "*.txt", ":b", "c\nd", "日本 語.txt", "folder/e"];
        for name in names.iter().chain(&["f.txt"]) {
            test.write(name, "text\n");
        }
        let staged = || test.git(&["ls-files", "-z"]).split_terminator('\0').count();
        // The first round has no commit yet.
        for _ in 0..2 {
            let before = staged();
            perform(
                &test,
                Operation::Stage {
                    paths: paths(&names),
                },
            )
            .unwrap();
            assert_eq!(staged(), before + names.len());
            perform(
                &test,
                Operation::Unstage {
                    paths: paths(&names),
                },
            )
            .unwrap();
            assert_eq!(staged(), before);
            test.git(&["commit", "--allow-empty", "--message", "Start"]);
        }
        // An empty list does not mean all files.
        for operation in [
            Operation::Stage { paths: Vec::new() },
            Operation::Unstage { paths: Vec::new() },
            Operation::Discard {
                paths: Vec::new(),
                without_undo: false,
            },
        ] {
            assert_eq!(
                perform(&test, operation).unwrap(),
                Outcome::Done(String::new())
            );
        }
        assert_eq!(staged(), 0);
        assert_eq!(test.read("-a").as_deref(), Some("text\n"));
        assert!(test.repository().journal().unwrap().is_empty());
    }

    #[test]
    fn a_deleted_file_enters_the_index() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "Start");
        fs::remove_file(test.repository().root().join("a.txt")).unwrap();
        perform(
            &test,
            Operation::Stage {
                paths: paths(&["a.txt"]),
            },
        )
        .unwrap();
        assert_eq!(test.git(&["status", "--short"]), "D  a.txt");
        perform(
            &test,
            Operation::Unstage {
                paths: paths(&["a.txt"]),
            },
        )
        .unwrap();
        assert_eq!(test.git(&["status", "--short"]), " D a.txt");
    }

    #[test]
    fn a_push_replaces_only_known_commits() {
        let test = TestRepository::new();
        let folder = test.add_origin();
        test.commit_file("a.txt", "1\n", "One");
        perform(&test, push("main", None)).unwrap();
        assert_eq!(
            test.git(&["rev-parse", "--abbrev-ref", "main@{upstream}"]),
            "origin/work"
        );
        let first = test.tip("main");
        test.git(&["commit", "--amend", "--message", "Changed"]);
        assert!(matches!(
            perform(&test, push("main", None)),
            Err(Error::Command { .. })
        ));
        perform(&test, push("main", Some(first))).unwrap();
        let tip = || test.git_in(&folder, &["rev-parse", "refs/heads/work"]);
        let known = test.tip("main");
        assert_eq!(tip(), known.to_string());

        // Another person replaces the branch. A fetch of another app reads the new
        // commit, but the user has not seen it.
        let other = test.git(&["commit-tree", "HEAD^{tree}", "-m", "Other"]);
        test.git(&[
            "push",
            "--force",
            "origin",
            &format!("{other}:refs/heads/work"),
        ]);
        test.git(&["fetch", "origin"]);
        test.git(&["commit", "--amend", "--message", "Again"]);
        assert!(perform(&test, push("main", Some(known))).is_err());
        assert_eq!(tip(), other);
        assert!(test.repository().journal().unwrap().is_empty());
    }

    #[test]
    fn remotes_and_their_branches_change() {
        let test = TestRepository::new();
        let folder = test.beside("other.git").to_string_lossy().into_owned();
        test.git(&["init", "--bare", &folder]);
        test.commit("Start");
        let name = || "origin".to_owned();
        for operation in [
            Operation::AddRemote {
                name: name(),
                url: "missing".to_owned(),
            },
            Operation::SetRemoteUrl {
                name: name(),
                url: folder.clone(),
            },
            push("main", None),
            Operation::CreateTag {
                name: "v1".to_owned(),
                target: "main".to_owned(),
                message: String::new(),
            },
            Operation::PushTag {
                remote: name(),
                name: "v1".to_owned(),
            },
            Operation::SetUpstream {
                branch: "main".to_owned(),
                upstream: None,
            },
            Operation::SetUpstream {
                branch: "main".to_owned(),
                upstream: Some("origin/work".to_owned()),
            },
            Operation::Pull {
                mode: PullMode::FastForward,
                head: test.repository().head().unwrap(),
                upstream: Some("origin/work".to_owned()),
            },
        ] {
            perform(&test, operation).unwrap();
        }
        let refs = || {
            test.git(&["ls-remote", "origin"])
                .lines()
                .map(|line| line.split('\t').nth(1).unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(refs(), ["refs/heads/work", "refs/tags/v1"]);
        perform(&test, Operation::DeleteRemoteBranch(origin("work"))).unwrap();
        assert_eq!(refs(), ["refs/tags/v1"]);
        perform(&test, Operation::Fetch).unwrap();
        perform(&test, Operation::RemoveRemote { name: name() }).unwrap();
        assert_eq!(test.git(&["remote"]), "");
        let journal = test.repository().journal().unwrap();
        assert_eq!(journal.len(), 1, "only the tag: {journal:?}");
    }

    #[test]
    fn a_worktree_appears_and_disappears() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "Start");
        let path = test.beside("-new tree");
        let add = |start: Option<&str>| Operation::AddWorktree {
            path: path.clone(),
            branch: "work".to_owned(),
            start: start.map(str::to_owned),
        };
        perform(&test, add(Some("main"))).unwrap();
        let linked = Repository::open(test.repository().git(), &path).unwrap();
        assert_eq!(linked.head().unwrap().branch(), Some("work"));
        fs::write(path.join("a.txt"), "changed\n").unwrap();
        let remove = |discards_changes| Operation::RemoveWorktree {
            path: path.clone(),
            discards_changes,
        };
        assert!(perform(&test, remove(false)).is_err());
        perform(&test, remove(true)).unwrap();
        assert!(!path.exists());
        perform(&test, add(None)).unwrap();
        fs::rename(&path, test.beside("moved")).unwrap();
        perform(&test, Operation::PruneWorktrees).unwrap();
        assert_eq!(test.git(&["worktree", "list"]).lines().count(), 1);
        assert!(test.repository().journal().unwrap().is_empty());
    }

    #[test]
    fn submodules_get_the_commit_of_the_repository() {
        let test = TestRepository::new();
        let library = test.beside("library");
        let name = library.to_string_lossy().into_owned();
        test.git(&["init", &name]);
        fs::write(library.join("a.txt"), "a\n").unwrap();
        test.git_in(&library, &["add", "a.txt"]);
        test.git_in(&library, &["commit", "--message", "One"]);
        test.git(&["submodule", "add", &name, "library"]);
        test.commit("Add the library");
        test.git(&["submodule", "deinit", "--force", "library"]);
        assert_eq!(test.read("library/a.txt"), None);
        perform(&test, Operation::UpdateSubmodules).unwrap();
        assert_eq!(test.read("library/a.txt").as_deref(), Some("a\n"));
    }

    #[test]
    fn a_step_needs_an_interrupted_operation() {
        let test = TestRepository::new();
        test.commit("Start");
        let step = None;
        for operation in [
            Operation::Continue { step },
            Operation::Skip { step },
            Operation::Abort { step },
        ] {
            let result = perform(&test, operation);
            assert!(matches!(result, Err(Error::NotPossible(_))), "{result:?}");
        }
        test.commit_file("a.txt", "a\n", "Next");
        test.git(&["bisect", "start", "HEAD", "HEAD~1"]);
        perform(&test, Operation::Abort { step }).unwrap();
        assert!(!test.repository().is_bisecting());
    }

    #[test]
    fn a_target_can_have_the_name_of_a_file() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "1\n", "One");
        test.commit_file("first", "a file\n", "Two");
        test.git(&["branch", "first", &first.to_string()]);
        let reset = Operation::Reset {
            target: "first".to_owned(),
            mode: ResetMode::Hard,
            head: test.repository().head().unwrap(),
            without_undo: false,
        };
        perform(&test, reset).unwrap();
        assert_eq!(test.tip("main"), first);
    }

    #[test]
    fn a_canceled_operation_does_not_start() {
        let test = TestRepository::new();
        test.write("a.txt", "a\n");
        let control = Control::default();
        control.cancel();
        let stage = Operation::Stage {
            paths: paths(&["a.txt"]),
        };
        let result = test.repository().perform(&stage, &control).result;
        assert!(matches!(result, Err(Error::Canceled)), "{result:?}");
        assert!(!test.repository().git_folder().join("index").exists());
    }
}
