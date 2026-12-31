//! The working trees of a repository.

use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

use crate::{
    Commit, Error, Head, InProgress, Oid, Repository, Upstream,
    git::path_from_bytes,
    interruption::read_if_exists,
    refs::DefaultBranch,
    snapshot::{Entry, branch_ref, conflicts},
};

/// The files with the branch that a working tree returns to after a rebase or a bisection.
const PREVIOUS_BRANCHES: [&str; 3] = [
    "rebase-merge/head-name",
    "rebase-apply/head-name",
    "BISECT_START",
];
/// The first words of reflog entries for a new commit on the branch.
const COMMIT_ACTIONS: [&str; 4] = ["am", "cherry-pick", "commit", "revert"];
/// The reflog entry of `git cherry-pick --ff` that made no commit.
const PICK_WITHOUT_COMMIT: &str = "cherry-pick: fast-forward";
/// The first words of reflog entries for a rebase.
const REBASE_ACTIONS: [&str; 2] = ["pull", "rebase"];
/// The part of reflog entries for a completed rebase.
const REBASE_END: &str = " (finish): ";
/// The part of reflog entries for a completed rebase before the hash of the new position.
const REBASE_POSITION: &str = " onto ";

/// A working tree of a repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
    /// The folder.
    pub path: PathBuf,
    /// The branch or the commit that is checked out.
    pub head: Head,
    /// Whether the folder contains the repository itself.
    pub is_main: bool,
    /// The reason why Git must not remove the working tree. The reason can be
    /// empty.
    pub lock: Option<String>,
    /// Whether the folder does not exist any more.
    pub is_missing: bool,
}

impl Worktree {
    /// Returns the commit that is checked out.
    pub(crate) fn tip(&self) -> Option<Oid> {
        // Git reports a hash of zeros while it creates a working tree.
        self.head.commit().filter(|id| !id.is_zero())
    }
}

/// A working tree with the state of its work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeOverview {
    /// The working tree.
    pub worktree: Worktree,
    /// The number of changed files.
    pub changes: usize,
    /// The number of files with a conflict.
    pub conflicts: usize,
    /// The operation that waits for the user.
    pub in_progress: Option<InProgress>,
    /// The branch on a remote that belongs to the current branch.
    pub upstream: Option<Upstream>,
    /// Whether the default branch contains the work of this branch.
    pub merged: Merged,
    /// Whether the branch has commits that nobody made on the default branch. A new
    /// branch has none, but its state is also [`Merged::Commits`]. After a
    /// fast-forward, only the latest entry in the reflog of the branch contains the
    /// answer. Without a reflog, the value is `false`.
    pub has_own_commits: bool,
    /// The first line of the message of the latest commit.
    pub subject: String,
    /// The time of the latest commit in seconds since 1970.
    pub committed_at: Option<i64>,
}

/// Whether the default branch contains the work of another branch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Merged {
    /// The branch is the default branch or has no commits, or the repository has
    /// no default branch.
    NotApplicable,
    /// The branch has changes that the default branch does not contain.
    No,
    /// The default branch contains all commits.
    Commits,
    /// The default branch contains all changes, but in other commits. A squash
    /// or a rebase leads to this state.
    Changes,
}

impl Repository {
    /// Returns the versions of each file with a conflict in this working tree: the common
    /// ancestor, "ours", and "theirs". A version is `None` if a side has no file. Another
    /// conflict in the same file has other versions.
    ///
    /// # Errors
    ///
    /// Returns an error if Git cannot read the index.
    pub fn conflict_versions(&self) -> Result<BTreeMap<PathBuf, [Option<Oid>; 3]>, Error> {
        let version = |entries: &[Entry], stage: u8| {
            let mut entries = entries.iter();
            entries.find(|entry| entry.stage == stage).map(|it| it.id)
        };
        let conflicts = conflicts(&self.unmerged_entries()?).into_iter();
        Ok(conflicts
            .map(|(path, entries)| (path, [1, 2, 3].map(|stage| version(&entries, stage))))
            .collect())
    }

