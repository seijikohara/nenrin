//! The changes that a user can make to a repository.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use crate::{
    Error, Fingerprint, Head, LineSelection, Oid, RebaseStep, StepId,
    invocation::{Invocation, KEEP_SUBMODULES},
    short_name,
};

/// A change of a repository.
///
/// A `source`, an `onto`, a `start`, and a `target` are any names that Git
/// understands, such as `refs/heads/main`, `HEAD~2`, or a hash. Use the full names
/// of branches and tags, because a branch and a tag can have the same short name.
/// The other names of branches have no prefix such as `refs/heads/`.
///
/// A `head` is the position that the user saw, and a `step` is the
/// [step](crate::Status::step) of the interrupted operation. [`Repository::perform`]
/// refuses the operation if the repository has another position or step now.
///
/// `without_undo` is whether the user agreed that no undo is possible. While an
/// interrupted operation waits, [`Repository::perform`] cannot record a change
/// separately, and refuses the operation without this agreement.
///
/// [`Repository::perform`]: crate::Repository::perform
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    /// Adds the changes of files to the next commit.
    Stage {
        /// The paths, relative to the root of the working tree.
        paths: Vec<PathBuf>,
    },
    /// Removes the changes of files from the next commit.
    Unstage {
        /// The paths, relative to the root of the working tree.
        paths: Vec<PathBuf>,
    },
    /// Returns files to the version in the index. Untracked files are deleted.
    Discard {
        /// The paths, relative to the root of the working tree.
        paths: Vec<PathBuf>,
        /// Whether the user agreed that no undo is possible.
        without_undo: bool,
    },
    /// Stages, unstages, or discards individual lines of a file.
    ApplyLines {
        /// The effect.
        target: PatchTarget,
        /// The path, relative to the root of the working tree.
        path: PathBuf,
        /// The lines of the difference with the default options.
        lines: LineSelection,
        /// The difference that the user saw. The same numbers can mean other lines
        /// in another one.
        fingerprint: Fingerprint,
        /// Whether the user agreed that no undo is possible. Only discarded lines need
        /// the agreement.
        without_undo: bool,
    },
    /// Creates a commit from the staged changes.
    Commit {
        /// The complete message.
        message: String,
        /// Whether the commit replaces the latest one.
        amends: bool,
        /// The branch that receives the commit. An amended commit also needs the same
        /// latest commit.
        head: Head,
    },
    /// Checks out a local branch, or creates a local branch for a remote branch.
    SwitchBranch {
        /// The name, such as `refs/heads/main` or `refs/remotes/origin/main`.
        name: String,
    },
    /// Checks out a commit without a branch.
    SwitchCommit {
        /// The commit or a tag.
        target: String,
    },
    /// Creates a branch.
    CreateBranch {
        /// The name of the new branch.
        name: String,
        /// The position of the new branch.
        start: String,
        /// Whether Git checks out the new branch.
        switches: bool,
    },
    /// Changes the name of a branch.
    RenameBranch {
        /// The current name.
        from: String,
        /// The new name.
        to: String,
    },
    /// Deletes local branches, even if no other branch contains their commits.
    DeleteBranches {
        /// The names.
        names: Vec<String>,
    },
    /// Deletes a branch on a remote.
    DeleteRemoteBranch(RemoteBranchName),
    /// Sets or removes the branch on a remote that belongs to a local branch.
    SetUpstream {
        /// The local branch.
        branch: String,
        /// The full name of the branch, such as `refs/remotes/origin/main`.
        upstream: Option<String>,
    },
    /// Combines another branch with the current branch.
    Merge {
        /// The other branch.
        source: String,
        /// The form of the result.
        mode: MergeMode,
        /// The branch that receives the commits.
        head: Head,
    },
    /// Moves the commits of the current branch to another position.
    Rebase {
        /// The new position.
        onto: String,
        /// The branch with the commits.
        head: Head,
    },
    /// Changes individual commits of the current branch.
    RebaseCommits {
        /// The commit before the first step. `None` starts at the first commit of
        /// the branch.
        base: Option<Oid>,
        /// All commits after `base` in the new order, the oldest first.
        steps: Vec<RebaseStep>,
        /// The position with the original commits. A new commit would disappear,
        /// because no step contains it.
        head: Head,
    },
    /// Copies commits to the current branch.
    CherryPick {
        /// The commits, the oldest first.
        ids: Vec<Oid>,
        /// The branch that receives the commits.
        head: Head,
    },
    /// Creates commits that reverse other commits.
    Revert {
        /// The commits, the newest first.
        ids: Vec<Oid>,
        /// The branch that receives the commits.
        head: Head,
    },
    /// Moves the current branch to a commit.
    Reset {
        /// The new position.
        target: String,
        /// What happens with the changes.
        mode: ResetMode,
        /// The branch and the commit that it leaves.
        head: Head,
        /// Whether the user agreed that no undo is possible.
        without_undo: bool,
    },
    /// Continues an interrupted operation after the user resolved the conflicts.
    Continue {
        /// The step that the user saw.
        step: Option<StepId>,
    },
    /// Leaves out the current commit of an interrupted operation.
    Skip {
        /// The step that the user saw.
        step: Option<StepId>,
    },
    /// Ends an interrupted operation, and restores the state before it.
    Abort {
        /// The step that the user saw.
        step: Option<StepId>,
    },
    /// Resolves the conflicts of files.
    Resolve {
        /// The paths, relative to the root of the working tree.
        paths: Vec<PathBuf>,
        /// The version that remains.
        side: Side,
        /// The step that the user saw. The conflicts of a stash belong to no step.
        step: Option<StepId>,
    },
    /// Puts changes aside.
    SaveStash {
        /// The description. An empty text uses the description of Git.
        message: String,
        /// Whether the stash contains untracked files.
        includes_untracked: bool,
    },
    /// Restores the changes of a stash.
    ApplyStash {
        /// The commit of the stash. The position changes if another app adds a stash.
        id: Oid,
        /// Whether Git deletes the stash afterwards.
        drops: bool,
    },
    /// Deletes a stash.
    DropStash {
        /// The commit of the stash.
        id: Oid,
    },
    /// Creates a tag.
    CreateTag {
        /// The name.
        name: String,
        /// The commit.
        target: String,
        /// The message of an annotated tag. An empty text creates a lightweight
        /// tag.
        message: String,
    },
    /// Deletes a tag in this repository.
    DeleteTag {
        /// The name.
        name: String,
    },
    /// Copies a tag to a remote.
    PushTag {
        /// The remote.
        remote: String,
        /// The name.
        name: String,
    },
    /// Reads new commits from all remotes, and removes the branches that do not
    /// exist any more on the remotes.
    Fetch,
    /// Reads new commits from one remote, and removes the branches that do not
    /// exist any more on it.
    FetchRemote {
        /// The remote.
        name: String,
    },
    /// Reads new commits, and adds them to the current branch.
    Pull {
        /// What happens if both sides have new commits.
        mode: PullMode,
        /// The branch that receives the commits.
        head: Head,
        /// The [name](crate::Upstream::name) of the upstream of the branch.
        upstream: Option<String>,
    },
    /// Copies the commits of a local branch to a remote.
    Push {
        /// The local branch.
        branch: String,
        /// The destination. The operation also sets the upstream of the branch.
        destination: RemoteBranchName,
        /// The latest commit of the remote branch that the user saw. The push replaces
        /// it, and Git refuses the push if the branch has another one. `None` can only
        /// add commits.
        replaces: Option<Oid>,
    },
    /// Adds a remote.
    AddRemote {
        /// The name.
        name: String,
        /// The address.
        url: String,
    },
    /// Changes the address of a remote.
    SetRemoteUrl {
        /// The name.
        name: String,
        /// The new address.
        url: String,
    },
    /// Removes a remote.
    RemoveRemote {
        /// The name.
        name: String,
    },
    /// Creates a working tree for a branch.
    AddWorktree {
        /// The new folder.
        path: PathBuf,
        /// The branch.
        branch: String,
        /// The position of a new branch. `None` uses an existing branch.
        start: Option<String>,
    },
    /// Removes a working tree and its folder.
    RemoveWorktree {
        /// The folder.
        path: PathBuf,
        /// Whether Git also deletes changes that are not in a commit.
        discards_changes: bool,
    },
    /// Removes the information about working trees whose folder is missing.
    PruneWorktrees,
    /// Checks out the commits of the submodules that the current commit needs.
    UpdateSubmodules,
}

