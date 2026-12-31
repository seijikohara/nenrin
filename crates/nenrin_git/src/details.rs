//! All information about one commit.

use std::{collections::HashMap, ops::ControlFlow, path::PathBuf};

use crate::{ChangeKind, Commit, Error, Oid, Person, Repository, git::path_from_bytes};

/// The fields of [`CommitDetails`] that [`Commit`] does not contain.
const DETAILS_FORMAT: &str = "%cN%n%cE%n%b";

/// A commit with its complete message and its files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitDetails {
    /// The part that a list shows.
    pub commit: Commit,
    /// The person who created the commit.
    pub committer: Person,
    /// The message after the first line, without empty lines around it.
    pub body: String,
    /// The changed files. A merge is compared with its first parent.
    pub files: Vec<FileSummary>,
}

/// The size of the change of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileSummary {
    /// The path, relative to the root of the working tree.
    pub path: PathBuf,
    /// The path before a rename or a copy.
    pub old_path: Option<PathBuf>,
    /// How the file changed.
    pub kind: ChangeKind,
    /// The numbers of added and removed lines. A binary file has none.
    pub lines: Option<(u32, u32)>,
}

impl Repository {
    /// Reads a commit.
    ///
    /// # Errors
    ///
    /// Returns an error if the commit does not exist.
    pub fn details(&self, id: Oid) -> Result<CommitDetails, Error> {
        let mut found = None;
        self.for_each_commit(
            ["--no-walk", &id.to_string()],
            DETAILS_FORMAT,
            |commit, rest| {
                found = Some((commit, String::from_utf8_lossy(rest).into_owned()));
                ControlFlow::Break(())
            },
        )?;
        // Git prints nothing if the object is not a commit.
        let not_a_commit = || Error::NotPossible(format!("{} is not a commit", id.short()));
        let (commit, rest) = found.ok_or_else(not_a_commit)?;
        let mut fields = rest.splitn(3, '\n');
        let mut field = || fields.next().unwrap_or_default().to_owned();
        let committer = Person {
            name: field(),
            email: field(),
        };
        let body = field();
        let files = match commit.parents.first() {
            Some(parent) => self.compare(*parent, id)?,
            None => self.changed_files(&["--root".to_owned(), id.to_string()])?,
        };
        Ok(CommitDetails {
            commit,
            committer,
            body: body.trim_end().trim_start_matches(['\r', '\n']).to_owned(),
            files,
        })
    }

    /// Lists the files that differ between two commits.
    ///
    /// # Errors
    ///
    /// Returns an error if a commit does not exist.
    pub fn compare(&self, from: Oid, to: Oid) -> Result<Vec<FileSummary>, Error> {
        self.changed_files(&[from.to_string(), to.to_string()])
    }

    /// Lists the files that differ between the given commits.
    fn changed_files(&self, commits: &[String]) -> Result<Vec<FileSummary>, Error> {
        let call = self
            .call([
                "diff-tree",
                "-r",
                "-z",
                "--raw",
                "--numstat",
                "--find-renames",
                "--no-commit-id",
            ])
            .args(commits);
        let command = call.display();
        parse_files(&call.output()?).ok_or(Error::UnknownOutput { command })
    }
}

