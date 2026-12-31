//! What an operation does in the current state of a repository.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use crate::{
    Error, Fingerprint, LineSelection, Oid, Operation, PatchTarget, PullMode, RebaseAction,
    RebaseStep, Repository, ResetMode, Side,
    disk::{files_in_place_of, is_trackable, repository_around},
    interruption::{Interruption, InterruptionKind, read_if_exists},
    invocation::{Invocation, KEEP_SUBMODULES, KEEP_SUBMODULES_IN_STEPS},
    operation::UPSTREAM,
    short_name,
    snapshot::{
        Entry, FileFootprint, Footprint, OURS, StashFootprint, THEIRS, branch_ref, conflicts,
        parse_changes, parse_entries, parse_paths, tag_ref,
    },
};

/// The length of the paths in the arguments of one command in bytes. macOS limits
/// the arguments and the environment together to 1 MiB.
const MAX_PATHS_LENGTH: usize = 256 * 1024;

/// The name that Git gives to the commit at which a rebase stopped.
const STOPPED_COMMIT: &str = "REBASE_HEAD";

/// The runs of Git for an operation, and the parts of the repository that they can
/// change.
pub(crate) struct Plan {
    pub invocations: Vec<Invocation>,
    /// The stash that disappears after all runs, and its current name. Only the commit
    /// identifies the stash, because the name can change during the runs.
    pub deleted_stash: Option<(Oid, String)>,
    /// The parts to record. `None` means that the user cannot undo the operation.
    pub footprint: Option<Footprint>,
    /// The untracked files that the operation can replace or delete.
    pub untracked: Vec<PathBuf>,
    /// The files that the operation can write. A run that ends early can leave
    /// files that the index does not contain yet.
    pub written: BTreeSet<PathBuf>,
}

impl Plan {
    /// Returns whether the operation affects neither the current branch nor the
    /// files. The user can undo it separately from an interrupted operation.
    pub fn is_independent(&self) -> bool {
        let footprint = self.footprint.as_ref();
        footprint.is_some_and(|footprint| footprint.files == FileFootprint::None)
    }

    /// Returns the commands that will run, as the user would write them in a terminal.
    pub fn commands(&self) -> Vec<String> {
        let deletion = self.deleted_stash.iter();
        let deletion = deletion.map(|(_, name)| Invocation::new(["stash", "drop", name]));
        let runs = self.invocations.iter().cloned().chain(deletion);
        runs.map(|run| run.display()).collect()
    }

    fn unrecorded(invocations: Vec<Invocation>) -> Self {
        Self {
            invocations,
            deleted_stash: None,
            footprint: None,
            untracked: Vec::new(),
            written: BTreeSet::new(),
        }
    }

    fn recorded(invocations: Vec<Invocation>, files: FileFootprint) -> Self {
        Self {
            footprint: Some(Footprint {
                refs: BTreeSet::new(),
                stashes: StashFootprint::OnlyAutostash,
                files,
            }),
            ..Self::unrecorded(invocations)
        }
    }

    /// Adds branches and tags to the parts to record.
    fn with_refs(mut self, refs: impl IntoIterator<Item = String>) -> Self {
        if let Some(footprint) = &mut self.footprint {
            footprint.refs.extend(refs);
        }
        self
    }

    /// Adds the change of the stashes to the parts to record.
    fn with_stashes(mut self, stashes: StashFootprint) -> Self {
        if let Some(footprint) = &mut self.footprint {
            footprint.stashes = stashes;
        }
        self
    }

    /// Deletes a stash after all runs.
    fn with_deletion(mut self, id: Oid, name: String) -> Self {
        self.deleted_stash = Some((id, name));
        self.with_stashes(StashFootprint::Deleted(id))
    }

    /// Adds the files that Git writes, and the untracked files in their place.
    fn with_files(self, files: WrittenFiles) -> Self {
        Self {
            untracked: files.untracked,
            written: files.paths,
            ..self
        }
    }
}

/// The files that a checkout writes.
struct WrittenFiles {
    paths: BTreeSet<PathBuf>,
    /// The untracked files that Git can replace or delete.
    untracked: Vec<PathBuf>,
}