    /// Lists the working trees. The main working tree is the first.
    ///
    /// # Errors
    ///
    /// Returns an error if Git cannot read the repository.
    pub fn worktrees(&self) -> Result<Vec<Worktree>, Error> {
        let call = self.call(["worktree", "list", "--porcelain", "-z"]);
        let command = call.display();
        let output = call.output()?;
        let mut worktrees = Vec::new();
        let mut fields = output.split(|byte| *byte == 0).peekable();
        // An empty field ends each working tree.
        while fields.peek().is_some_and(|field| !field.is_empty()) {
            let fields: Vec<&[u8]> = fields
                .by_ref()
                .take_while(|field| !field.is_empty())
                .collect();
            // A bare repository is in the list, but it has no files.
            if !fields.contains(&b"bare".as_slice()) {
                let worktree = self.parse_worktree(&fields);
                worktrees.push(worktree.ok_or_else(|| Error::UnknownOutput {
                    command: command.clone(),
                })?);
            }
        }
        Ok(worktrees)
    }

    /// Lists the branches that other working trees use, and their folders. The names are
    /// complete, such as `refs/heads/main`.
    ///
    /// `git switch` refuses the same branches. During a rebase or a bisection, a working tree
    /// has no current branch, but it returns to the previous one.
    pub(crate) fn branches_in_other_worktrees(&self) -> Result<BTreeMap<String, PathBuf>, Error> {
        let mut branches = BTreeMap::new();
        for worktree in self.worktrees()? {
            if is_same_folder(&worktree.path, self.root()) {
                continue;
            }
            let names = match worktree.head.branch() {
                Some(name) => vec![branch_ref(name)],
                None => match self.state_folder(&worktree)? {
                    Some(folder) => paused_branches(&folder)?,
                    None => Vec::new(),
                },
            };
            let path = &worktree.path;
            branches.extend(names.into_iter().map(|name| (name, path.clone())));
        }
        Ok(branches)
    }

    /// Returns the folder in which Git keeps the state of a working tree. The folder also
    /// exists for a missing working tree.
    fn state_folder(&self, worktree: &Worktree) -> io::Result<Option<PathBuf>> {
        if worktree.is_main {
            return Ok(Some(self.common_folder().to_owned()));
        }
        for entry in fs::read_dir(self.common_folder().join("worktrees"))? {
            let folder = entry?.path();
            let Some(link) = read_if_exists(&folder.join("gitdir"))? else {
                continue;
            };
            // The path of the link can be relative to the folder.
            let link = folder.join(path_from_bytes(link.trim_ascii_end()));
            if link
                .parent()
                .is_some_and(|path| is_same_folder(path, &worktree.path))
            {
                return Ok(Some(folder));
            }
        }
        Ok(None)
    }

    /// Reads the fields that `git worktree list --porcelain` prints for a working
    /// tree.
    fn parse_worktree(&self, fields: &[&[u8]]) -> Option<Worktree> {
        let mut path = None;
        let mut tip: Option<Oid> = None;
        let mut branch = None;
        let mut lock = None;
        for field in fields {
            let mut parts = field.splitn(2, |byte| *byte == b' ');
            let name = parts.next()?;
            let value = parts.next().unwrap_or_default();
            let text = String::from_utf8_lossy(value);
            match name {
                b"worktree" => path = Some(path_from_bytes(value)),
                b"HEAD" => tip = Some(text.parse().ok()?),
                b"branch" => {
                    let name = text.strip_prefix("refs/heads/").unwrap_or(&text);
                    branch = Some(name.to_owned());
                }
                b"locked" => lock = Some(text.into_owned()),
                _ => {}
            }
        }
        let mut path = path?;
        // Git finds the main working tree next to the repository. The repository
        // of a submodule is in another folder.
        let is_main = path == self.common_folder() || path.join(".git") == self.common_folder();
        if path == self.common_folder() && self.git_folder() == self.common_folder() {
            path = self.root().to_owned();
        }
        Some(Worktree {
            head: match branch {
                Some(name) => Head::Branch {
                    name,
                    tip: tip.filter(|id| !id.is_zero()),
                },
                None => Head::Detached(tip?),
            },
            is_main,
            lock,
            // Git does not report the state of a missing working tree with a lock.
            is_missing: !path.join(".git").exists(),
            path,
        })
    }

