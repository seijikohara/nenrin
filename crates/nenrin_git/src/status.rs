//! The changes in a working tree.

use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::{
    Error, Head, Repository, StepId, Upstream,
    git::path_from_bytes,
    interruption::{Interruption, InterruptionKind},
};

/// The state of a path that is not a submodule.
const NO_SUBMODULE: &[u8] = b"N...";
/// The number of fields before the path of a changed file.
const CHANGE_FIELDS: usize = 8;
/// The number of fields before the path of a renamed or copied file.
const RENAME_FIELDS: usize = 9;
/// The number of fields before the path of a file with a conflict.
const CONFLICT_FIELDS: usize = 10;

/// The state of a working tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// The branch or the commit that is checked out.
    pub head: Head,
    /// The branch on a remote that belongs to the current branch.
    pub upstream: Option<Upstream>,
    /// The changed files in the order of their paths.
    pub changes: Vec<Change>,
    /// The operation that waits for the user.
    pub in_progress: Option<InProgress>,
    /// The commit at which the operation waits. A search with `git bisect` has none.
    pub step: Option<StepId>,
}

/// A changed file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// The path, relative to the root of the working tree.
    pub path: PathBuf,
    /// The path before a rename or a copy.
    pub old_path: Option<PathBuf>,
    /// The change that the next commit contains.
    pub staged: Option<ChangeKind>,
    /// The change that the next commit does not contain.
    pub unstaged: Option<ChangeKind>,
    /// The reason why the file needs a decision of the user.
    pub conflict: Option<Conflict>,
    /// Whether the path is a submodule.
    pub is_submodule: bool,
}

/// How a file changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    /// The file is new.
    Added,
    /// The content or the permission changed.
    Modified,
    /// The file does not exist any more.
    Deleted,
    /// The file has another path.
    Renamed,
    /// The file is a copy of another file.
    Copied,
    /// The file became a link or a submodule, or the other way round.
    TypeChanged,
    /// Git does not know the file yet.
    Untracked,
}

/// How both sides of a merge changed the same file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conflict {
    /// Both sides changed the content.
    BothModified,
    /// Both sides added a file with this path.
    BothAdded,
    /// Both sides deleted or renamed the file.
    BothDeleted,
    /// The current branch added the file.
    AddedByUs,
    /// The other branch added the file.
    AddedByThem,
    /// The current branch deleted the file, and the other branch changed it.
    DeletedByUs,
    /// The other branch deleted the file, and the current branch changed it.
    DeletedByThem,
}

/// An operation that Git interrupted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InProgress {
    /// A merge.
    Merge,
    /// A rebase.
    Rebase {
        /// The branch that Git moves.
        branch: Option<String>,
        /// The number of the current commit. The first commit has the number 1.
        step: usize,
        /// The number of all commits.
        total: usize,
    },
    /// The copy of one or more commits.
    CherryPick,
    /// The reversal of one or more commits.
    Revert,
    /// The application of patches from emails with `git am`.
    Patches {
        /// The number of the current patch. The first patch has the number 1.
        step: usize,
        /// The number of all patches.
        total: usize,
    },
    /// The search for the commit that introduced a fault.
    Bisect,
}

impl ChangeKind {
    /// Reads the letter that Git uses for a change.
    pub(crate) fn from_letter(letter: u8) -> Option<Self> {
        Some(match letter {
            b'A' => Self::Added,
            b'M' => Self::Modified,
            b'D' => Self::Deleted,
            b'R' => Self::Renamed,
            b'C' => Self::Copied,
            b'T' => Self::TypeChanged,
            _ => return None,
        })
    }
}

impl Conflict {
    /// Reads the letters that Git uses for both sides of a conflict.
    fn from_letters(letters: &[u8]) -> Option<Self> {
        Some(match letters {
            b"UU" => Self::BothModified,
            b"AA" => Self::BothAdded,
            b"DD" => Self::BothDeleted,
            b"AU" => Self::AddedByUs,
            b"UA" => Self::AddedByThem,
            b"DU" => Self::DeletedByUs,
            b"UD" => Self::DeletedByThem,
            _ => return None,
        })
    }
}