impl Repository {
    /// Describes the runs of Git for an operation.
    ///
    /// Returns [`Error::NotPossible`] if the operation has no meaning in the
    /// current state, or if it would delete files that the plan cannot record.
    pub(crate) fn plan(
        &self,
        operation: &Operation,
        interruption: Option<&Interruption>,
    ) -> Result<Plan, Error> {
        let known = operation.invocations().unwrap_or_default();
        // Git can put the changes aside first. It then writes the files of the current commit
        // again, also the ones that the user removed only from the index.
        let checkout = |targets: &[&str], commits: &[Oid]| {
            let files = self.written_files(&[&["HEAD"], targets].concat(), commits)?;
            let plan = Plan::recorded(known.clone(), FileFootprint::Checkout);
            Ok::<_, Error>(plan.with_files(files))
        };
        Ok(match operation {
            Operation::Discard { paths, .. } => self.plan_discard(paths)?,
            Operation::ApplyLines {
                target,
                path,
                lines,
                fingerprint,
                ..
            } => self.plan_lines(*target, path, lines, *fingerprint)?,
            Operation::Commit { amends, .. } => {
                let replaces = !amends && self.is_at_empty_start()?;
                let options = replaces.then_some(["--amend", "--reset-author"]);
                let run = |run| {
                    let options = options.into_iter().flatten();
                    options.fold(run, Invocation::argument)
                };
                Plan::recorded(known.into_iter().map(run).collect(), FileFootprint::Index)
            }
            Operation::SwitchBranch { name } => self.plan_switch(name)?,
            Operation::SwitchCommit { target } => checkout(&[target], &[])?,
            Operation::CreateBranch {
                name,
                start,
                switches,
            } => {
                let plan = if *switches {
                    checkout(&[start], &[])?
                } else {
                    Plan::recorded(known, FileFootprint::None)
                };
                plan.with_refs([branch_ref(name)])
            }
            Operation::RenameBranch { .. } => Plan::recorded(known, FileFootprint::None),
            Operation::DeleteBranches { names } => {
                let names = names.iter().map(|name| branch_ref(name));
                Plan::recorded(known, FileFootprint::None).with_refs(names)
            }
            Operation::Merge { source, .. } => {
                let mut plan = checkout(&[source], &[])?;
                if let Some(message) = self.merge_message(source)? {
                    let message = format!("--message={message}");
                    plan.invocations = known
                        .iter()
                        .map(|run| run.clone().argument(&message))
                        .collect();
                }
                plan
            }
            Operation::Rebase { onto, .. } => {
                let commits = self.commits_in_rebase(onto)?;
                checkout(&[onto], &commits)?.with_refs(self.branches_in_rebase()?)
            }
            Operation::RebaseCommits { base, steps, .. } => {
                let commits: Vec<_> = steps.iter().map(|step| step.id).collect();
                let base = base.map(|base| base.to_string());
                let targets: Vec<_> = base.as_deref().into_iter().collect();
                let mut plan = checkout(&targets, &commits)?;
                let editor = self.write_rebase_steps(steps, base.is_none())?;
                plan.invocations = known
                    .into_iter()
                    .map(|run| run.env("GIT_SEQUENCE_EDITOR", &editor))
                    .collect();
                plan
            }
            Operation::CherryPick { ids, .. } | Operation::Revert { ids, .. } => {
                checkout(&[], ids)?
            }
            Operation::Reset {
                target,
                mode: ResetMode::Hard,
                ..
            } => checkout(&[target], &[])?,
            Operation::Reset { .. } => Plan::recorded(known, FileFootprint::Index),
            Operation::Pull { mode, .. } => {
                if *mode == PullMode::Rebase {
                    let commits = self.commits_in_rebase(UPSTREAM)?;
                    checkout(&[UPSTREAM], &commits)?.with_refs(self.branches_in_rebase()?)
                } else {
                    checkout(&[UPSTREAM], &[])?
                }
            }
            Operation::SaveStash {
                includes_untracked, ..
            } => {
                let includes_untracked = *includes_untracked;
                let stashes = StashFootprint::New { includes_untracked };
                let mut plan = checkout(&[], &[])?.with_stashes(stashes);
                if includes_untracked {
                    plan.untracked.extend(parse_paths(&self.untracked_files()?));
                }
                plan
            }
            Operation::ApplyStash { id, drops } => {
                let name = self.name_of_stash(*id)?;
                let commit = id.to_string();
                let mut files = self.written_files(&[&commit], &[])?;
                // The third parent contains the untracked files. It is optional.
                let third = format!("{commit}^3");
                let stored = self.paths_if_exists(&third)?;
                files.untracked.extend(stored.iter().cloned());
                files.paths.extend(stored);
                // `git stash pop` needs a number. Another app can change the numbers.
                let run = Invocation::new(["stash", "apply", &commit]);
                let plan = Plan::recorded(vec![run], FileFootprint::All)
                    .with_stashes(StashFootprint::None)
                    .with_files(files);
                if *drops {
                    plan.with_deletion(*id, name)
                } else {
                    plan
                }
            }
            Operation::DropStash { id } => {
                let name = self.name_of_stash(*id)?;
                Plan::recorded(Vec::new(), FileFootprint::None).with_deletion(*id, name)
            }
            Operation::CreateTag { name, .. } | Operation::DeleteTag { name } => {
                Plan::recorded(known, FileFootprint::None).with_refs([tag_ref(name)])
            }
            Operation::Continue { .. } => {
                let next = self.next_step(operation, interruption)?;
                let first = self.first_commit_of_rebase()?;
                Plan::unrecorded(first.into_iter().chain([next]).collect())
            }
            Operation::Skip { .. } | Operation::Abort { .. } => {
                Plan::unrecorded(vec![self.next_step(operation, interruption)?])
            }
            Operation::Resolve { paths, side, .. } => {
                Plan::unrecorded(self.resolutions(paths, *side)?)
            }
            Operation::Stage { .. }
            | Operation::Unstage { .. }
            | Operation::DeleteRemoteBranch(_)
            | Operation::SetUpstream { .. }
            | Operation::PushTag { .. }
            | Operation::Fetch
            | Operation::FetchRemote { .. }
            | Operation::Push { .. }
            | Operation::AddRemote { .. }
            | Operation::SetRemoteUrl { .. }
            | Operation::RemoveRemote { .. }
            | Operation::AddWorktree { .. }
            | Operation::RemoveWorktree { .. }
            | Operation::PruneWorktrees
            | Operation::UpdateSubmodules => Plan::unrecorded(known),
        })
    }

