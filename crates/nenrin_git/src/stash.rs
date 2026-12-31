//! Changes that the user put aside.

use crate::{Error, Oid, Repository};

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