impl InProgress {
    /// Returns the name of the operation for the user.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Rebase { .. } => "rebase",
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
            Self::Patches { .. } => InterruptionKind::Patches.label(),
            Self::Bisect => "bisect",
        }
    }

    /// Describes an interrupted operation of the working tree that belongs to
    /// `git_folder`.
    fn read(kind: InterruptionKind, git_folder: &Path) -> Self {
        match kind {
            InterruptionKind::Merge => Self::Merge,
            InterruptionKind::CherryPick => Self::CherryPick,
            InterruptionKind::Revert => Self::Revert,
            InterruptionKind::Patches => {
                let number = |name| read_number(&git_folder.join("rebase-apply"), name);
                Self::Patches {
                    step: number("next"),
                    total: number("last"),
                }
            }
            InterruptionKind::Rebase => {
                let folder = git_folder.join("rebase-merge");
                if folder.exists() {
                    Self::read_rebase(&folder, "msgnum", "end")
                } else {
                    Self::read_rebase(&git_folder.join("rebase-apply"), "next", "last")
                }
            }
        }
    }

    /// Reads the state of a rebase. The files with the numbers depend on the
    /// method of the rebase.
    fn read_rebase(folder: &Path, step: &str, total: &str) -> Self {
        Self::Rebase {
            branch: read_step(folder, "head-name")
                .trim_end()
                .strip_prefix("refs/heads/")
                .map(str::to_owned),
            step: read_number(folder, step),
            total: read_number(folder, total),
        }
    }
}

/// Reads a file with the progress of an operation. Git writes the files one after the
/// other, so a file can be missing.
fn read_step(folder: &Path, name: &str) -> String {
    fs::read_to_string(folder.join(name)).unwrap_or_default()
}

fn read_number(folder: &Path, name: &str) -> usize {
    read_step(folder, name).trim().parse().unwrap_or(0)
}

impl Repository {
    /// Reads the changes in the working tree.
    ///
    /// # Errors
    ///
    /// Returns an error if Git cannot read the repository.
    pub fn status(&self) -> Result<Status, Error> {
        let call = self.call([
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
            "--untracked-files=all",
            "--ahead-behind",
            "--renames",
        ]);
        let command = call.display();
        let status = parse(&call.output()?).ok_or(Error::UnknownOutput { command })?;
        let interruption = self.interruption()?;
        let search = || self.is_bisecting().then_some(InProgress::Bisect);
        Ok(Status {
            in_progress: interruption
                .as_ref()
                .map(|interruption| InProgress::read(interruption.kind, self.git_folder()))
                .or_else(search),
            step: interruption.as_ref().map(Interruption::step_id),
            ..status
        })
    }

    /// Lists the files that Git ignores. No commit contains them.
    ///
    /// A path that ends with `/` is an ignored folder. It stands for all files in the
    /// folder.
    ///
    /// # Errors
    ///
    /// Returns an error if Git cannot read the repository.
    pub fn ignored_files(&self) -> Result<Vec<PathBuf>, Error> {
        let output = self
            .call([
                "status",
                "--porcelain",
                "-z",
                "--untracked-files=all",
                "--ignored=matching",
                // The old path of a renamed file would be a record without a state.
                "--no-renames",
            ])
            .output()?;
        let records = output.split(|byte| *byte == 0);
        let ignored = records.filter_map(|record| record.strip_prefix(b"!! "));
        Ok(ignored.map(path_from_bytes).collect())
    }
}

