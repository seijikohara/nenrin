//! The reason why an operation waits although no file has a conflict.
//!
//! Git also stops if it cannot apply a commit, for example because of an untracked file.
//! The buttons then have different effects for each kind of operation. The files of Git
//! show the reason also after a restart of the app.

use std::fs;

use nenrin_git::{InProgress, Repository, StepId};

use crate::{format, model::Snapshot, ui::notices};

/// The file exists while a rebase waits for changes of a commit that it applied.
const REBASE_AMEND_FILE: &str = "rebase-merge/amend";
/// The steps that a rebase completed or tried.
const REBASE_DONE_FILE: &str = "rebase-merge/done";
/// The steps that a rebase did not try yet.
const REBASE_TODO_FILE: &str = "rebase-merge/git-rebase-todo";
/// The steps of a rebase that apply no commit.
const STEPS_WITHOUT_COMMIT: [&str; 4] = ["b", "break", "exec", "x"];
/// The message for a commit whose changes Git applied. The next commit removes the file.
const MESSAGE_FILE: &str = "MERGE_MSG";
/// The commit whose changes Git applied.
const CHERRY_PICK_HEAD: &str = "CHERRY_PICK_HEAD";
const REVERT_HEAD: &str = "REVERT_HEAD";
/// The position after the latest commit that Git created in a sequence.
const SEQUENCE_POSITION_FILE: &str = "sequencer/abort-safety";
/// The part of a line before the reason. The engine removes it from the start of a line,
/// but Git can write it after a progress message.
const ERROR: &str = "error: ";
/// The end of a line that names a file to which a patch does not fit.
const REFUSED_PATCH: &str = ": patch does not apply";
/// The number of files in a reason. The notice of the operation has all of them.
const NAMED_FILES: usize = 3;

/// What an operation without a conflict waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stop {
    /// The user can go on.
    Ready,
    /// The rebase applied the commit, and the user wants to change it.
    Edit,
    /// The rebase completed a step without a commit.
    Between,
    /// Git refused the commit, and the rebase tries the same commit again.
    Retry,
    /// Git refused the commit, and the next command leaves the commit out.
    LeftOut { can_skip: bool },
    /// The next commit would have no changes.
    Empty(Exit),
    /// Git refused a patch, or the patch has no staged changes.
    Patch,
}

/// The button that leaves out a commit without changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Exit {
    Continue,
    Skip,
    /// Only the end of the whole operation is possible.
    Abort,
}

/// The state of an operation at one step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Progress {
    pub step: Option<StepId>,
    /// `None` means that a file has a conflict, or that the next commit has changes.
    pub stop: Option<Stop>,
    /// Whether an undo and an abort can remove all patches of `git am`.
    pub knows_start: bool,
}

impl Progress {
    /// Reads the state. The function blocks.
    pub fn read(repository: &Repository, snapshot: &Snapshot) -> Self {
        let status = &snapshot.status;
        let is_patch = matches!(status.in_progress, Some(InProgress::Patches { .. }));
        let knows_start = !is_patch
            || repository.knows_start_of_patches().unwrap_or_else(|error| {
                log::warn!("the start of the patches is unknown: {error}");
                false
            });
        Self {
            step: status.step,
            stop: Stop::read(repository, snapshot),
            knows_start,
        }
    }
}

impl Stop {
    fn read(repository: &Repository, snapshot: &Snapshot) -> Option<Self> {
        let status = &snapshot.status;
        let in_progress = status.in_progress.as_ref()?;
        if snapshot.conflicts() > 0 {
            return None;
        }
        let exists = |name: &str| repository.git_folder().join(name).exists();
        let is_rebase = matches!(in_progress, InProgress::Rebase { .. });
        if is_rebase && exists(REBASE_AMEND_FILE) {
            return Some(Self::Edit);
        }
        if status.changes.iter().any(|change| change.staged.is_some()) {
            return None;
        }
        let text = |name: &str| {
            let text = fs::read_to_string(repository.git_folder().join(name));
            text.unwrap_or_default()
        };
        // Git removes the name of the commit after the user creates a commit.
        let sequence = |head: &str, exit: Exit| {
            if exists(head) {
                return Self::Empty(exit);
            }
            let position = status.head.commit().map(|id| id.to_string());
            if position.is_some_and(|position| text(SEQUENCE_POSITION_FILE).trim() == position) {
                let can_skip = exit == Exit::Skip;
                return Self::LeftOut { can_skip };
            }
            Self::Ready
        };
        match in_progress {
            InProgress::Merge | InProgress::Bisect => None,
            InProgress::Patches { .. } => Some(Self::Patch),
            InProgress::CherryPick => Some(sequence(CHERRY_PICK_HEAD, Exit::Skip)),
            InProgress::Revert => Some(sequence(REVERT_HEAD, Exit::Abort)),
            InProgress::Rebase { .. } => {
                let (done, todo) = (text(REBASE_DONE_FILE), text(REBASE_TODO_FILE));
                let latest = done.lines().next_back();
                let action = latest.and_then(|step| step.split_whitespace().next());
                Some(if latest.is_some() && latest == todo.lines().next() {
                    Self::Retry
                } else if action.is_some_and(|it| STEPS_WITHOUT_COMMIT.contains(&it)) {
                    Self::Between
                } else if exists(MESSAGE_FILE) {
                    Self::Empty(Exit::Continue)
                } else {
                    Self::Ready
                })
            }
        }
    }

