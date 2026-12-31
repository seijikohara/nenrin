//! The list of operations, and the way back to the state before them.

use std::collections::BTreeSet;

use crate::{
    Error, Head, Oid, Repository, UndoPreview,
    change::Change,
    interruption::InterruptionKind,
    journal::{Attempt, Journal, Pending, Record, now},
    restore::OBJECTS_ARE_MISSING,
    seen::Difference,
};

/// The time in seconds that Git keeps objects that nothing refers to.
const OBJECT_LIFETIME: i64 = 14 * 24 * 60 * 60;

/// An operation that changed the repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalEntry {
    /// The number of the entry. Later entries have higher numbers.
    pub id: u64,
    /// The description, such as "Merge feature into main".
    pub title: String,
    /// The Git commands that ran, as the user would write them in a terminal.
    pub commands: Vec<String>,
    /// The time in seconds since 1970.
    pub performed_at: i64,
    /// Whether [`Repository::undo`] reversed the operation.
    pub is_undone: bool,
    /// Whether the app ended before the operation did. The entry can then contain later
    /// work, and [`Repository::preview_undo`] describes everything that an undo changes.
    pub is_unfinished: bool,
    /// Why the operation cannot be undone. `None` means that an undo is possible.
    pub obstacle: Option<String>,
}

impl JournalEntry {
    pub(crate) fn new(record: &Record, obstacle: Option<String>) -> Self {
        Self {
            id: record.id,
            title: record.title.clone(),
            commands: record.commands.clone(),
            performed_at: record.performed_at,
            is_undone: record.is_undone,
            is_unfinished: record.is_unfinished,
            obstacle,
        }
    }

    /// Describes an operation that waits for the user.
    pub(crate) fn waiting(attempt: &Attempt, obstacle: Option<String>) -> Self {
        Self {
            id: attempt.id,
            title: attempt.title.clone(),
            commands: attempt.commands.clone(),
            performed_at: attempt.started_at,
            is_undone: false,
            is_unfinished: false,
            obstacle,
        }
    }
}

/// What [`Repository::undo`] or [`Repository::redo`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalStep {
    /// The entry with its new state.
    pub entry: JournalEntry,
    /// The position afterwards. The next step of a series starts there.
    pub head: Head,
}

/// The direction of a step through the list of operations.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Undo,
    Redo,
}

impl Repository {
    /// Lists the operations in this working tree. The newest is the first.
    ///
    /// An operation that waits for the user is also in the list. It disappears if
    /// the user aborts it.
    ///
    /// The first call after the end of the app also records the operation that ended
    /// together with it. The current state becomes the state after the operation.
    ///
    /// # Errors
    ///
    /// Returns an error if the list is not readable.
    pub fn journal(&self) -> Result<Vec<JournalEntry>, Error> {
        let (journal, problem) = self.current_journal()?;
        let interruption = self.interruption()?;
        let unfinished =
            Self::unfinished_entries(&journal, problem.as_ref(), interruption.as_ref());
        let waits = interruption
            .as_ref()
            .map(|interruption| waiting_for(interruption.kind));
        let pending = journal
            .pending
            .filter(|pending| pending.waits_at(interruption.as_ref()))
            .filter(|pending| {
                unfinished
                    .iter()
                    .all(|entry| entry.id != pending.attempt.id)
            });
        let objects = journal
            .entries
            .iter()
            .flat_map(|record| record.change.objects())
            .collect();
        let missing = self.missing_objects(&objects)?;
        let complete = journal.entries.iter().rev().map(|record| {
            let objects = record.change.objects();
            let obstacle = waits
                .clone()
                .or_else(|| record.obstacle.clone())
                .or_else(|| obstacle(record.performed_at, &objects, &missing));
            JournalEntry::new(record, obstacle)
        });
        let waiting =
            pending.map(|Pending { attempt, .. }| JournalEntry::waiting(&attempt, waits.clone()));
        Ok(unfinished
            .into_iter()
            .chain(waiting)
            .chain(complete)
            .collect())
    }

    /// Reverses the operation `id`. It must be the newest operation that is not
    /// undone. Only the branches and the files that the operation changed get their
    /// previous state.
    ///
    /// `head` is the position that the user saw. The position after the operation is
    /// also correct, because the user can undo an operation before the window reads the
    /// repository again.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Outdated`] if another operation is the newest one, or if the
    /// position differs, [`Error::ChangedSince`] if a later change would be lost,
    /// [`Error::NothingToUndo`] if there is no operation, and
    /// [`Error::NotPossible`] if an interrupted operation waits for the user or if
    /// the previous state is not available any more.
    pub fn undo(&self, id: u64, head: &Head) -> Result<JournalStep, Error> {
        self.step(Direction::Undo, id, head)
    }