    /// Reads the state of the work in all working trees.
    ///
    /// # Errors
    ///
    /// Returns an error if Git cannot read the repository.
    pub fn worktree_overview(&self) -> Result<Vec<WorktreeOverview>, Error> {
        let worktrees = self.worktrees()?;
        let default = self.find_default_branch()?;
        let commits = self.tips(&worktrees)?;
        let read = |worktree: &Worktree| self.overview(worktree, default.as_ref(), &commits);

        // Each thread takes the next working tree when it is ready.
        let next = AtomicUsize::new(0);
        let read_some = || {
            let mut overviews = Vec::new();
            loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(worktree) = worktrees.get(index) else {
                    return overviews;
                };
                overviews.push((index, read(worktree)));
            }
        };
        let threads = thread::available_parallelism().map_or(1, usize::from);
        let mut overviews: Vec<_> = thread::scope(|scope| {
            let threads: Vec<_> = (0..threads.min(worktrees.len()))
                .map(|_| scope.spawn(read_some))
                .collect();
            threads
                .into_iter()
                .flat_map(|thread| thread.join().expect("the thread does not panic"))
                .collect()
        });
        overviews.sort_by_key(|(index, _)| *index);
        overviews
            .into_iter()
            .map(|(_, overview)| overview)
            .collect()
    }

    /// Reads the commits that are checked out.
    fn tips(&self, worktrees: &[Worktree]) -> Result<HashMap<Oid, Commit>, Error> {
        let mut commits = HashMap::new();
        let ids: Vec<String> = worktrees
            .iter()
            .filter_map(Worktree::tip)
            .map(|id| id.to_string())
            .collect();
        // Git reads the current commit if it gets no commits.
        if !ids.is_empty() {
            let arguments = std::iter::once("--no-walk".to_owned()).chain(ids);
            self.for_each_commit(arguments, "", |commit, _| {
                commits.insert(commit.id, commit);
                ControlFlow::Continue(())
            })?;
        }
        Ok(commits)
    }

    fn overview(
        &self,
        worktree: &Worktree,
        default: Option<&DefaultBranch>,
        commits: &HashMap<Oid, Commit>,
    ) -> Result<WorktreeOverview, Error> {
        let status = if worktree.is_missing {
            None
        } else {
            Some(Self::open(self.git(), &worktree.path)?.status()?)
        };
        let changes = status.as_ref().map_or(&[][..], |status| &status.changes);
        let commit = worktree.tip().and_then(|id| commits.get(&id));
        let merged = self.merged(worktree, default)?;
        Ok(WorktreeOverview {
            changes: changes.len(),
            conflicts: changes
                .iter()
                .filter(|change| change.conflict.is_some())
                .count(),
            merged,
            has_own_commits: match (merged, worktree.tip(), default) {
                (Merged::Commits, Some(tip), Some(default)) => {
                    !self.is_on_direct_line(tip, default.tip)?
                        || match worktree.head.branch() {
                            Some(branch) => self.has_commit_in_reflog(branch, tip)?,
                            None => false,
                        }
                }
                (Merged::No | Merged::Changes, ..) => true,
                _ => false,
            },
            subject: commit
                .map(|commit| commit.subject.clone())
                .unwrap_or_default(),
            committed_at: commit.map(|commit| commit.committed_at),
            worktree: worktree.clone(),
            in_progress: status
                .as_ref()
                .and_then(|status| status.in_progress.clone()),
            upstream: status.and_then(|status| status.upstream),
        })
    }

    /// Finds out whether the default branch contains the work of a working tree.
    fn merged(
        &self,
        worktree: &Worktree,
        default: Option<&DefaultBranch>,
    ) -> Result<Merged, Error> {
        let (Some(tip), Some(default)) = (worktree.tip(), default) else {
            return Ok(Merged::NotApplicable);
        };
        if worktree.head.branch() == Some(&default.local_name) {
            return Ok(Merged::NotApplicable);
        }
        let (tip, target) = (tip.to_string(), default.tip.to_string());
        let ancestor = self.call(["merge-base", "--is-ancestor", &tip, &target]);
        if ancestor.text_if_found()?.is_some() {
            return Ok(Merged::Commits);
        }
        // A merge without an effect means that the changes are already there. A
        // conflict leads to the answer "not found".
        let merge = self.call([
            "merge-tree",
            "--write-tree",
            "--allow-unrelated-histories",
            &target,
            &tip,
        ]);
        let tree = self.resolve(&format!("{target}^{{tree}}"))?;
        let is_same = merge.text_if_found()? == Some(tree.to_string());
        Ok(if is_same { Merged::Changes } else { Merged::No })
    }

    /// Returns whether the latest movement of the branch to `tip` made a commit.
    ///
    /// Other movements are no work: a new branch can follow the default branch, and the
    /// user can start the next work in the same folder. The answer is `false` without a
    /// reflog, and also for an unknown movement.
    fn has_commit_in_reflog(&self, branch: &str, tip: Oid) -> Result<bool, Error> {
        let latest = self
            .call(["log", "--walk-reflogs", "--max-count=1", "--format=%H %gs"])
            .args([&format!("refs/heads/{branch}"), "--"])
            .text()?;
        let Some((id, text)) = latest.trim_end().split_once(' ') else {
            return Ok(false);
        };
        let action = text.split([' ', ':']).next().unwrap_or_default();
        // A rebase without a commit moves the branch only to the new position.
        let has_rebased_commits = || {
            let position = text
                .split_once(REBASE_END)
                .and_then(|(_, names)| names.rsplit_once(REBASE_POSITION));
            position.is_some_and(|(_, position)| position != id)
        };
        let is_commit = (COMMIT_ACTIONS.contains(&action) && text != PICK_WITHOUT_COMMIT)
            || (REBASE_ACTIONS.contains(&action) && has_rebased_commits());
        Ok(is_commit && id == tip.to_string())
    }

    /// Returns whether the first parents of `tip` lead to its ancestor `id`.
    fn is_on_direct_line(&self, id: Oid, tip: Oid) -> Result<bool, Error> {
        if id == tip {
            return Ok(true);
        }
        let range = format!("{id}..{tip}");
        let commits = self
            .call(["rev-list", "--first-parent", "--parents", &range])
            .text()?;
        // The hash of the oldest commit comes before the hashes of its parents.
        let parent = commits
            .lines()
            .last()
            .and_then(|commit| commit.split(' ').nth(1));
        Ok(parent == Some(id.to_string().as_str()))
    }
}