/// The effect of an operation with individual lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatchTarget {
    /// Adds unstaged lines to the next commit.
    Stage,
    /// Removes staged lines from the next commit.
    Unstage,
    /// Removes unstaged lines from the working tree.
    Discard,
}

/// The name of a branch on a remote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteBranchName {
    /// The name of the remote, such as `origin`.
    pub remote: String,
    /// The name of the branch without the remote.
    pub branch: String,
}

/// The form of the result of a merge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MergeMode {
    /// Moves the branch forward if possible, and creates a merge commit
    /// otherwise.
    #[default]
    Automatic,
    /// Always creates a merge commit.
    MergeCommit,
    /// Moves the branch forward, or fails.
    FastForward,
    /// Stages all changes of the other branch without a commit.
    Squash,
}

/// What a pull does if both sides have new commits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PullMode {
    /// Fails, so the user can decide.
    #[default]
    FastForward,
    /// Moves the local commits after the commits of the remote.
    Rebase,
    /// Creates a merge commit.
    Merge,
}

/// What a reset does with the changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetMode {
    /// Keeps the changes, and stages the changes of the removed commits.
    Soft,
    /// Keeps the changes without staging them.
    Mixed,
    /// Removes all changes of tracked files.
    Hard,
}

/// The version of a file that remains after a conflict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// The version of the current branch.
    Ours,
    /// The version of the other branch.
    Theirs,
    /// The file in the working tree, which the user edited.
    Edited,
}

