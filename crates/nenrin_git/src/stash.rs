//! Changes that the user put aside.

use crate::{
    Control, Error, Oid, Repository, invocation::Invocation, restore::STASH_REF,
    snapshot::StashRecord,
};

/// The number of attempts to delete a stash. Another app can change the list between the
/// reading of the number and the deletion.
const DROP_ATTEMPTS: usize = 3;
/// The explanation after the last attempt.
const LIST_CHANGES: &str = "Another app changes the stashes at the same time. No stash is lost. \
                            Check the stashes, and try again";

/// Runs Git for a change of the stashes. The caller can add the command to the journal.
pub(crate) type Run<'a> = dyn FnMut(&Invocation, &Control) -> Result<String, Error> + 'a;

/// A group of changes that the user put aside.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stash {
    /// The position. The newest entry has the position 0.
    pub index: usize,
    /// The commit that contains the changes.
    pub id: Oid,
    /// The description, such as `On main: try a new layout`.
    pub message: String,
    /// The time in seconds since 1970.
    pub created_at: i64,
}

impl Repository {
    /// Lists the stashes. The newest stash is the first.
    ///
    /// # Errors
    ///
    /// Returns an error if Git cannot read the repository.
    pub fn stashes(&self) -> Result<Vec<Stash>, Error> {
        // The configuration can replace the positions in the output with dates, but
        // the order is always the same. A line break ends each field.
        let call = self.call([
            "stash",
            "list",
            "-z",
            "--encoding=UTF-8",
            "--format=%H%n%ct%n%gs",
        ]);
        let command = call.display();
        let output = call.output()?;
        String::from_utf8_lossy(&output)
            .split_terminator('\0')
            .enumerate()
            .map(|(index, record)| parse(index, record))
            .collect::<Option<_>>()
            .ok_or(Error::UnknownOutput { command })
    }

    /// Deletes a stash, and returns the message of Git. A missing stash is not an error.
    ///
    /// Git accepts only a number, and the number changes when another app adds a stash. The
    /// function returns a stash that Git deleted by mistake to its place, and tries again.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotPossible`] if Git deletes another stash in each attempt. All
    /// stashes are then in the list.
    pub(crate) fn drop_stash(
        &self,
        id: Oid,
        control: &Control,
        run: &mut Run<'_>,
    ) -> Result<String, Error> {
        for _ in 0..DROP_ATTEMPTS {
            match self.drop_entry(id, control, run)? {
                Deletion::Done(message) => return Ok(message),
                Deletion::Other(stash, index) => {
                    let current = self.stash_records()?;
                    let newer = &current[..index.min(current.len())];
                    self.insert_stash(&stash, newer, run)?;
                }
            }
        }
        Err(Error::NotPossible(LIST_CHANGES.to_owned()))
    }

    /// Deletes the oldest entry of a stash. The output of Git shows which stash it deleted.
    fn drop_entry(&self, id: Oid, control: &Control, run: &mut Run<'_>) -> Result<Deletion, Error> {
        let stashes = self.stash_records()?;
        let Some(index) = stashes.iter().rposition(|stash| stash.id == id) else {
            return Ok(Deletion::Done(String::new()));
        };
        let invocation = Invocation::new(["stash", "drop", &stash_name(index)]);
        let message = run(&invocation, control)?;
        let deleted = deleted_stash(&message).ok_or_else(|| Error::UnknownOutput {
            command: invocation.display(),
        })?;
        if deleted == id {
            return Ok(Deletion::Done(message));
        }
        log::warn!("Git deleted the stash {deleted} instead of {id}");
        let known = stashes.into_iter().find(|stash| stash.id == deleted);
        let stash = known.map_or_else(|| self.describe_stash(deleted), Ok)?;
        Ok(Deletion::Other(stash, index))
    }