/// Reads the output of `git status --porcelain=v2 --branch -z`.
fn parse(output: &[u8]) -> Option<Status> {
    let mut tip = None;
    let mut branch = None;
    let mut upstream = None;
    let mut changes = Vec::new();
    let mut records = output.split(|byte| *byte == 0);
    while let Some(record) = records.next() {
        match record.first() {
            None => {}
            Some(b'#') => {
                let header = String::from_utf8_lossy(record);
                let mut words = header.splitn(3, ' ').skip(1);
                let (name, value) = (words.next()?, words.next()?);
                match name {
                    "branch.oid" => tip = value.parse().ok(),
                    "branch.head" => branch = (value != "(detached)").then(|| value.to_owned()),
                    // Git adds the numbers only if the remote branch exists.
                    "branch.upstream" => {
                        upstream = Some(Upstream {
                            name: value.to_owned(),
                            ahead: 0,
                            behind: 0,
                            is_gone: true,
                        });
                    }
                    "branch.ab" => {
                        let (ahead, behind) = value.split_once(' ')?;
                        let upstream = upstream.as_mut()?;
                        upstream.ahead = ahead.strip_prefix('+')?.parse().ok()?;
                        upstream.behind = behind.strip_prefix('-')?.parse().ok()?;
                        upstream.is_gone = false;
                    }
                    _ => {}
                }
            }
            Some(b'1') => changes.push(parse_change(record, CHANGE_FIELDS)?),
            Some(b'2') => changes.push(Change {
                old_path: Some(path_from_bytes(records.next()?)),
                ..parse_change(record, RENAME_FIELDS)?
            }),
            Some(b'u') => changes.push(parse_change(record, CONFLICT_FIELDS)?),
            Some(b'?') => changes.push(Change {
                path: path_from_bytes(record.get(2..)?),
                old_path: None,
                staged: None,
                unstaged: Some(ChangeKind::Untracked),
                conflict: None,
                is_submodule: false,
            }),
            Some(_) => return None,
        }
    }
    changes.sort_by(|left, right| left.path.cmp(&right.path));
    // Git reports a file twice if only the index lost it: as deleted and as
    // untracked.
    changes.dedup_by(|untracked, tracked| {
        let is_same = untracked.path == tracked.path;
        if is_same {
            tracked.unstaged = untracked.unstaged;
        }
        is_same
    });
    let head = match branch {
        Some(name) => Head::Branch { name, tip },
        None => Head::Detached(tip?),
    };
    Some(Status {
        head,
        upstream,
        changes,
        in_progress: None,
        step: None,
    })
}

/// Reads a record with the state and the path of a tracked file. `fields` is the
/// number of fields before the path.
fn parse_change(record: &[u8], fields: usize) -> Option<Change> {
    let fields: Vec<&[u8]> = record.splitn(fields + 1, |byte| *byte == b' ').collect();
    let [_, state, submodule, .., path] = fields[..] else {
        return None;
    };
    let [staged, unstaged] = *state else {
        return None;
    };
    let conflict = Conflict::from_letters(state);
    let kind = |letter| match conflict {
        Some(_) => None,
        None => ChangeKind::from_letter(letter),
    };
    Some(Change {
        path: path_from_bytes(path),
        old_path: None,
        staged: kind(staged),
        unstaged: kind(unstaged),
        conflict,
        is_submodule: submodule != NO_SUBMODULE,
    })
}

