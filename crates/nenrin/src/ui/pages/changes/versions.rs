//! The names of both versions in a conflict.
//!
//! Git calls the versions "ours" and "theirs". A rebase swaps their meaning, so
//! the page shows the names of the branches and the commits instead.

use std::fs;

use nenrin_git::{Error, InProgress, Oid, Refs, Repository, StepId};

use crate::model::Snapshot;

/// The files with the new position of a rebase. Each method of the rebase has
/// its own file.
const ONTO_FILES: [&str; 2] = ["rebase-merge/onto", "rebase-apply/onto"];
/// The file with the message of the current patch.
const PATCH_MESSAGE_FILE: &str = "rebase-apply/final-commit";
/// The number of characters of a title that the page shows in a button.
const SUBJECT_LIMIT: usize = 48;

/// The names of both versions, and of the operation that combines them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Versions {
    in_progress: Option<InProgress>,
    /// The version that Git calls "ours".
    ours: String,
    /// The version that Git calls "theirs". The state of the repository does not
    /// contain the origin of the changes of a stash.
    theirs: Option<String>,
    step: Option<StepId>,
}

impl Versions {
    /// Reads the names for the current state. The function blocks.
    pub fn read(repository: &Repository, snapshot: &Snapshot) -> Self {
        let refs = &snapshot.refs;
        let head = snapshot.status.head.label();
        let subject =
            |name: &str| optional(repository.resolve(name)).and_then(|id| subject(repository, id));
        let in_progress = snapshot.status.in_progress.clone();
        let (ours, theirs) = match &in_progress {
            Some(InProgress::Rebase { .. }) => (
                onto(repository).map_or(head, |id| name(id, refs).unwrap_or_else(|| id.short())),
                subject("REBASE_HEAD"),
            ),
            Some(InProgress::Merge) => {
                let source = optional(repository.resolve("MERGE_HEAD"));
                let theirs =
                    source.and_then(|id| name(id, refs).or_else(|| self::subject(repository, id)));
                (head, theirs)
            }
            Some(InProgress::CherryPick) => (head, subject("CHERRY_PICK_HEAD")),
            Some(InProgress::Revert) => (head, subject("REVERT_HEAD")),
            Some(InProgress::Patches { .. }) => (head, patch_subject(repository)),
            Some(InProgress::Bisect) | None => (head, None),
        };
        Self {
            in_progress,
            ours,
            theirs,
            step: snapshot.status.step,
        }
    }

    pub fn ours(&self) -> &str {
        &self.ours
    }

    pub fn theirs(&self) -> String {
        match (&self.in_progress, &self.theirs) {
            (Some(InProgress::Revert), Some(subject)) => format!("the state before {subject}"),
            (_, Some(name)) => name.clone(),
            (_, None) => "the other side".to_owned(),
        }
    }

    /// Returns the step to which the names belong. The next one has other versions.
    pub const fn step(&self) -> Option<StepId> {
        self.step
    }

    /// Describes the operation that waits for the user, such as "Merging
    /// feat/login into main".
    pub fn title(&self) -> Option<String> {
        let ours = &self.ours;
        let theirs = |fallback: &str| self.theirs.clone().unwrap_or_else(|| fallback.to_owned());
        Some(match self.in_progress.as_ref()? {
            InProgress::Rebase {
                branch,
                step,
                total,
            } => {
                let branch = branch.as_deref().unwrap_or("commits");
                let step = if *total > 0 {
                    format!(": step {step} of {total}")
                } else {
                    String::new()
                };
                format!("Rebasing {branch} onto {ours}{step}")
            }
            InProgress::Merge => format!("Merging {} into {ours}", theirs("a commit")),
            InProgress::CherryPick => format!("Cherry-picking {} onto {ours}", theirs("commits")),
            InProgress::Revert => format!("Reverting {} on {ours}", theirs("commits")),
            InProgress::Patches { step, total } => {
                let patch = theirs("a patch");
                format!("Applying {patch} to {ours}: patch {step} of {total}")
            }
            InProgress::Bisect => "Searching for a faulty commit".to_owned(),
        })
    }
}

/// A missing name is normal, because Git removes it at the end of a step.
fn optional<T>(result: Result<T, Error>) -> Option<T> {
    result
        .inspect_err(|error| log::debug!("the version has no name: {error}"))
        .ok()
}

fn onto(repository: &Repository) -> Option<Oid> {
    ONTO_FILES.iter().find_map(|file| {
        let text = fs::read_to_string(repository.git_folder().join(file)).ok()?;
        text.trim().parse().ok()
    })
}

/// Returns the branch or the tag at a commit.
fn name(id: Oid, refs: &Refs) -> Option<String> {
    let local = refs.branches.iter().find(|branch| branch.tip == id);
    let remote = refs.remote_branches.iter().find(|branch| branch.tip == id);
    let tag = refs.tags.iter().find(|tag| tag.target == id);
    local
        .map(|branch| branch.name.clone())
        .or_else(|| remote.map(|branch| format!("{}/{}", branch.remote, branch.name)))
        .or_else(|| tag.map(|tag| tag.name.clone()))
}