/// The branch on a remote that belongs to the current branch.
pub(crate) const UPSTREAM: &str = "@{upstream}";

impl Operation {
    /// Describes the operation for the list of undo steps, such as
    /// "Commit “Add a login page”" or "Merge feature".
    pub fn title(&self) -> String {
        match self {
            Self::Stage { paths } => format!("Stage {}", files(paths)),
            Self::Unstage { paths } => format!("Unstage {}", files(paths)),
            Self::Discard { paths, .. } => format!("Discard the changes in {}", files(paths)),
            Self::ApplyLines { target, path, .. } => {
                let verb = match target {
                    PatchTarget::Stage => "Stage",
                    PatchTarget::Unstage => "Unstage",
                    PatchTarget::Discard => "Discard",
                };
                format!("{verb} lines of {}", path.display())
            }
            Self::Commit {
                message, amends, ..
            } => {
                let verb = if *amends { "Amend" } else { "Commit" };
                format!("{verb} “{}”", subject(message))
            }
            Self::SwitchBranch { name } => format!("Switch to {}", label(name)),
            Self::SwitchCommit { target } => format!("Switch to {}", label(target)),
            Self::CreateBranch { name, .. } => format!("Create the branch {name}"),
            Self::RenameBranch { from, to } => format!("Rename the branch {from} to {to}"),
            Self::DeleteBranches { names } => match names.as_slice() {
                [name] => format!("Delete the branch {name}"),
                _ => format!("Delete {} branches", names.len()),
            },
            Self::DeleteRemoteBranch(RemoteBranchName { remote, branch }) => {
                format!("Delete the branch {remote}/{branch}")
            }
            Self::SetUpstream { branch, upstream } => match upstream {
                Some(upstream) => {
                    format!("Set the upstream of {branch} to {}", label(upstream))
                }
                None => format!("Remove the upstream of {branch}"),
            },
            Self::Merge { source, .. } => format!("Merge {}", label(source)),
            Self::Rebase { onto, .. } => format!("Rebase onto {}", label(onto)),
            Self::RebaseCommits { steps, .. } => format!("Rebase {}", count(steps.len(), "commit")),
            Self::CherryPick { ids, .. } => format!("Cherry-pick {}", commits(ids)),
            Self::Revert { ids, .. } => format!("Revert {}", commits(ids)),
            Self::Reset { target, .. } => format!("Reset to {}", label(target)),
            Self::Continue { .. } => "Continue".to_owned(),
            Self::Skip { .. } => "Skip the commit".to_owned(),
            Self::Abort { .. } => "Abort".to_owned(),
            Self::Resolve { paths, .. } => format!("Resolve the conflicts in {}", files(paths)),
            Self::SaveStash { message, .. } if message.trim().is_empty() => {
                "Stash the changes".to_owned()
            }
            Self::SaveStash { message, .. } => format!("Stash “{}”", subject(message)),
            Self::ApplyStash { id, drops } => {
                let verb = if *drops { "Pop" } else { "Apply" };
                format!("{verb} the stash {}", id.short())
            }
            Self::DropStash { id } => format!("Delete the stash {}", id.short()),
            Self::CreateTag { name, .. } => format!("Create the tag {name}"),
            Self::DeleteTag { name } => format!("Delete the tag {name}"),
            Self::PushTag { remote, name } => format!("Push the tag {name} to {remote}"),
            Self::Fetch => "Fetch".to_owned(),
            Self::FetchRemote { name } => format!("Fetch {name}"),
            Self::Pull { .. } => "Pull".to_owned(),
            Self::Push { branch, .. } => format!("Push {branch}"),
            Self::AddRemote { name, .. } => format!("Add the remote {name}"),
            Self::SetRemoteUrl { name, .. } => format!("Change the address of {name}"),
            Self::RemoveRemote { name } => format!("Remove the remote {name}"),
            Self::AddWorktree { path, .. } => format!("Add the worktree {}", file_name(path)),
            Self::RemoveWorktree { path, .. } => format!("Remove the worktree {}", file_name(path)),
            Self::PruneWorktrees => "Remove the information about missing worktrees".to_owned(),
            Self::UpdateSubmodules => "Update the submodules".to_owned(),
        }
    }