    /// Returns whether Continue would fail.
    pub const fn prevents_continue(self) -> bool {
        matches!(self, Self::Patch | Self::Empty(Exit::Skip | Exit::Abort))
    }

    /// Returns whether Git could not apply the changes.
    pub const fn is_refusal(self) -> bool {
        matches!(self, Self::Retry | Self::LeftOut { .. } | Self::Patch)
    }

    /// Explains the state and the buttons. `reason` is the message of Git, which is unknown
    /// after a restart of the app.
    pub fn explanation(self, reason: Option<&str>) -> String {
        let refusal =
            |part: &str| reason.map_or_else(|| format!("Git did not apply {part}."), str::to_owned);
        match self {
            Self::Ready => "All conflicts are resolved.".to_owned(),
            Self::Edit => {
                "Change the commit if necessary, stage the changes, and click Continue.".to_owned()
            }
            Self::Between => {
                "Git stopped between two commits. Click Continue to apply the next commit."
                    .to_owned()
            }
            Self::Retry => format!(
                "{} Remove the cause, and click Continue. Skip tries the same commit again. \
                 Abort ends the rebase.",
                refusal("the commit")
            ),
            Self::LeftOut { can_skip } => {
                let buttons = if can_skip {
                    "Continue and Skip leave"
                } else {
                    "Continue leaves"
                };
                format!(
                    "{} {buttons} the commit out. To include the commit, click Abort, remove \
                     the cause, and start again.",
                    refusal("the next commit")
                )
            }
            Self::Empty(exit) => {
                let exit = match exit {
                    Exit::Continue => "click Continue to leave the commit out",
                    Exit::Skip => "click Skip to leave the commit out",
                    Exit::Abort => "click Abort to end the operation",
                };
                format!("The commit has no staged changes. Stage changes, or {exit}.")
            }
            Self::Patch => format!(
                "{} Change the files and stage them, or skip the patch.",
                refusal("the patch")
            ),
        }
    }
}

/// Returns the reason in a message of Git, such as "The following untracked working tree
/// files would be overwritten by merge: a.txt."
pub(super) fn reason(message: &str) -> Option<String> {
    let lines: Vec<&str> = message
        .lines()
        .map(|line| line.split_once(ERROR).map_or(line, |(_, reason)| reason))
        .collect();
    let is_file = |line: &&str| line.starts_with('\t');
    let refused = || {
        let mut files = lines.iter().filter_map(|it| it.strip_suffix(REFUSED_PATCH));
        Some(format!("The patch does not apply to {}.", files.next()?))
    };
    let Some(position) = lines.iter().position(is_file) else {
        return refused();
    };
    let position = position.checked_sub(1)?;
    let reason = lines[position];
    let files: Vec<&str> = lines[position + 1..]
        .iter()
        .copied()
        .take_while(is_file)
        .map(str::trim)
        .collect();
    let reason = notices::sentence(reason.trim().trim_end_matches('.'));
    let named = files[..files.len().min(NAMED_FILES)].join(", ");
    let rest = match files.len().saturating_sub(NAMED_FILES) {
        0 => String::new(),
        rest => format!(", and {}", format::count(rest, "other file")),
    };
    Some(format!("{reason} {named}{rest}."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_names_the_files() {
        let message = |files: &str| {
            format!(
                "Rebasing (1/2)\rerror: The following files would be overwritten by merge:\n\
                 {files}Please move or remove them before you merge.\nAborting"
            )
        };
        let start = "The following files would be overwritten by merge:";
        assert_eq!(
            reason(&message("\ta b.txt\n")).unwrap(),
            format!("{start} a b.txt.")
        );
        assert_eq!(
            reason(&message("\ta\n\tb\n\tc\n\td\n\te\n")).unwrap(),
            format!("{start} a, b, c, and 2 other files.")
        );
        assert_eq!(
            reason("Applying: x\npatch failed: a.txt:1\na.txt: patch does not apply").unwrap(),
            "The patch does not apply to a.txt."
        );
        assert_eq!(reason("The previous cherry-pick is now empty"), None);
    }

    #[test]
    fn a_revert_has_no_button_to_skip() {
        let left_out = Stop::LeftOut { can_skip: false };
        assert!(!left_out.explanation(None).contains("Skip"));
        assert!(
            Stop::Empty(Exit::Abort)
                .explanation(None)
                .contains("click Abort")
        );
    }
}
