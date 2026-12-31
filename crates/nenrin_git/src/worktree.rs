//! The working trees of a repository.

use std::{
    collections::{HashMap, HashSet},
    ops::ControlFlow,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

use crate::{
    Commit, Error, Head, InProgress, Oid, Repository, Upstream, git::path_from_bytes,
    refs::DefaultBranch,
};

/// The first words of reflog entries for a new commit on the branch.
const COMMIT_ACTIONS: [&str; 4] = ["am", "cherry-pick", "commit", "revert"];
/// The part of reflog entries for a merge that is not a fast-forward.
const MERGE_COMMIT: &str = ": Merge made by ";
/// The part of reflog entries for a completed rebase, also of a pull.
const REBASE_END: &str = " (finish): ";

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
    /// fast-forward, only the reflog of the branch contains the answer. Without a
    /// reflog, the value is `false`.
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
                            Some(branch) => self.has_commits_in_reflog(branch, tip)?,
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

    /// Returns whether somebody made a commit on the branch that `tip` still contains.
    ///
    /// Other movements are no work: a new branch can also follow the default branch. The
    /// answer is `false` without a reflog.
    fn has_commits_in_reflog(&self, branch: &str, tip: Oid) -> Result<bool, Error> {
        let log = self
            .call(["log", "--walk-reflogs", "--format=%H %gs"])
            .args([&format!("refs/heads/{branch}"), "--"])
            .text()?;
        let mut commits = Vec::new();
        // The newest entry is the first.
        for entry in log.lines().rev() {
            let (id, text) = entry.split_once(' ').unwrap_or((entry, ""));
            let action = text.split([' ', ':']).next().unwrap_or_default();
            let creates = COMMIT_ACTIONS.contains(&action) || text.contains(MERGE_COMMIT);
            // A rebase copies the earlier commits.
            if creates || (!commits.is_empty() && text.contains(REBASE_END)) {
                commits.push(id);
            }
        }
        if commits.is_empty() {
            return Ok(false);
        }
        let ids: String = commits.iter().map(|id| format!("{id}\n")).collect();
        let lost = self
            .call(["rev-list", "--stdin"])
            .input(format!("{ids}^{tip}\n"))
            .text()?;
        let lost: HashSet<&str> = lost.lines().collect();
        Ok(commits.iter().any(|id| !lost.contains(id)))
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

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use super::*;
    use crate::testing::{COMMIT_INTERVAL, FIRST_COMMIT_TIME, TestRepository};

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