    /// Lists the files that a checkout writes, and the untracked files that it can
    /// delete.
    ///
    /// Git protects most untracked files. It replaces ignored files without a
    /// question, and a hard reset replaces all files. `targets` are the names of
    /// commits that Git checks out. `commits` are the commits that Git applies.
    ///
    /// Git changes no files in a submodule, so the lists do not contain its files.
    fn written_files(&self, targets: &[&str], commits: &[Oid]) -> Result<WrittenFiles, Error> {
        let index = self.call(["ls-files", "--stage", "-z"]).output()?;
        let (tracked, mut submodules) = parse_entries(&index);
        let mut paths = BTreeSet::new();
        for target in targets {
            let call = self.call(["ls-tree", "-r", "-z", "--full-tree", target]);
            let entries = match call.output() {
                // Git explains an unknown name when the operation runs.
                Err(Error::Command { .. }) => continue,
                output => parse_entries(&output?),
            };
            paths.extend(entries.0);
            submodules.extend(entries.1);
        }
        if !commits.is_empty() {
            let ids: String = commits.iter().map(|id| format!("{id}\n")).collect();
            let output = self
                .call(["diff-tree", "--stdin", "-r", "-z", "--root"])
                .args(["--no-commit-id", "--name-only", "--no-renames"])
                .input(ids)
                .output()?;
            paths.extend(parse_paths(&output));
        }
        // The user can have replaced a deleted file by a folder.
        let deleted = self.paths([
            "diff-files",
            "--name-only",
            "--diff-filter=D",
            "-z",
            "--ignore-submodules=all",
        ])?;
        let is_outside = |path: &Path| !path.ancestors().any(|folder| submodules.contains(folder));
        paths.retain(|path| is_outside(path));
        let mut untracked = BTreeSet::new();
        for path in paths.iter().chain(&deleted) {
            untracked.extend(files_in_place_of(self.root(), path)?);
        }
        untracked.retain(|file| !tracked.contains(file) && is_trackable(file) && is_outside(file));
        Ok(WrittenFiles {
            paths,
            untracked: untracked.into_iter().collect(),
        })
    }

    /// Lists the files of a commit. The list is empty for an unknown name, because
    /// Git explains the error when the operation runs.
    pub(crate) fn paths_if_exists(&self, name: &str) -> Result<BTreeSet<PathBuf>, Error> {
        match self.paths_in_tree(name) {
            Err(Error::Command { .. }) => Ok(BTreeSet::new()),
            result => result,
        }
    }