    /// Returns the Git commands that [`Repository::perform`] runs, as the user
    /// would write them in a terminal. A dialog shows them before the user
    /// confirms the operation.
    ///
    /// The list is empty if the commands depend on the state of the repository.
    ///
    /// [`Repository::perform`]: crate::Repository::perform
    pub fn commands(&self) -> Vec<String> {
        self.preparation()
            .into_iter()
            .chain(self.invocations().unwrap_or_default())
            .map(|invocation| invocation.display())
            .collect()
    }

    /// Describes the run that only reads from a remote.
    ///
    /// The run can take minutes. It is separate from the changes, so the state
    /// before the changes contains the files that the user saves in the meantime.
    pub(crate) fn preparation(&self) -> Option<Invocation> {
        matches!(self, Self::Pull { .. }).then(|| Invocation::new(["fetch", "--progress"]))
    }

    /// Describes the runs that change the repository. Returns `None` if they
    /// depend on the state of the repository.
    pub(crate) fn invocations(&self) -> Option<Vec<Invocation>> {
        let invocation = match self {
            Self::Stage { paths } | Self::Unstage { paths } if paths.is_empty() => {
                // Without a path, Git would change all files.
                return Some(Vec::new());
            }
            Self::Stage { paths } => Invocation::for_paths(["add", "--all"], paths.clone()),
            // In contrast to `git restore --staged`, a reset needs no commit.
            Self::Unstage { paths } => Invocation::for_paths(["reset", "--quiet"], paths.clone()),
            Self::Commit {
                message, amends, ..
            } => {
                let message = format!("--message={message}");
                let amend = amends.then_some("--amend");
                Invocation::new(["commit"].into_iter().chain(amend).chain([&*message]))
            }
            Self::SwitchCommit { target } => {
                Invocation::new(["switch", KEEP_SUBMODULES, "--detach", target])
            }
            Self::CreateBranch {
                name,
                start,
                switches: true,
            } => Invocation::new(["switch", KEEP_SUBMODULES, "--create", name, start]),
            Self::CreateBranch { name, start, .. } => Invocation::new(["branch", name, start]),
            Self::RenameBranch { from, to } => Invocation::new(["branch", "--move", from, to]),
            Self::DeleteBranches { names } if names.is_empty() => return Some(Vec::new()),
            Self::DeleteBranches { names } => Invocation::new(
                ["branch", "--delete", "--force"]
                    .into_iter()
                    .chain(names.iter().map(String::as_str)),
            ),
            Self::DeleteRemoteBranch(RemoteBranchName { remote, branch }) => {
                let branch = format!("refs/heads/{branch}");
                Invocation::new(["push", "--progress", "--delete", remote, &branch])
            }
            Self::SetUpstream { branch, upstream } => match upstream {
                Some(upstream) => {
                    let upstream = format!("--set-upstream-to={upstream}");
                    Invocation::new(["branch", &upstream, branch])
                }
                None => Invocation::new(["branch", "--unset-upstream", branch]),
            },
            Self::Merge { source, mode, .. } => {
                // The options have a higher priority than the setting `merge.ff`.
                let options: &[&str] = match mode {
                    MergeMode::Automatic => &["--ff"],
                    MergeMode::MergeCommit => &["--no-ff"],
                    MergeMode::FastForward => &["--ff-only"],
                    MergeMode::Squash => &["--squash", "--ff"],
                };
                let arguments = ["merge", "--no-edit"].iter().chain(options);
                Invocation::new(arguments.copied().chain([source.as_str()]))
            }
            Self::Rebase { onto, .. } => Invocation::new(["rebase", "--autostash", onto]),
            Self::RebaseCommits { base, .. } => {
                // The list of steps can contain copies of the commits with new
                // messages. Git would report the original commits as missing.
                let arguments = [
                    "-c",
                    "rebase.missingCommitsCheck=ignore",
                    "rebase",
                    "--interactive",
                    "--autostash",
                ];
                let base = base.map_or_else(|| "--root".to_owned(), |id| id.to_string());
                Invocation::new(arguments.into_iter().chain([&*base]))
            }
            Self::CherryPick { ids, .. } => {
                let ids = ids.iter().map(Oid::to_string);
                Invocation::new(["cherry-pick".to_owned()].into_iter().chain(ids))
            }
            Self::Revert { ids, .. } => {
                let options = ["revert", "--no-edit"].map(str::to_owned);
                let ids = ids.iter().map(Oid::to_string);
                Invocation::new(options.into_iter().chain(ids))
            }
            Self::Reset { target, mode, .. } => {
                let options: &[&str] = match mode {
                    ResetMode::Soft => &["--soft"],
                    ResetMode::Mixed => &["--mixed"],
                    ResetMode::Hard => &["--hard", KEEP_SUBMODULES],
                };
                // The hyphens tell Git that the target is not a file.
                let arguments = ["reset"].iter().chain(options);
                Invocation::new(arguments.copied().chain([target.as_str(), "--"]))
            }
            Self::SaveStash {
                message,
                includes_untracked,
            } => {
                let mut arguments = vec!["stash".to_owned(), "push".to_owned()];
                if *includes_untracked {
                    arguments.push("--include-untracked".to_owned());
                }
                if !message.trim().is_empty() {
                    arguments.push(format!("--message={message}"));
                }
                Invocation::new(arguments)
            }
            Self::CreateTag {
                name,
                target,
                message,
            } => {
                if message.trim().is_empty() {
                    // Git would ask for a message if the user signs all tags.
                    Invocation::new(["tag", "--no-sign", name, target])
                } else {
                    // By default, Git removes lines that start with `#`.
                    let message = format!("--message={message}");
                    let options = ["tag", "--annotate", "--cleanup=whitespace"];
                    Invocation::new(options.into_iter().chain([&*message, name, target]))
                }
            }
            Self::DeleteTag { name } => Invocation::new(["tag", "--delete", name]),
            Self::PushTag { remote, name } => {
                let tag = format!("refs/tags/{name}");
                Invocation::new(["push", "--progress", remote, &tag])
            }
            Self::Fetch => Invocation::new(["fetch", "--all", "--prune", "--progress"]),
            Self::FetchRemote { name } => Invocation::new(["fetch", "--prune", "--progress", name]),
            Self::Pull { mode, .. } => match mode {
                PullMode::FastForward => Invocation::new(["merge", "--ff-only", UPSTREAM]),
                PullMode::Rebase => Invocation::new(["rebase", "--autostash", UPSTREAM]),
                PullMode::Merge => Invocation::new(["merge", "--no-edit", "--ff", UPSTREAM]),
            },
            Self::Push {
                branch,
                destination,
                replaces,
            } => {
                let target = format!("refs/heads/{}", destination.branch);
                let refs = format!("refs/heads/{branch}:{target}");
                // Without the commit, Git would compare the branch with the latest
                // fetch. Another app can fetch commits that the user has not seen.
                let lease = replaces.map(|id| format!("--force-with-lease={target}:{id}"));
                let options = ["push", "--progress", "--set-upstream"];
                let refs = [destination.remote.as_str(), &refs];
                Invocation::new(options.into_iter().chain(lease.as_deref()).chain(refs))
            }
            Self::AddRemote { name, url } => Invocation::new(["remote", "add", name, url]),
            Self::SetRemoteUrl { name, url } => Invocation::new(["remote", "set-url", name, url]),
            Self::RemoveRemote { name } => Invocation::new(["remote", "remove", name]),
            Self::AddWorktree {
                path,
                branch,
                start,
            } => {
                let mut arguments: Vec<OsString> = vec!["worktree".into(), "add".into()];
                if start.is_some() {
                    arguments.extend(["-b".into(), branch.into()]);
                }
                let start = start.as_ref().unwrap_or(branch);
                arguments.extend(["--".into(), path.into(), start.into()]);
                Invocation::new(arguments)
            }
            Self::RemoveWorktree {
                path,
                discards_changes,
            } => {
                let mut arguments: Vec<OsString> = vec!["worktree".into(), "remove".into()];
                if *discards_changes {
                    arguments.push("--force".into());
                }
                arguments.extend(["--".into(), path.into()]);
                Invocation::new(arguments)
            }
            Self::PruneWorktrees => Invocation::new(["worktree", "prune"]),
            Self::UpdateSubmodules => {
                let options = ["--init", "--recursive", "--progress"];
                Invocation::new(["submodule", "update"].into_iter().chain(options))
            }
            Self::Discard { .. }
            | Self::ApplyLines { .. }
            | Self::SwitchBranch { .. }
            | Self::ApplyStash { .. }
            | Self::DropStash { .. }
            | Self::Continue { .. }
            | Self::Skip { .. }
            | Self::Abort { .. }
            | Self::Resolve { .. } => return None,
        };
        Some(vec![invocation])
    }