#[cfg(test)]
mod tests {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt as _};

    use super::*;
    use crate::testing::TestRepository;

    fn change(path: &str, staged: Option<ChangeKind>, unstaged: Option<ChangeKind>) -> Change {
        Change {
            path: path.into(),
            old_path: None,
            staged,
            unstaged,
            conflict: None,
            is_submodule: false,
        }
    }

    fn status(test: &TestRepository) -> Status {
        test.repository().status().unwrap()
    }

    /// Creates the branches `main` and `other` that change the same line.
    fn diverged() -> TestRepository {
        let test = TestRepository::new();
        test.commit_file("file", "start\n", "Start");
        test.git(&["branch", "other"]);
        test.commit_file("file", "main\n", "Change on main");
        test.git(&["checkout", "other"]);
        test.commit_file("file", "other\n", "Change on other");
        test.git(&["checkout", "main"]);
        test
    }

    /// Runs a Git command that stops with a conflict.
    fn conflict(test: &TestRepository, arguments: &[&str]) {
        let result = test.repository().call(arguments).run(&Default::default());
        assert!(result.is_err(), "{result:?}");
    }

    #[test]
    fn a_new_repository_has_only_untracked_files() {
        let test = TestRepository::new();
        test.write("folder/file", "");
        let status = status(&test);
        assert_eq!(
            status,
            Status {
                head: Head::Branch {
                    name: "main".to_owned(),
                    tip: None,
                },
                upstream: None,
                changes: vec![change("folder/file", None, Some(ChangeKind::Untracked))],
                in_progress: None,
                step: None,
            }
        );
    }

    #[test]
    fn reads_the_changes_of_the_index_and_of_the_working_tree() {
        let test = TestRepository::new();
        for name in ["both", "deleted", "index", "lost", "tree"] {
            test.write(name, name);
        }
        test.commit("Start");
        test.write("both", "1");
        test.write("index", "1");
        test.write("new", "");
        test.git(&["add", "both", "index", "new"]);
        test.git(&["rm", "--cached", "lost"]);
        test.write("both", "2");
        test.write("tree", "2");
        fs::remove_file(test.repository().root().join("deleted")).unwrap();
        let modified = Some(ChangeKind::Modified);
        assert_eq!(
            status(&test).changes,
            [
                change("both", modified, modified),
                change("deleted", None, Some(ChangeKind::Deleted)),
                change("index", modified, None),
                change(
                    "lost",
                    Some(ChangeKind::Deleted),
                    Some(ChangeKind::Untracked)
                ),
                change("new", Some(ChangeKind::Added), None),
                change("tree", None, modified),
            ]
        );
    }

    #[test]
    fn a_path_can_contain_every_character() {
        let test = TestRepository::new();
        let old_path = "日本 語\nold";
        test.commit_file(old_path, "a\nb\nc\n", "Start");
        test.git(&["mv", old_path, " new\tname "]);
        test.write("? -> \"x\"", "");
        assert_eq!(
            status(&test).changes,
            [
                Change {
                    old_path: Some(old_path.into()),
                    ..change(" new\tname ", Some(ChangeKind::Renamed), None)
                },
                change("? -> \"x\"", None, Some(ChangeKind::Untracked)),
            ]
        );
    }

    #[test]
    fn a_path_can_have_another_encoding() {
        // The file system of macOS refuses the name, but a commit can contain it.
        let status = parse(b"# branch.oid (initial)\0# branch.head main\0? \xff\0").unwrap();
        let path = Path::new(OsStr::from_bytes(b"\xff"));
        assert_eq!(status.changes[0].path, path);
    }

    #[test]
    fn an_unknown_output_is_not_a_status() {
        assert_eq!(parse(b"fatal: failure\0"), None);
        assert_eq!(parse(b"1 M. N...\0"), None);
    }

    #[test]
    fn counts_the_commits_that_differ_from_the_upstream() {
        let test = TestRepository::new();
        test.commit("Start");
        test.add_origin();
        test.git(&["push", "--set-upstream", "origin", "main"]);
        let upstream = |ahead, behind, is_gone| {
            Some(Upstream {
                name: "origin/main".to_owned(),
                ahead,
                behind,
                is_gone,
            })
        };
        assert_eq!(status(&test).upstream, upstream(0, 0, false));
        test.commit("Published");
        test.git(&["push"]);
        test.git(&["reset", "--hard", "HEAD~1"]);
        test.commit("Local 1");
        test.commit("Local 2");
        // The setting must not hide the numbers.
        test.git(&["config", "status.aheadBehind", "false"]);
        assert_eq!(status(&test).upstream, upstream(2, 1, false));
        test.git(&["update-ref", "-d", "refs/remotes/origin/main"]);
        assert_eq!(status(&test).upstream, upstream(0, 0, true));
    }

    #[test]
    fn lists_the_ignored_files() {
        let test = TestRepository::new();
        assert!(test.repository().ignored_files().unwrap().is_empty());
        test.commit_file(".gitignore", "target/\n*.local\n", "Ignore files");
        for name in [
            "a\nb.local",
            "folder/other.local",
            "folder/target/debug/app",
            "new/file",
            "new/settings.local",
            "target/debug/app",
        ] {
            test.write(name, "text\n");
        }
        // The name of a renamed file looks like a record.
        test.commit_file("!! old", "a\nb\nc\n", "Add a file");
        test.git(&["mv", "!! old", "!! new"]);
        let mut files = test.repository().ignored_files().unwrap();
        files.sort();
        let files: Vec<_> = files.iter().map(|path| path.to_str().unwrap()).collect();
        assert_eq!(
            files,
            [
                "a\nb.local",
                "folder/other.local",
                "folder/target/",
                "new/settings.local",
                "target/",
            ]
        );
    }

    #[test]
    fn a_submodule_is_not_a_file() {
        let test = TestRepository::new();
        test.commit("Start");
        let source = test.repository().root().to_string_lossy().into_owned();
        test.git(&["submodule", "add", &source, "module"]);
        let status = status(&test);
        let module = &status.changes[1];
        assert_eq!(module.path, Path::new("module"));
        assert!(module.is_submodule);
        assert!(!status.changes[0].is_submodule);
    }

    #[test]
    fn a_merge_reports_its_conflicts() {
        let test = TestRepository::new();
        for name in ["both", "ours", "theirs"] {
            test.write(name, "start\n");
        }
        test.commit("Start");
        test.git(&["branch", "other"]);
        test.write("both", "main\n");
        test.write("ours", "main\n");
        test.git(&["rm", "theirs"]);
        test.commit_file("added", "main\n", "Change on main");
        test.git(&["checkout", "other"]);
        test.write("both", "other\n");
        test.write("theirs", "other\n");
        test.git(&["rm", "ours"]);
        test.commit_file("added", "other\n", "Change on other");
        test.git(&["checkout", "main"]);
        conflict(&test, &["merge", "other"]);
        let status = status(&test);
        assert_eq!(status.in_progress, Some(InProgress::Merge));
        let conflicts = [
            ("added", Conflict::BothAdded),
            ("both", Conflict::BothModified),
            ("ours", Conflict::DeletedByThem),
            ("theirs", Conflict::DeletedByUs),
        ]
        .map(|(path, conflict)| Change {
            conflict: Some(conflict),
            ..change(path, None, None)
        });
        assert_eq!(status.changes, conflicts);
    }

    #[test]
    fn a_rebase_reports_its_position() {
        for method in ["--merge", "--apply"] {
            let test = diverged();
            test.git(&["checkout", "other"]);
            test.commit_file("more", "", "More");
            conflict(&test, &["rebase", method, "main"]);
            let status = status(&test);
            assert_eq!(status.head, Head::Detached(test.tip("main")));
            assert_eq!(
                status.in_progress,
                Some(InProgress::Rebase {
                    branch: Some("other".to_owned()),
                    step: 1,
                    total: 2,
                }),
                "{method}"
            );
        }
    }

    #[test]
    fn patches_are_not_a_rebase() {
        let test = diverged();
        test.git(&["checkout", "other"]);
        test.commit_file("more", "", "More");
        test.git(&["checkout", "main"]);
        test.start_patches("main..other");
        let status = status(&test);
        assert_eq!(
            status.in_progress,
            Some(InProgress::Patches { step: 1, total: 2 })
        );
        assert_eq!(status.head.branch(), Some("main"));
        assert!(status.step.is_some());
    }

    #[test]
    fn finds_other_interrupted_operations() {
        let test = diverged();
        conflict(&test, &["cherry-pick", "other"]);
        assert_eq!(status(&test).in_progress, Some(InProgress::CherryPick));
        test.git(&["cherry-pick", "--abort"]);

        test.commit_file("file", "later\n", "Later");
        conflict(&test, &["revert", "HEAD~1"]);
        assert_eq!(status(&test).in_progress, Some(InProgress::Revert));
        test.git(&["revert", "--abort"]);

        test.git(&["bisect", "start"]);
        assert_eq!(status(&test).in_progress, Some(InProgress::Bisect));
        assert_eq!(status(&test).step, None);
        test.git(&["bisect", "reset"]);
        assert_eq!(status(&test).in_progress, None);
    }

    #[test]
    fn the_remaining_steps_show_the_operation_after_a_commit() {
        let test = diverged();
        test.commit_file("file", "later\n", "Later");
        conflict(&test, &["revert", "HEAD~1", "HEAD"]);
        test.commit_file("file", "solved\n", "Solve the conflict");
        assert_eq!(status(&test).in_progress, Some(InProgress::Revert));
        test.git(&["revert", "--quit"]);

        conflict(&test, &["cherry-pick", "other", "main~1"]);
        test.commit_file("file", "solved again\n", "Solve the conflict");
        assert_eq!(status(&test).in_progress, Some(InProgress::CherryPick));
    }
}