fn subject(repository: &Repository, id: Oid) -> Option<String> {
    let details = optional(repository.details(id))?;
    Some(quoted(&details.commit.subject))
}

/// Returns the title of the current patch. No commit contains it yet.
fn patch_subject(repository: &Repository) -> Option<String> {
    let message = fs::read(repository.git_folder().join(PATCH_MESSAGE_FILE)).ok()?;
    let message = String::from_utf8_lossy(&message);
    message
        .lines()
        .next()
        .filter(|subject| !subject.is_empty())
        .map(quoted)
}

fn quoted(subject: &str) -> String {
    format!("“{}”", shorten(subject, SUBJECT_LIMIT))
}

/// Returns a text with at most `limit` characters.
pub(super) fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let start: String = text.chars().take(limit.saturating_sub(1)).collect();
    format!("{}…", start.trim_end())
}

#[cfg(test)]
mod tests {
    use nenrin_git::{Control, MergeMode, Operation, testing::TestRepository};

    use super::*;

    /// Creates the branches `main` and `feature`, which change the same line.
    fn repository() -> TestRepository {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Add a file");
        test.git(&["switch", "--create", "feature"]);
        test.commit_file("a.txt", "two\n", "Write two");
        test.git(&["switch", "main"]);
        test.commit_file("a.txt", "three\n", "Write three");
        test
    }

    fn versions(test: &TestRepository, operation: &Operation) -> Versions {
        let repository = test.repository();
        repository
            .perform(operation, &Control::default())
            .result
            .unwrap();
        Versions::read(repository, &Snapshot::read(repository).unwrap())
    }

    #[test]
    fn a_merge_has_the_names_of_both_branches() {
        let test = repository();
        let versions = versions(
            &test,
            &Operation::Merge {
                source: "feature".to_owned(),
                mode: MergeMode::Automatic,
                head: test.repository().head().unwrap(),
            },
        );
        assert_eq!((versions.ours(), &*versions.theirs()), ("main", "feature"));
        assert_eq!(versions.title().unwrap(), "Merging feature into main");
    }

    #[test]
    fn a_rebase_has_the_new_base_and_the_commit() {
        let test = repository();
        test.git(&["switch", "feature"]);
        let versions = versions(
            &test,
            &Operation::Rebase {
                onto: "main".to_owned(),
                head: test.repository().head().unwrap(),
            },
        );
        assert_eq!(versions.ours(), "main");
        assert_eq!(versions.theirs(), "“Write two”");
        assert_eq!(
            versions.title().unwrap(),
            "Rebasing feature onto main: step 1 of 1"
        );
    }

    #[test]
    fn single_commits_have_their_titles() {
        let test = repository();
        let ids = vec![test.tip("feature")];
        let head = test.repository().head().unwrap();
        let picked = versions(&test, &Operation::CherryPick { ids, head });
        assert_eq!(picked.theirs(), "“Write two”");
        assert_eq!(
            picked.title().unwrap(),
            "Cherry-picking “Write two” onto main"
        );
        test.git(&["cherry-pick", "--abort"]);
        let ids = vec![test.tip("main~1")];
        let head = test.repository().head().unwrap();
        let reverted = versions(&test, &Operation::Revert { ids, head });
        assert_eq!(reverted.theirs(), "the state before “Add a file”");
        assert_eq!(reverted.title().unwrap(), "Reverting “Add a file” on main");
    }

    #[test]
    fn a_patch_has_the_title_of_its_email() {
        let test = repository();
        test.start_patches("main..feature");
        let repository = test.repository();
        let versions = Versions::read(repository, &Snapshot::read(repository).unwrap());
        assert_eq!(
            (versions.ours(), &*versions.theirs()),
            ("main", "“Write two”")
        );
        assert_eq!(
            versions.title().unwrap(),
            "Applying “Write two” to main: patch 1 of 1"
        );
    }

    #[test]
    fn a_stash_has_no_name() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Add a file");
        test.write("a.txt", "two\n");
        test.git(&["stash"]);
        test.commit_file("a.txt", "three\n", "Write three");
        let operation = Operation::ApplyStash {
            id: test.tip("stash@{0}"),
            drops: false,
        };
        let versions = versions(&test, &operation);
        assert_eq!(versions.ours(), "main");
        assert_eq!(versions.theirs(), "the other side");
        assert_eq!(versions.title(), None);
    }

    #[test]
    fn a_long_title_is_short() {
        assert_eq!(shorten("Add a file", SUBJECT_LIMIT), "Add a file");
        let text = shorten(&"é".repeat(SUBJECT_LIMIT + 1), SUBJECT_LIMIT);
        assert_eq!(text.chars().count(), SUBJECT_LIMIT);
        assert!(text.ends_with('…'));
    }
}
