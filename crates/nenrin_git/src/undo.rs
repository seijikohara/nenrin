//! The list of operations, and the way back to the state before them.

use std::collections::BTreeSet;

use crate::{
    Error, Head, Oid, Repository,
    interruption::InterruptionKind,
    journal::{Attempt, Pending, Record, now},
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
    /// # Errors
    ///
    /// Returns an error if the list is not readable.
    pub fn journal(&self) -> Result<Vec<JournalEntry>, Error> {
        let journal = self.read_journal()?;
        let interruption = self.interruption()?;
        let waits = interruption
            .as_ref()
            .map(|interruption| waiting_for(interruption.kind));
        let pending = journal.pending.filter(|pending| {
            interruption
                .as_ref()
                .is_some_and(|interruption| pending.matches(interruption))
        });
        let objects = journal
            .entries
            .iter()
            .flat_map(|record| record.change.objects())
            .collect();
        let missing = self.missing_objects(&objects)?;
        let complete = journal.entries.iter().rev().map(|record| {
            let obstacle = waits.clone().or_else(|| obstacle(record, &missing));
            JournalEntry::new(record, obstacle)
        });
        let waiting =
            pending.map(|Pending { attempt, .. }| JournalEntry::waiting(&attempt, waits.clone()));
        Ok(waiting.into_iter().chain(complete).collect())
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

    fn step(&self, direction: Direction, id: u64, head: &Head) -> Result<JournalStep, Error> {
        let _lock = self.lock_journal()?;
        let mut journal = self.read_journal()?;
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
            let difference = Difference {
                explanation: format!("“{}” is {role} now", record.title),
                subject: "the list of operations",
            };
            return Err(difference.into_error());
        }
        let missing = self.missing_objects(&record.change.objects())?;
        if let Some(obstacle) = obstacle(record, &missing) {
            return Err(Error::NotPossible(obstacle));
        }
        let (change, reason) = match direction {
            Direction::Undo => (record.change.clone().reversed(), "undo"),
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
}

/// Explains why an undo has to wait for an interrupted operation.
pub(crate) fn waiting_for(kind: InterruptionKind) -> String {
    format!(
        "The {} is not complete. Continue or abort it first",
        kind.label()
    )
}

/// Explains why the previous state is not available any more.
fn obstacle(record: &Record, missing: &BTreeSet<Oid>) -> Option<String> {
    if now() - record.performed_at > OBJECT_LIFETIME {
        return Some("The operation is more than 14 days old".to_owned());
    }
    (!record.change.objects().is_disjoint(missing)).then(|| OBJECTS_ARE_MISSING.to_owned())
}

#[cfg(test)]
mod tests;