    /// Repeats the operation `id`. It must be the operation that [`Self::undo`]
    /// reversed last. `head` is the position that the user saw.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::undo`].
    pub fn redo(&self, id: u64, head: &Head) -> Result<JournalStep, Error> {
        self.step(Direction::Redo, id, head)
    }

    /// Describes everything that an undo of the operation `id` changes. The undo of an
    /// operation that ended together with the app can also remove later work.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::undo`]. The undo is then not possible.
    pub fn preview_undo(&self, id: u64) -> Result<UndoPreview, Error> {
        let _lock = self.lock_journal()?;
        let mut journal = self.read_journal()?;
        self.settle(&mut journal)?;
        let record = self.find_step(&mut journal, Direction::Undo, id)?;
        self.preview(&self.way_back(record)?)
    }

    /// Returns the change that an undo of an operation makes.
    fn way_back(&self, record: &Record) -> Result<Change, Error> {
        let change = record.change.clone();
        Ok(if record.leaves_out_older_files {
            change.reversed()
        } else {
            self.without_new_files(change)?.reversed()
        })
    }

    fn step(&self, direction: Direction, id: u64, head: &Head) -> Result<JournalStep, Error> {
        let _lock = self.lock_journal()?;
        let mut journal = self.read_journal()?;
        self.settle(&mut journal)?;
        let record = self.find_step(&mut journal, direction, id)?;
        let (change, reason) = match direction {
            Direction::Undo => (self.way_back(record)?, "undo"),
            Direction::Redo => (record.change.clone(), "redo"),
        };
        self.check_position(head, change.head.as_ref().map(|head| &head.before))?;
        let reason = format!("{reason}: {}", record.title);
        log::info!("{reason}");
        self.apply(&change, &reason)?;
        record.is_undone = direction == Direction::Undo;
        let entry = JournalEntry::new(record, None);
        self.write_journal(&journal)?;
        Ok(JournalStep {
            entry,
            head: self.head()?,
        })
    }

    /// Returns the next operation in a direction. It must have the number `id`, and both of
    /// its states must be available.
    fn find_step<'a>(
        &self,
        journal: &'a mut Journal,
        direction: Direction,
        id: u64,
    ) -> Result<&'a mut Record, Error> {
        if let Some(interruption) = self.interruption()? {
            return Err(Error::NotPossible(waiting_for(interruption.kind)));
        }
        // The operations that are undone are at the end of the list.
        let first_undone = journal.entries.partition_point(|record| !record.is_undone);
        let index = match direction {
            Direction::Undo => first_undone.checked_sub(1),
            Direction::Redo => Some(first_undone),
        };
        let record = index
            .and_then(|index| journal.entries.get_mut(index))
            .ok_or(Error::NothingToUndo)?;
        if record.id != id {
            let role = match direction {
                Direction::Undo => "the newest operation",
                Direction::Redo => "the next operation to repeat",
            };
            return Err(other_operation(&record.title, role));
        }
        if let Some(obstacle) = &record.obstacle {
            return Err(Error::NotPossible(obstacle.clone()));
        }
        let objects = record.change.objects();
        let missing = self.missing_objects(&objects)?;
        match obstacle(record.performed_at, &objects, &missing) {
            Some(obstacle) => Err(Error::NotPossible(obstacle)),
            None => Ok(record),
        }
    }
}

/// Explains why an undo has to wait for an interrupted operation.
pub(crate) fn waiting_for(kind: InterruptionKind) -> String {
    format!(
        "The {} is not complete. Continue or abort it first",
        kind.label()
    )
}

/// Explains that the list of operations changed after the user saw it.
pub(crate) fn other_operation(title: &str, role: &str) -> Error {
    let difference = Difference {
        explanation: format!("“{title}” is {role} now"),
        subject: "the list of operations",
    };
    difference.into_error()
}

/// Explains why the previous state is not available any more. `objects` contain the state
/// before the operation and the state after it.
pub(crate) fn obstacle(
    performed_at: i64,
    objects: &BTreeSet<Oid>,
    missing: &BTreeSet<Oid>,
) -> Option<String> {
    if now() - performed_at > OBJECT_LIFETIME {
        return Some("The operation is more than 14 days old".to_owned());
    }
    (!objects.is_disjoint(missing)).then(|| OBJECTS_ARE_MISSING.to_owned())
}

#[cfg(test)]
mod tests;