    /// Returns an error if Git would read a name as an option.
    ///
    /// Git also forbids a hyphen at the start of most names. The check gives all
    /// commands the same behavior.
    pub(crate) fn check_names(&self) -> Result<(), Error> {
        let names: Vec<&str> = match self {
            Self::SwitchBranch { name }
            | Self::DeleteTag { name }
            | Self::FetchRemote { name }
            | Self::RemoveRemote { name } => vec![name],
            Self::SwitchCommit { target } | Self::Reset { target, .. } => vec![target],
            Self::CreateBranch { name, start, .. } => vec![name, start],
            Self::RenameBranch { from, to } => vec![from, to],
            Self::DeleteBranches { names } => names.iter().map(String::as_str).collect(),
            Self::DeleteRemoteBranch(RemoteBranchName { remote, .. })
            | Self::PushTag { remote, .. } => vec![remote],
            Self::Push { destination, .. } => vec![&destination.remote],
            Self::SetUpstream { branch, .. } => vec![branch],
            Self::Merge { source, .. } => vec![source],
            Self::Rebase { onto, .. } => vec![onto],
            Self::CreateTag { name, target, .. } => vec![name, target],
            Self::AddRemote { name, url } | Self::SetRemoteUrl { name, url } => vec![name, url],
            Self::AddWorktree { branch, start, .. } => [Some(branch), start.as_ref()]
                .into_iter()
                .flatten()
                .map(String::as_str)
                .collect(),
            _ => Vec::new(),
        };
        match names.iter().find(|name| name.starts_with('-')) {
            Some(name) => Err(Error::NotPossible(format!(
                "“{name}” is not a valid name, because it starts with a hyphen"
            ))),
            None => Ok(()),
        }
    }
}