    /// Describes a stash that is not in the list any more, like Git describes a new one.
    fn describe_stash(&self, id: Oid) -> Result<StashRecord, Error> {
        let call = self.call(["log", "-1", "--encoding=UTF-8", "--format=%ct %s"]);
        let call = call.args([id.to_string()]);
        let command = call.display();
        let text = call.text()?;
        let fields = text.split_once(' ');
        fields
            .and_then(|(time, message)| {
                Some(StashRecord {
                    id,
                    message: message.to_owned(),
                    stored_at: time.parse().ok()?,
                })
            })
            .ok_or(Error::UnknownOutput { command })
    }

    /// Adds a stash directly below the stashes in `newer`, which are at the top of the list.
    ///
    /// Git adds entries only at the top. The function adds the newer stashes again before it
    /// deletes their old entries, so no failure loses them.
    pub(crate) fn insert_stash(
        &self,
        stash: &StashRecord,
        newer: &[StashRecord],
        run: &mut Run<'_>,
    ) -> Result<(), Error> {
        self.store_stash(stash, run)?;
        for stash in newer.iter().rev() {
            self.store_stash(stash, run)?;
        }
        for stash in newer {
            for _ in 0..DROP_ATTEMPTS {
                match self.drop_entry(stash.id, &Control::default(), run)? {
                    Deletion::Done(_) => break,
                    // The place of the stash matters less than the stash itself.
                    Deletion::Other(other, _) => self.store_stash(&other, run)?,
                }
            }
        }
        Ok(())
    }

    /// Adds a stash at the top of the list. A cancellation does not end the run, because the
    /// stash can be in no other list.
    pub(crate) fn store_stash(&self, stash: &StashRecord, run: &mut Run<'_>) -> Result<(), Error> {
        // A run that ends early can remove the last entry of the list, but not the
        // name of the stash. Git does not add an entry for an unchanged name.
        if self.exists(STASH_REF)? && self.stash_records()?.is_empty() {
            self.call(["update-ref", "-d", STASH_REF])
                .run(&Control::default())?;
        }
        let arguments = ["stash", "store", "--message", &stash.message];
        let invocation = Invocation::new(arguments)
            .argument(stash.id.to_string())
            .env("GIT_COMMITTER_DATE", format!("@{} +0000", stash.stored_at));
        run(&invocation, &Control::default()).map(drop)
    }
}

/// What Git deleted.
enum Deletion {
    /// The selected stash. The text is the message of Git.
    Done(String),
    /// Another stash, and its earlier position in the list.
    Other(StashRecord, usize),
}

/// Reads the commit in a message such as `Dropped stash@{0} (<hash>)`.
fn deleted_stash(message: &str) -> Option<Oid> {
    let (_, end) = message.rsplit_once('(')?;
    end.split_once(')')?.0.parse().ok()
}

/// Returns the name that Git uses for a stash.
pub(crate) fn stash_name(index: usize) -> String {
    format!("stash@{{{index}}}")
}

fn parse(index: usize, record: &str) -> Option<Stash> {
    let mut fields = record.splitn(3, '\n');
    Some(Stash {
        index,
        id: fields.next()?.parse().ok()?,
        created_at: fields.next()?.parse().ok()?,
        message: fields.next()?.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{COMMIT_INTERVAL, FIRST_COMMIT_TIME, TestRepository};

    #[test]
    fn the_newest_stash_is_the_first() {
        let test = TestRepository::new();
        assert_eq!(test.repository().stashes().unwrap(), []);
        test.commit_file("file", "1\n", "Start");
        // Git replaces the positions with dates.
        test.git(&["config", "log.date", "iso"]);
        test.write("file", "2\n");
        test.git(&["stash", "push"]);
        test.write("file", "3\n");
        test.git(&["stash", "push", "--message", "新しい | 案"]);
        let start = test.tip("main").to_string();
        let stash = |index, message: &str| Stash {
            index,
            id: test.tip(&format!("stash@{{{index}}}")),
            message: message.to_owned(),
            created_at: FIRST_COMMIT_TIME + COMMIT_INTERVAL,
        };
        assert_eq!(
            test.repository().stashes().unwrap(),
            [
                stash(0, "On main: 新しい | 案"),
                stash(1, &format!("WIP on main: {} Start", &start[..7])),
            ]
        );
    }
}