/// Reads the output of `git diff-tree -z --raw --numstat`. All kinds of changes
/// come before all numbers of lines.
fn parse_files(output: &[u8]) -> Option<Vec<FileSummary>> {
    let mut files = Vec::new();
    let mut lines = HashMap::new();
    let mut records = output.split(|byte| *byte == 0);
    while let Some(record) = records.next() {
        if record.is_empty() {
            continue;
        }
        if record.starts_with(b":") {
            // The letter can have a number that measures the similarity.
            let letter = *record.rsplit(|byte| *byte == b' ').next()?.first()?;
            let kind = ChangeKind::from_letter(letter)?;
            let mut path = || records.next().map(path_from_bytes);
            let old_path = match kind {
                ChangeKind::Renamed | ChangeKind::Copied => Some(path()?),
                _ => None,
            };
            files.push(FileSummary {
                path: path()?,
                old_path,
                kind,
                lines: None,
            });
        } else {
            let mut fields = record.splitn(3, |byte| *byte == b'\t');
            let mut number = || Some(String::from_utf8_lossy(fields.next()?).parse().ok());
            // Git prints hyphens for a binary file.
            let counts = number()?.zip(number()?);
            let mut path = fields.next()?;
            if path.is_empty() {
                // The old path and the new path follow.
                path = records.by_ref().nth(1)?;
            }
            lines.insert(path_from_bytes(path), counts);
        }
    }
    for file in &mut files {
        file.lines = lines.remove(&file.path)?;
    }
    Some(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestRepository;

    fn file(path: &str, kind: ChangeKind, lines: Option<(u32, u32)>) -> FileSummary {
        FileSummary {
            path: path.into(),
            old_path: None,
            kind,
            lines,
        }
    }

    #[test]
    fn the_first_commit_adds_its_files() {
        let test = TestRepository::new();
        test.write("binary", b"\0\x01");
        test.write("empty", "");
        let id = test.commit_file(
            "日本 語\nfile\t",
            "1\n2\n",
            "Start\nhere\n\n  Indented\n\nLast\n",
        );
        let details = test.repository().details(id).unwrap();
        assert_eq!(details.commit.id, id);
        assert_eq!(details.commit.subject, "Start here");
        assert_eq!(details.body, "  Indented\n\nLast");
        assert_eq!(details.committer.name, "Test Author");
        assert_eq!(details.committer.email, "author@example.com");
        assert_eq!(
            details.files,
            [
                file("binary", ChangeKind::Added, None),
                file("empty", ChangeKind::Added, Some((0, 0))),
                file("日本 語\nfile\t", ChangeKind::Added, Some((2, 0))),
            ]
        );
    }

    #[test]
    fn a_commit_without_files_has_an_empty_list() {
        let test = TestRepository::new();
        let id = test.commit("Start");
        let details = test.repository().details(id).unwrap();
        assert_eq!(details.body, "");
        assert_eq!(details.files, []);
    }

    #[test]
    fn reads_every_kind_of_change() {
        let test = TestRepository::new();
        for name in ["deleted", "link", "modified", "script"] {
            test.write(name, format!("{name}\n"));
        }
        let from = test.commit_file("old\nname", "1\n2\n3\n4\n5\n", "Start");
        test.git(&["mv", "old\nname", "renamed"]);
        test.write("renamed", "1\n2\n3\n4\n5\n6\n");
        test.git(&["rm", "deleted", "link"]);
        std::os::unix::fs::symlink("modified", test.repository().root().join("link")).unwrap();
        test.write("modified", "other\nlines\n");
        test.git(&["update-index", "--chmod=+x", "script"]);
        test.git(&["config", "core.fileMode", "false"]);
        let to = test.commit("Change");
        let files = [
            file("deleted", ChangeKind::Deleted, Some((0, 1))),
            file("link", ChangeKind::TypeChanged, Some((1, 1))),
            file("modified", ChangeKind::Modified, Some((2, 1))),
            FileSummary {
                old_path: Some("old\nname".into()),
                ..file("renamed", ChangeKind::Renamed, Some((1, 0)))
            },
            file("script", ChangeKind::Modified, Some((0, 0))),
        ];
        assert_eq!(test.repository().details(to).unwrap().files, files);
        assert_eq!(test.repository().compare(from, to).unwrap(), files);
        assert_eq!(test.repository().compare(to, to).unwrap(), []);
    }

    #[test]
    fn a_merge_shows_the_changes_of_the_merged_branch() {
        let test = TestRepository::new();
        test.commit("Start");
        test.git(&["checkout", "-b", "topic"]);
        test.commit_file("topic", "1\n", "Topic");
        test.git(&["checkout", "main"]);
        test.commit_file("main", "1\n", "Main");
        test.git(&["merge", "topic"]);
        let details = test.repository().details(test.tip("HEAD")).unwrap();
        assert_eq!(details.commit.parents.len(), 2);
        assert_eq!(
            details.files,
            [file("topic", ChangeKind::Added, Some((1, 0)))]
        );
    }

    #[test]
    fn a_missing_commit_is_an_error() {
        let test = TestRepository::new();
        let id = test.commit("Start");
        let missing = "1".repeat(40).parse().unwrap();
        let repository = test.repository();
        assert!(matches!(
            repository.details(missing),
            Err(Error::Command { .. })
        ));
        assert!(repository.compare(id, missing).is_err());
        let tree = repository.resolve("HEAD^{tree}").unwrap();
        assert!(matches!(
            repository.details(tree),
            Err(Error::NotPossible(_))
        ));
    }
}