/// Describes files: the only file with its path, or the number of files.
fn files(paths: &[PathBuf]) -> String {
    match paths {
        [path] => path.display().to_string(),
        _ => count(paths.len(), "file"),
    }
}

fn commits(ids: &[Oid]) -> String {
    match ids {
        [id] => id.short(),
        _ => count(ids.len(), "commit"),
    }
}

fn count(number: usize, noun: &str) -> String {
    let ending = if number == 1 { "" } else { "s" };
    format!("{number} {noun}{ending}")
}

/// Returns the first line of a message.
fn subject(message: &str) -> &str {
    message.trim().lines().next().unwrap_or_default()
}

/// Shortens a hash and the full name of a branch or a tag.
fn label(name: &str) -> String {
    name.parse::<Oid>()
        .map_or_else(|_| short_name(name).to_owned(), Oid::short)
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

    fn head() -> Head {
        Head::Detached(HASH.parse().unwrap())
    }

    #[test]
    fn a_title_names_the_only_object_or_the_number_of_objects() {
        let discard = |paths: &[&str]| Operation::Discard {
            paths: paths.iter().map(PathBuf::from).collect(),
            without_undo: false,
        };
        assert_eq!(
            discard(&["src/a.rs"]).title(),
            "Discard the changes in src/a.rs"
        );
        assert_eq!(
            discard(&["a", "b", "c"]).title(),
            "Discard the changes in 3 files"
        );
        let id = HASH.parse().unwrap();
        let pick = Operation::CherryPick {
            ids: vec![id],
            head: head(),
        };
        assert_eq!(pick.title(), "Cherry-pick 01234567");
        let revert = Operation::Revert {
            ids: vec![id, id],
            head: head(),
        };
        assert_eq!(revert.title(), "Revert 2 commits");
    }

    #[test]
    fn a_title_contains_only_the_first_line_of_a_message() {
        let commit = Operation::Commit {
            message: "\nAdd a login page\n\nThe page has two fields.".to_owned(),
            amends: false,
            head: head(),
        };
        assert_eq!(commit.title(), "Commit “Add a login page”");
    }

    #[test]
    fn a_title_shortens_only_hashes() {
        let switch = |target: &str| {
            let target = target.to_owned();
            Operation::SwitchCommit { target }.title()
        };
        assert_eq!(switch(HASH), "Switch to 01234567");
        assert_eq!(switch("v1.0"), "Switch to v1.0");
    }

    #[test]
    fn the_commands_need_no_quotes_for_the_shell() {
        let push = Operation::Push {
            branch: "main".to_owned(),
            destination: RemoteBranchName {
                remote: "origin".to_owned(),
                branch: "work".to_owned(),
            },
            replaces: Some(HASH.parse().unwrap()),
        };
        assert_eq!(
            push.commands(),
            [format!(
                "git push --progress --set-upstream \
                 --force-with-lease=refs/heads/work:{HASH} origin \
                 refs/heads/main:refs/heads/work"
            )]
        );
    }

    #[test]
    fn a_pull_reads_from_the_remote_first() {
        let pull = Operation::Pull {
            mode: PullMode::Rebase,
            head: head(),
            upstream: None,
        };
        assert_eq!(
            pull.commands(),
            ["git fetch --progress", "git rebase --autostash @{upstream}"]
        );
    }

    #[test]
    fn commands_that_depend_on_the_repository_are_unknown() {
        assert!(Operation::Continue { step: None }.commands().is_empty());
        let discard = Operation::Discard {
            paths: vec!["a".into()],
            without_undo: false,
        };
        assert!(discard.commands().is_empty());
    }

    #[test]
    fn an_empty_list_of_files_does_not_mean_all_files() {
        let paths = Vec::new();
        assert!(Operation::Unstage { paths }.commands().is_empty());
    }

    #[test]
    fn a_name_cannot_become_an_option() {
        let merge = Operation::Merge {
            source: "--abort".to_owned(),
            mode: MergeMode::Automatic,
            head: head(),
        };
        assert!(matches!(merge.check_names(), Err(Error::NotPossible(_))));
    }
}