/// Returns whether two paths lead to the same folder. A missing folder has only one path.
fn is_same_folder(first: &Path, second: &Path) -> bool {
    first == second
        || first
            .canonicalize()
            .is_ok_and(|first| second.canonicalize().is_ok_and(|second| first == second))
}

/// Reads the branches that a working tree returns to. `folder` contains the state of the
/// working tree. Git writes the full name for a rebase, and the short name for a bisection.
/// A text without a branch, such as `detached HEAD`, is the name of no existing branch.
fn paused_branches(folder: &Path) -> io::Result<Vec<String>> {
    let mut branches = Vec::new();
    for file in PREVIOUS_BRANCHES {
        if let Some(name) = read_if_exists(&folder.join(file))? {
            let name = String::from_utf8_lossy(&name);
            let name = name.trim();
            branches.push(branch_ref(name.strip_prefix("refs/heads/").unwrap_or(name)));
        }
    }
    Ok(branches)
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use super::*;
    use crate::testing::{COMMIT_INTERVAL, FIRST_COMMIT_TIME, TestRepository};
    use crate::{Control, MergeMode, Operation};

    /// Adds a working tree next to the repository.
    fn add(test: &TestRepository, name: &str, arguments: &[&str]) -> PathBuf {
        let path = test.beside(name);
        let text = path.to_string_lossy();
        test.git(&[&["worktree", "add"], arguments, &[&text]].concat());
        path
    }

    fn commit_in(test: &TestRepository, folder: &Path, file: &str, message: &str) {
        fs::write(folder.join(file), format!("{file}\n")).unwrap();
        test.git_in(folder, &["add", "--all"]);
        test.git_in(folder, &["commit", "--message", message]);
    }

    fn merged(test: &TestRepository) -> Vec<Merged> {
        let overviews = test.repository().worktree_overview().unwrap();
        overviews.iter().map(|overview| overview.merged).collect()
    }

    #[test]
    fn lists_the_working_trees() {
        let test = TestRepository::new();
        let start = test.commit("Start");
        let tip = Some(start);
        let locked = add(&test, "1 locked\n日本", &["--detach"]);
        let text = locked.to_string_lossy();
        test.git(&["worktree", "lock", &text, "--reason", "On a\ndisk"]);
        let missing = add(&test, "2 missing", &["-b", "feature/missing"]);
        test.git(&["worktree", "lock", &missing.to_string_lossy()]);
        fs::rename(&missing, test.beside("moved")).unwrap();
        let empty = add(&test, "3 empty", &["--orphan", "-b", "empty"]);
        let branch = |name: &str, tip| Head::Branch {
            name: name.to_owned(),
            tip,
        };
        let worktree = |path: &PathBuf, head| Worktree {
            path: path.clone(),
            head,
            is_main: false,
            lock: None,
            is_missing: false,
        };
        let expected = [
            Worktree {
                is_main: true,
                ..worktree(&test.repository().root().to_owned(), branch("main", tip))
            },
            Worktree {
                lock: Some("On a\ndisk".to_owned()),
                ..worktree(&locked, Head::Detached(start))
            },
            Worktree {
                lock: Some(String::new()),
                is_missing: true,
                ..worktree(&missing, branch("feature/missing", tip))
            },
            worktree(&empty, branch("empty", None)),
        ];
        assert_eq!(test.repository().worktrees().unwrap(), expected);
        // Another working tree has the same list.
        let linked = Repository::open(test.repository().git(), &empty).unwrap();
        assert_eq!(linked.worktrees().unwrap(), expected);
    }

    #[test]
    fn a_bare_repository_is_not_a_working_tree() {
        let test = TestRepository::new();
        test.commit("Start");
        let origin = test.add_origin();
        test.git(&["push", "origin", "main"]);
        let path = test.beside("linked");
        test.git_in(&origin, &["worktree", "add", &path.to_string_lossy()]);
        let linked = Repository::open(test.repository().git(), &path).unwrap();
        let worktrees = linked.worktrees().unwrap();
        assert_eq!(worktrees.len(), 1);
        assert_eq!(worktrees[0].path, path);
        assert!(!worktrees[0].is_main);
    }

    #[test]
    fn a_submodule_has_its_own_folder() {
        let test = TestRepository::new();
        test.commit("Start");
        let source = test.repository().root().to_string_lossy().into_owned();
        test.git(&["submodule", "add", &source, "module"]);
        let folder = test.repository().root().join("module");
        let module = Repository::open(test.repository().git(), &folder).unwrap();
        let worktrees = module.worktrees().unwrap();
        assert_eq!(worktrees[0].path, folder);
        assert!(worktrees[0].is_main);
        assert!(!worktrees[0].is_missing);
        let refs = module.refs().unwrap();
        assert_eq!(refs.branches[0].worktree, Some(folder));
    }

    #[test]
    fn the_overview_describes_the_work() {
        let test = TestRepository::new();
        test.commit_file("file", "start\n", "Start");
        test.add_origin();
        test.git(&["push", "--set-upstream", "origin", "main"]);
        let topic = add(&test, "topic", &["-b", "topic"]);
        test.commit_file("file", "main\n", "Main");
        fs::write(topic.join("file"), "topic\n").unwrap();
        test.git_in(&topic, &["commit", "--all", "--message", "Topic"]);
        let merge = test.repository().git().call(&topic, ["merge", "main"]);
        assert!(merge.run(&Default::default()).is_err());
        fs::write(topic.join("new"), "").unwrap();
        let missing = add(&test, "without folder", &["-b", "missing"]);
        fs::rename(&missing, test.beside("moved")).unwrap();

        let overviews = test.repository().worktree_overview().unwrap();
        let [main, topic, missing] = &overviews[..] else {
            panic!("{overviews:?}");
        };
        assert_eq!(main.changes, 0);
        assert_eq!(main.subject, "Main");
        assert_eq!(main.committed_at, Some(FIRST_COMMIT_TIME + COMMIT_INTERVAL));
        assert_eq!(main.upstream.as_ref().unwrap().ahead, 1);
        assert_eq!(main.merged, Merged::NotApplicable);

        assert_eq!((topic.changes, topic.conflicts), (2, 1));
        assert_eq!(topic.in_progress, Some(InProgress::Merge));
        assert_eq!(topic.upstream, None);
        assert_eq!(topic.merged, Merged::No);

        assert!(missing.worktree.is_missing);
        assert_eq!(missing.changes, 0);
        assert_eq!(missing.subject, "Main");
    }

    #[test]
    fn finds_the_work_in_the_default_branch() {
        let test = TestRepository::new();
        test.commit_file("file", "1\n", "Start");
        let squashed = add(&test, "1 squashed", &["-b", "squashed"]);
        commit_in(&test, &squashed, "a", "First half");
        commit_in(&test, &squashed, "b", "Second half");
        let merged_folder = add(&test, "2 merged", &["-b", "merged"]);
        commit_in(&test, &merged_folder, "c", "Merged");
        let open = add(&test, "3 open", &["-b", "open"]);
        commit_in(&test, &open, "d", "Open");
        let empty = add(&test, "4 empty", &["--orphan", "-b", "empty"]);
        assert_eq!(
            merged(&test),
            [
                Merged::NotApplicable,
                Merged::No,
                Merged::No,
                Merged::No,
                Merged::NotApplicable,
            ]
        );
        test.git(&["merge", "--squash", "squashed"]);
        test.commit("Squash");
        test.git(&["merge", "merged"]);
        test.commit_file("e", "", "Later work");
        // A history without a common commit is not an error.
        commit_in(&test, &empty, "f", "Independent");
        assert_eq!(
            merged(&test),
            [
                Merged::NotApplicable,
                Merged::Changes,
                Merged::Commits,
                Merged::No,
                Merged::No,
            ]
        );
    }

    #[test]
    fn a_new_branch_has_no_commits_of_its_own() {
        let test = TestRepository::new();
        test.commit("Start");
        add(&test, "1 old", &["-b", "old"]);
        let merged = add(&test, "2 merged", &["-b", "merged"]);
        commit_in(&test, &merged, "a", "Work");
        test.commit("Later work");
        test.git(&["merge", "--no-ff", "merged"]);
        test.commit("Latest work");
        add(&test, "3 new", &["-b", "new"]);
        let open = add(&test, "4 open", &["-b", "open"]);
        commit_in(&test, &open, "b", "Work");
        let overviews = test.repository().worktree_overview().unwrap();
        let states: Vec<_> = overviews
            .iter()
            .map(|overview| (overview.merged, overview.has_own_commits))
            .collect();
        assert_eq!(
            states,
            [
                (Merged::NotApplicable, false),
                (Merged::Commits, false),
                (Merged::Commits, true),
                (Merged::Commits, false),
                (Merged::No, true),
            ]
        );
    }

    /// Reads whether the branches of the added working trees have their own commits.
    fn own_commits(test: &TestRepository) -> Vec<bool> {
        let overviews = test.repository().worktree_overview().unwrap();
        let added = overviews.iter().skip(1);
        added
            .map(|overview| {
                assert_eq!(overview.merged, Merged::Commits);
                overview.has_own_commits
            })
            .collect()
    }

    /// Adds a working tree with a new branch that lacks the latest commit of `main`.
    fn add_behind(test: &TestRepository, name: &str) -> PathBuf {
        let path = test.beside(name);
        let text = path.to_string_lossy();
        test.git(&["worktree", "add", "-b", name, &text, "main~1"]);
        path
    }

    #[test]
    fn the_reflog_shows_the_work_that_a_fast_forward_merged() {
        let test = TestRepository::new();
        test.commit("Start");
        let merged = add(&test, "1 merged", &["-b", "merged"]);
        commit_in(&test, &merged, "a", "Work");
        test.git(&["merge", "--ff-only", "merged"]);
        assert_eq!(own_commits(&test), [true]);
        test.commit("Later work");
        assert_eq!(own_commits(&test), [true]);

        // Neither a new branch nor its update contains work.
        let updated = add_behind(&test, "updated");
        test.git_in(&updated, &["merge", "--ff-only", "main"]);
        let moved = add_behind(&test, "moved");
        test.git_in(&moved, &["rebase", "main"]);
        test.git_in(&moved, &["reset", "--hard", "main~1"]);
        // The branch lost its commit again.
        let reverted = add(&test, "reverted", &["-b", "reverted"]);
        commit_in(&test, &reverted, "b", "Mistake");
        test.git_in(&reverted, &["reset", "--hard", "main"]);
        assert_eq!(own_commits(&test), [true, false, false, false]);

        // A rebase replaces the commits before the fast-forward.
        let rebased = add_behind(&test, "rebased");
        commit_in(&test, &rebased, "c", "Other work");
        test.git_in(&rebased, &["rebase", "main"]);
        test.git(&["merge", "--ff-only", "rebased"]);
        // Git sorts the working trees: merged, moved, rebased, reverted, updated.
        assert_eq!(own_commits(&test), [true, false, true, false, false]);
    }

    #[test]
    fn a_conflict_has_the_versions_of_its_file() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Add a");
        test.commit_file("b.txt", "one\n", "Add b");
        test.git(&["switch", "--create", "feature"]);
        test.commit_file("a.txt", "two\n", "Change a");
        test.commit_file("b.txt", "two\n", "Change b");
        test.git(&["switch", "main"]);
        test.commit_file("a.txt", "three\n", "Change a");
        test.git(&["rm", "b.txt"]);
        test.commit("Remove b");
        let repository = test.repository();
        assert!(repository.conflict_versions().unwrap().is_empty());
        let merge = Operation::Merge {
            source: "feature".to_owned(),
            mode: MergeMode::Automatic,
            head: repository.head().unwrap(),
        };
        repository
            .perform(&merge, &Control::default())
            .result
            .unwrap();
        let id = |name: &str| Some(test.git(&["rev-parse", name]).trim().parse().unwrap());
        let (base, theirs) = (id("feature~2:a.txt"), id("feature:a.txt"));
        assert_eq!(
            repository.conflict_versions().unwrap(),
            BTreeMap::from([
                ("a.txt".into(), [base, id("HEAD:a.txt"), theirs]),
                ("b.txt".into(), [base, None, theirs]),
            ])
        );
    }

    #[test]
    fn a_used_working_tree_starts_new_work() {
        let test = TestRepository::new();
        test.commit("Start");
        let next: [(&str, &[&str]); 6] = [
            ("fast-forward", &["merge", "--ff-only", "main"]),
            ("pull", &["pull", "--ff-only", ".", "main"]),
            ("rebased", &["rebase", "main"]),
            ("recreated", &["switch", "-C", "recreated", "main"]),
            ("reset", &["reset", "--hard", "main"]),
            ("taken", &["cherry-pick", "--ff", "main"]),
        ];
        let paths = next.map(|(name, _)| {
            let path = add(&test, name, &["-b", name]);
            commit_in(&test, &path, name, "Work");
            // The next branch starts from the merged work.
            test.git(&["merge", "--ff-only", name]);
            path
        });
        assert_eq!(own_commits(&test), [true; 6]);
        test.commit("Later work");
        assert_eq!(own_commits(&test), [true; 6]);
        for (path, (_, arguments)) in paths.iter().zip(next) {
            test.git_in(path, arguments);
        }
        assert_eq!(own_commits(&test), [false; 6]);

        // The next work is complete, too.
        commit_in(&test, &paths[4], "next", "Next work");
        test.git(&["merge", "--ff-only", "reset"]);
        assert_eq!(
            own_commits(&test),
            [false, false, false, false, true, false]
        );
    }

    #[test]
    fn each_way_to_make_a_commit_is_work() {
        let test = TestRepository::new();
        test.commit_file("a", "start\n", "Start");
        let path = add(&test, "topic", &["-b", "topic"]);
        let conflict = |arguments: &[&str]| {
            let call = test.repository().git().call(&path, arguments);
            assert!(call.run(&Default::default()).is_err(), "{arguments:?}");
            fs::write(path.join("a"), "resolved\n").unwrap();
            test.git_in(&path, &["add", "a"]);
        };
        let check = |name: &str| {
            test.git(&["merge", "--ff-only", "topic"]);
            assert_eq!(own_commits(&test), [true], "{name}");
            // The next step starts without work.
            test.commit(name);
            test.git_in(&path, &["reset", "--hard", "main"]);
            assert_eq!(own_commits(&test), [false], "{name}");
        };
        commit_in(&test, &path, "b", "Work");
        test.git_in(&path, &["commit", "--amend", "--message", "Better work"]);
        check("commit (amend)");
        test.git_in(&path, &["revert", "--no-edit", "main~1"]);
        check("revert");

        test.git(&["switch", "--create", "other"]);
        test.commit_file("a", "other\n", "Change the file");
        test.commit_file("c", "", "Add a file");
        test.commit_file("d", "text\n", "Add another file");
        let patch = test.beside("patch");
        fs::write(&patch, test.git(&["format-patch", "--stdout", "-1"])).unwrap();
        test.git(&["switch", "main"]);
        test.git_in(&path, &["cherry-pick", "other~1"]);
        check("cherry-pick");
        test.git_in(&path, &["am", &patch.to_string_lossy()]);
        check("am");
        test.commit_file("a", "main\n", "Change the same line");
        test.git_in(&path, &["reset", "--hard", "main"]);
        conflict(&["merge", "other"]);
        test.git_in(&path, &["commit", "--no-edit"]);
        check("commit (merge)");

        for pulls in [false, true] {
            commit_in(&test, &path, &format!("pulls {pulls}"), "Work");
            test.commit("Other work");
            if pulls {
                test.git_in(&path, &["pull", "--rebase", ".", "main"]);
            } else {
                test.git_in(&path, &["rebase", "main"]);
            }
            check("rebase");
        }
    }

    #[test]
    fn without_a_reflog_the_work_is_unknown() {
        let test = TestRepository::new();
        test.commit("Start");
        test.git(&["config", "core.logAllRefUpdates", "false"]);
        let merged = add(&test, "1 merged", &["-b", "merged"]);
        commit_in(&test, &merged, "a", "Work");
        test.git(&["merge", "--ff-only", "merged"]);
        assert_eq!(own_commits(&test), [false]);
    }

    #[test]
    fn without_a_default_branch_no_work_is_merged() {
        let test = TestRepository::new();
        test.commit("Start");
        test.git(&["branch", "--move", "topic"]);
        assert_eq!(merged(&test), [Merged::NotApplicable]);
    }
}