    /// Lists the untracked files that Git does not ignore. A repository in a
    /// folder has a slash at the end.
    pub(crate) fn untracked_files(&self) -> Result<Vec<u8>, Error> {
        self.call(["ls-files", "--others", "--exclude-standard", "-z"])
            .output()
    }

    /// Returns the message that Git would write for the short name of a branch or a
    /// tag. The result is `None` for other revisions.
    ///
    /// Git would copy the full name into the message.
    fn merge_message(&self, source: &str) -> Result<Option<String>, Error> {
        let kinds = [
            ("refs/heads/", "branch"),
            ("refs/remotes/", "remote-tracking branch"),
            ("refs/tags/", "tag"),
        ];
        let kind = kinds.iter().find(|(folder, _)| source.starts_with(folder));
        let (Some((_, kind)), true) = (kind, self.exists(source)?) else {
            return Ok(None);
        };
        let id = self.resolve(source)?;
        // The setting `merge.log` adds a list of commits during the merge itself.
        let message = self
            .call(["fmt-merge-msg", "--no-log"])
            .input(format!("{id}\t\t{kind} '{}' of .\n", short_name(source)))
            .text()?;
        Ok(Some(message))
    }

    /// Lists the commits that a rebase applies again. A file can exist in one of
    /// them, but not in the last one. The list is empty for an unknown name.
    fn commits_in_rebase(&self, onto: &str) -> Result<Vec<Oid>, Error> {
        let call = self.call(["rev-list", "--no-merges", "--end-of-options"]);
        let call = call.args([format!("{onto}..HEAD")]);
        let command = call.display();
        match call.text() {
            Ok(ids) => ids
                .lines()
                .map(|id| id.parse().ok())
                .collect::<Option<_>>()
                .ok_or(Error::UnknownOutput { command }),
            Err(Error::Command { .. }) => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    /// Lists the branches that a rebase moves together with the current branch.
    fn branches_in_rebase(&self) -> Result<Vec<String>, Error> {
        let moves_branches = self
            .call(["config", "--type=bool", "rebase.updateRefs"])
            .text_if_found()?;
        if moves_branches.as_deref() != Some("true") {
            return Ok(Vec::new());
        }
        let names = self
            .call(["for-each-ref", "--format=%(refname)", "--merged=HEAD"])
            .args(["refs/heads"])
            .text()?;
        Ok(names.lines().map(str::to_owned).collect())
    }

    /// Describes how untracked files disappear, and how the other files return to
    /// the version in the index.
    fn plan_discard(&self, paths: &[PathBuf]) -> Result<Plan, Error> {
        let selection: BTreeSet<&Path> = paths.iter().map(PathBuf::as_path).collect();
        let is_selected = |path: &Path| path.ancestors().any(|folder| selection.contains(folder));

        let mut untracked = Vec::new();
        let output = self.untracked_files()?;
        for path in parse_paths(&output) {
            if !is_selected(&path) {
                continue;
            }
            if path.as_os_str().as_encoded_bytes().ends_with(b"/") {
                return Err(Error::NotPossible(format!(
                    "{} is a repository of its own, so the undo could not restore it",
                    path.display()
                )));
            }
            untracked.push(path);
        }

        let unmerged = conflicts(&self.unmerged_entries()?);
        if let Some(path) = unmerged.keys().find(|path| is_selected(path)) {
            return Err(Error::NotPossible(format!(
                "{} has a conflict. Resolve it first",
                path.display()
            )));
        }
        let mut changes = parse_changes(self.call(["diff-files", "-z", "--raw", "--no-renames"]))?;
        changes.retain(|path, _| is_selected(path));
        if let Some((path, _)) = changes
            .iter()
            .find(|(_, (before, _))| before.as_ref().is_some_and(Entry::is_submodule))
        {
            return Err(Error::NotPossible(format!(
                "{} is a submodule. Discard the changes in the submodule itself",
                path.display()
            )));
        }
        let tracked: Vec<PathBuf> = changes.into_keys().collect();

        let files: BTreeSet<PathBuf> = untracked.iter().chain(&tracked).cloned().collect();
        for path in &files {
            if let Some(repository) = repository_around(self.root(), path)? {
                return Err(Error::NotPossible(format!(
                    "{} is a repository of its own, so the undo could not restore {}",
                    repository.display(),
                    path.display()
                )));
            }
        }
        for path in &tracked {
            // Git would delete the other files without a question.
            let others = files_in_place_of(self.root(), path)?;
            if let Some(other) = others.iter().find(|other| !files.contains(*other)) {
                return Err(Error::NotPossible(format!(
                    "{} is in the place of {}. Move or delete it first",
                    other.display(),
                    path.display()
                )));
            }
        }

        // An untracked file can be in the place of a tracked file.
        let mut invocations: Vec<_> = split_paths(untracked)
            .into_iter()
            .map(|paths| {
                Invocation::for_paths(["clean", "--force", "--quiet"], paths).with_path_arguments()
            })
            .collect();
        if !tracked.is_empty() {
            invocations.push(Invocation::for_paths(["restore", "--worktree"], tracked));
        }
        Ok(Plan::recorded(invocations, FileFootprint::Paths(files)))
    }

    fn plan_lines(
        &self,
        target: PatchTarget,
        path: &Path,
        lines: &LineSelection,
        fingerprint: Fingerprint,
    ) -> Result<Plan, Error> {
        let patch = self.partial_patch(target, path, lines, fingerprint)?;
        let patch = patch.ok_or_else(|| {
            Error::NotPossible("The selection contains no changed line".to_owned())
        })?;
        let options: &[&str] = match target {
            PatchTarget::Stage => &["--cached"],
            PatchTarget::Unstage => &["--cached", "--reverse"],
            PatchTarget::Discard => &["--reverse"],
        };
        // The setting `apply.whitespace` could change the lines.
        let arguments = ["apply", "--whitespace=nowarn"].iter().chain(options);
        let invocations = vec![Invocation::new(arguments).input(patch)];
        Ok(if target == PatchTarget::Discard {
            let paths = BTreeSet::from([path.to_owned()]);
            Plan::recorded(invocations, FileFootprint::Paths(paths))
        } else {
            Plan::unrecorded(invocations)
        })
    }

    /// Describes how Git checks out a branch, or how it creates a local branch for
    /// a branch of a remote.
    fn plan_switch(&self, name: &str) -> Result<Plan, Error> {
        let short = short_name(name);
        let is_remote = name.starts_with("refs/remotes/");
        let mut target = branch_ref(short);
        let mut branch = short.to_owned();
        // In contrast to the other commands, this one accepts only a short name. It
        // never means a tag.
        let mut arguments = vec!["switch", KEEP_SUBMODULES, short];
        let mut local = String::new();
        let remote = format!("refs/remotes/{short}");
        if is_remote || !self.exists(&target)? && self.exists(&remote)? {
            local.push_str(&self.name_without_remote(short)?);
            // A local branch with the same name can have other commits. The user
            // decides later whether to combine them.
            if self.exists(&branch_ref(&local))? {
                arguments = vec!["switch", KEEP_SUBMODULES, &local];
                target = branch_ref(&local);
            } else {
                arguments = vec!["switch", KEEP_SUBMODULES, "--create", &local];
                arguments.extend(["--track", &remote]);
                target.clone_from(&remote);
            }
            branch.clone_from(&local);
        }
        let files = self.written_files(&[&target], &[])?;
        let invocations = vec![Invocation::new(arguments)];
        Ok(Plan::recorded(invocations, FileFootprint::Checkout)
            .with_refs([branch_ref(&branch)])
            .with_files(files))
    }

    /// Returns whether a branch, a tag, or a stash with the given full name exists.
    pub(crate) fn exists(&self, name: &str) -> Result<bool, Error> {
        let answer = self
            .call(["show-ref", "--verify", "--quiet", name])
            .text_if_found()?;
        Ok(answer.is_some())
    }

    /// Removes the remote from a name such as `origin/main`. The name of a remote
    /// can contain a slash.
    fn name_without_remote(&self, name: &str) -> Result<String, Error> {
        let remotes = self.call(["remote"]).text()?;
        Ok(remotes
            .lines()
            .filter_map(|remote| name.strip_prefix(remote)?.strip_prefix('/'))
            .min_by_key(|branch| branch.len())
            .unwrap_or(name)
            .to_owned())
    }

    /// Describes how an interrupted operation continues or ends.
    fn next_step(
        &self,
        operation: &Operation,
        interruption: Option<&Interruption>,
    ) -> Result<Invocation, Error> {
        let kind = interruption.map(|interruption| interruption.kind);
        // Git cannot abort an operation with missing files. The other option moves
        // the changes that Git put aside to a stash.
        let is_usable = interruption.is_none_or(|interruption| interruption.is_usable);
        let arguments = match (operation, kind) {
            (Operation::Skip { .. }, None) if self.is_bisecting() => ["bisect", "skip"],
            (Operation::Abort { .. }, None) if self.is_bisecting() => ["bisect", "reset"],
            (_, None) => {
                return Err(Error::NotPossible(
                    "No interrupted operation waits for you".to_owned(),
                ));
            }
            (Operation::Skip { .. }, Some(InterruptionKind::Merge)) => {
                return Err(Error::NotPossible(
                    "A merge has no single commits to skip. Continue or abort it".to_owned(),
                ));
            }
            (Operation::Skip { .. }, Some(kind)) => [kind.command(), "--skip"],
            (Operation::Abort { .. }, Some(kind)) if !is_usable => [kind.command(), "--quit"],
            (Operation::Abort { .. }, Some(kind)) => [kind.command(), "--abort"],
            (_, Some(kind)) => [kind.command(), "--continue"],
        };
        let options = match (operation, kind) {
            (Operation::Continue { .. }, _) | (_, Some(InterruptionKind::Rebase)) => &[],
            _ => KEEP_SUBMODULES_IN_STEPS,
        };
        Ok(Invocation::new(options.iter().copied().chain(arguments)))
    }

    /// Returns whether a rebase waits at the empty commit that Git creates for a rebase
    /// of the first commit.
    ///
    /// Git replaces the empty commit if the first step has no conflict. After a conflict,
    /// Git adds the resolved commit to the empty one, which would stay in the branch.
    fn is_at_empty_start(&self) -> Result<bool, Error> {
        let start = read_if_exists(&self.git_folder().join("rebase-merge/squash-onto"))?;
        let Some(start) = start else {
            return Ok(false);
        };
        let head = self.head()?.commit().map(|head| head.to_string());
        Ok(head.is_some_and(|head| head.as_bytes() == start.trim_ascii()))
    }

    /// Describes how the first resolved commit replaces the empty commit of the rebase.
    fn first_commit_of_rebase(&self) -> Result<Option<Invocation>, Error> {
        // Git explains the conflicts that remain, and creates no commit without a change.
        let is_ready = self.is_at_empty_start()?
            && self.unmerged_entries()?.is_empty()
            && self.exists(STOPPED_COMMIT)?
            && self
                .call(["diff", "--cached", "--quiet", "--no-ext-diff"])
                .text_if_found()?
                .is_none();
        // `git rebase --continue` runs no hooks for the commit either.
        Ok(is_ready.then(|| {
            Invocation::new(["commit", "--amend", "--no-verify"])
                .argument(format!("--reuse-message={STOPPED_COMMIT}"))
        }))
    }

    /// Describes how files get the selected version.
    fn resolutions(&self, paths: &[PathBuf], side: Side) -> Result<Vec<Invocation>, Error> {
        let conflicts = conflicts(&self.unmerged_entries()?);
        for path in paths {
            let entries = conflicts
                .get(path)
                .ok_or_else(|| Error::NotPossible(format!("{} has no conflict", path.display())))?;
            if side != Side::Edited && entries.iter().any(Entry::is_submodule) {
                return Err(Error::NotPossible(format!(
                    "{} is a submodule. Check out the correct commit in the submodule first",
                    path.display()
                )));
            }
        }
        let (option, stage) = match side {
            Side::Ours => ("--ours", OURS),
            Side::Theirs => ("--theirs", THEIRS),
            Side::Edited if paths.is_empty() => return Ok(Vec::new()),
            Side::Edited => {
                return Ok(vec![Invocation::for_paths(
                    ["add", "--all"],
                    paths.to_vec(),
                )]);
            }
        };
        // The selected side can have deleted the file.
        let (existing, deleted): (Vec<_>, Vec<_>) = paths
            .iter()
            .cloned()
            .partition(|path| conflicts[path].iter().any(|entry| entry.stage == stage));
        let mut invocations = Vec::new();
        if !existing.is_empty() {
            invocations.push(Invocation::for_paths(
                ["checkout", option],
                existing.clone(),
            ));
            invocations.push(Invocation::for_paths(["add"], existing));
        }
        if !deleted.is_empty() {
            let arguments = ["rm", "--force", "--quiet"];
            invocations.push(Invocation::for_paths(arguments, deleted));
        }
        Ok(invocations)
    }

    /// Writes the steps of a rebase, and returns the command that gives them to Git
    /// instead of an editor.
    fn write_rebase_steps(&self, steps: &[RebaseStep], is_root: bool) -> Result<String, Error> {
        let first = steps.iter().find(|step| step.action != RebaseAction::Drop);
        match first.map(|step| step.action) {
            Some(RebaseAction::Squash | RebaseAction::Fixup) => {
                return Err(Error::NotPossible(
                    "The first commit has no previous commit to combine with".to_owned(),
                ));
            }
            None if is_root => {
                return Err(Error::NotPossible(
                    "A branch needs at least one commit".to_owned(),
                ));
            }
            _ => {}
        }
        let mut lines = String::new();
        for step in steps {
            let message = step.message.as_deref().map(str::trim);
            let message = message.filter(|message| !message.is_empty());
            let (action, id) = match (step.action, message) {
                (RebaseAction::Drop, _) => ("drop", step.id),
                (RebaseAction::Pick, None) => ("pick", step.id),
                (RebaseAction::Squash, None) => ("squash", step.id),
                (RebaseAction::Fixup, None) => ("fixup", step.id),
                (RebaseAction::Edit, None) => ("edit", step.id),
                (RebaseAction::Pick, Some(message)) => ("pick", self.reword(step.id, message)?),
                (RebaseAction::Edit, Some(message)) => ("edit", self.reword(step.id, message)?),
                // The option uses only the message of this commit.
                (RebaseAction::Squash | RebaseAction::Fixup, Some(message)) => {
                    ("fixup -C", self.reword(step.id, message)?)
                }
            };
            lines += &format!("{action} {id}\n");
        }
        let file = self.data_folder()?.join("rebase-steps");
        fs::write(&file, lines)?;
        // Git adds the path of its own list as the last argument.
        let file = file.to_string_lossy().replace('\'', r"'\''");
        Ok(format!("cp '{file}'"))
    }

    /// Creates a copy of a commit with another message.
    ///
    /// The rebase uses the copy instead of the commit. A separate step that changes
    /// the message would change the wrong commit if the user skips this one.
    fn reword(&self, id: Oid, message: &str) -> Result<Oid, Error> {
        let call = self
            .call(["log", "-1", "--encoding=UTF-8", "--date=raw"])
            .args(["--format=%T%x00%P%x00%an%x00%ae%x00%ad"])
            .args([id.to_string()]);
        let command = call.display();
        let commit = call.text()?;
        let fields: Vec<&str> = commit.split('\0').collect();
        let [tree, parents, name, email, date] = fields[..] else {
            return Err(Error::UnknownOutput { command });
        };
        let signs = self
            .call(["config", "--type=bool", "commit.gpgSign"])
            .text_if_found()?;
        let call = self
            .call(["-c", "i18n.commitEncoding=UTF-8", "commit-tree", tree])
            .args(parents.split_whitespace().flat_map(|parent| ["-p", parent]))
            .args((signs.as_deref() == Some("true")).then_some("-S"))
            .env("GIT_AUTHOR_NAME", name)
            .env("GIT_AUTHOR_EMAIL", email)
            .env("GIT_AUTHOR_DATE", format!("@{date}"))
            .input(format!("{message}\n"));
        let command = call.display();
        call.text()?
            .parse()
            .map_err(|_| Error::UnknownOutput { command })
    }
}

/// Splits a list of paths, so each part fits into the arguments of a command.
fn split_paths(paths: Vec<PathBuf>) -> Vec<Vec<PathBuf>> {
    let mut parts: Vec<Vec<PathBuf>> = Vec::new();
    let mut length = 0;
    for path in paths {
        length += path.as_os_str().len() + 1;
        match parts.last_mut() {
            Some(part) if length <= MAX_PATHS_LENGTH => part.push(path),
            _ => {
                length = path.as_os_str().len() + 1;
                parts.push(vec![path]);
            }
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_lists_of_paths_have_parts() {
        let path = PathBuf::from("x".repeat(MAX_PATHS_LENGTH / 2 - 1));
        let parts = split_paths(vec![path; 5]);
        assert_eq!(parts.iter().map(Vec::len).collect::<Vec<_>>(), [2, 2, 1]);
        assert!(split_paths(Vec::new()).is_empty());
    }
}
