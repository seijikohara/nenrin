//! Branches, tags, and remotes.

use std::{cmp::Reverse, collections::HashMap, path::PathBuf};

use crate::{Error, Oid, Repository, git::path_from_bytes};

const BRANCHES: &str = "refs/heads/";
const REMOTE_BRANCHES: &str = "refs/remotes/";
const TAGS: &str = "refs/tags/";
/// The usual names of the branch that finished work goes to.
const COMMON_DEFAULTS: [&str; 4] = ["main", "master", "develop", "trunk"];
const REF_FIELD_COUNT: usize = 11;
/// The information about a reference. An asterisk means the target of a tag.
const REF_FIELDS: [&str; REF_FIELD_COUNT] = [
    "refname",
    "objecttype",
    "objectname",
    "committerdate:unix",
    "*objecttype",
    "*objectname",
    "*committerdate:unix",
    "contents:subject",
    "upstream",
    "upstream:track,nobracket",
    "worktreepath",
];

/// The branches and the tags of a repository.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Refs {
    /// The local branches in alphabetical order.
    pub branches: Vec<Branch>,
    /// The branches of the remotes, as of the last fetch, in alphabetical order.
    pub remote_branches: Vec<RemoteBranch>,
    /// The tags. The tag of the newest commit is the first.
    pub tags: Vec<Tag>,
}

/// A local branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    /// The name without `refs/heads/`.
    pub name: String,
    /// The latest commit.
    pub tip: Oid,
    /// The first line of the message of the latest commit.
    pub subject: String,
    /// The time of the latest commit in seconds since 1970.
    pub committed_at: i64,
    /// The branch on a remote that belongs to this branch.
    pub upstream: Option<Upstream>,
    /// The working tree that has checked out the branch.
    pub worktree: Option<PathBuf>,
}

/// The branch on a remote that belongs to a local branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upstream {
    /// The name with the remote, such as `origin/main`.
    pub name: String,
    /// The number of commits that only the local branch has.
    pub ahead: usize,
    /// The number of commits that only the remote branch has.
    pub behind: usize,
    /// Whether the remote branch does not exist any more.
    pub is_gone: bool,
}

/// A branch of a remote, as of the last fetch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteBranch {
    /// The name of the remote.
    pub remote: String,
    /// The name of the branch without the remote.
    pub name: String,
    /// The latest commit.
    pub tip: Oid,
    /// The time of the latest commit in seconds since 1970.
    pub committed_at: i64,
}

/// A tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    /// The name without `refs/tags/`.
    pub name: String,
    /// The commit with the tag.
    pub target: Oid,
    /// The time of the commit in seconds since 1970.
    pub committed_at: i64,
}

/// Another repository that this repository exchanges commits with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    /// The name, such as `origin`.
    pub name: String,
    /// The address for fetches.
    pub url: String,
}

/// The branch that finished work goes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DefaultBranch {
    /// The full name, such as `refs/remotes/origin/main`.
    pub full_name: String,
    /// The name of the local branch, such as `main`.
    pub local_name: String,
    /// The latest commit.
    pub tip: Oid,
}

impl Refs {
    /// Returns a revision with the full name of its branch or tag, such as
    /// `refs/heads/main~2` for `main~2`.
    ///
    /// Git prefers a tag to a branch with the same name. This function prefers a
    /// local branch, and then a remote branch. Other revisions, such as `HEAD` or a
    /// hash, stay the same.
    pub fn full_name(&self, revision: &str) -> String {
        // These characters cannot be a part of a name.
        let end = revision.find(['~', '^', ':']).into_iter();
        let end = end.chain(revision.find("@{")).min();
        let name = &revision[..end.unwrap_or(revision.len())];
        let folder = if self.branches.iter().any(|branch| branch.name == name) {
            BRANCHES
        } else if self.remote_branches.iter().any(|branch| {
            let branch_name = name.strip_prefix(&branch.remote);
            branch_name.and_then(|name| name.strip_prefix('/')) == Some(&branch.name)
        }) {
            REMOTE_BRANCHES
        } else if self.tags.iter().any(|tag| tag.name == name) {
            TAGS
        } else {
            return revision.to_owned();
        };
        format!("{folder}{revision}")
    }

    /// Returns the short form of a full name if [`Self::full_name`] leads back.
    /// Another branch or tag can have the same short name.
    pub fn unambiguous_name<'a>(&self, full_name: &'a str) -> &'a str {
        let name = short_name(full_name);
        if self.full_name(name) == full_name {
            name
        } else {
            full_name
        }
    }
}

impl Branch {
    /// Returns the name for Git, such as `refs/heads/main`. A tag can have the same
    /// short name.
    pub fn full_name(&self) -> String {
        format!("{BRANCHES}{}", self.name)
    }
}

impl RemoteBranch {
    /// Returns the name for Git, such as `refs/remotes/origin/main`.
    pub fn full_name(&self) -> String {
        format!("{REMOTE_BRANCHES}{}/{}", self.remote, self.name)
    }
}

impl Tag {
    /// Returns the name for Git, such as `refs/tags/v1`. A branch can have the same
    /// short name.
    pub fn full_name(&self) -> String {
        format!("{TAGS}{}", self.name)
    }
}

impl Repository {
    /// Reads the branches and the tags.
    ///
    /// # Errors
    ///
    /// Returns an error if Git cannot read the repository.
    pub fn refs(&self) -> Result<Refs, Error> {
        let remotes = self.remotes()?;
        let format: String = REF_FIELDS
            .iter()
            .map(|field| format!("%({field})%00"))
            .collect();
        let call = self.call(["for-each-ref", "--format", &format]).args([
            BRANCHES,
            REMOTE_BRANCHES,
            TAGS,
        ]);
        let command = call.display();
        let output = call.output()?;
        let fields: Vec<&[u8]> = output.split(|byte| *byte == 0).collect();
        let mut refs = Refs::default();
        for fields in fields.as_chunks::<REF_FIELD_COUNT>().0 {
            self.add_ref(&mut refs, fields, &remotes)
                .ok_or_else(|| Error::UnknownOutput {
                    command: command.clone(),
                })?;
        }
        refs.tags.sort_by_key(|tag| Reverse(tag.committed_at));
        Ok(refs)
    }

    /// Adds a reference with the information of [`REF_FIELDS`].
    fn add_ref(
        &self,
        refs: &mut Refs,
        fields: &[&[u8]; REF_FIELD_COUNT],
        remotes: &[Remote],
    ) -> Option<()> {
        let text = |index: usize| String::from_utf8_lossy(fields[index]);
        // Git ends each reference with a line break.
        let full_name = text(0);
        let full_name = full_name.trim_start_matches('\n');
        let time = |index: usize| text(index).parse().ok();
        if let Some(name) = full_name.strip_prefix(BRANCHES) {
            refs.branches.push(Branch {
                name: name.to_owned(),
                tip: text(2).parse().ok()?,
                subject: text(7).into_owned(),
                committed_at: time(3)?,
                upstream: parse_upstream(&text(8), &text(9)),
                worktree: self.checked_out_in(fields[10]),
            });
        } else if let Some(name) = full_name.strip_prefix(REMOTE_BRANCHES) {
            // A reference without a remote comes from another tool, such as
            // `git svn`.
            if let Some((remote, name)) = split_remote(name, remotes)
                && name != "HEAD"
            {
                refs.remote_branches.push(RemoteBranch {
                    remote: remote.to_owned(),
                    name: name.to_owned(),
                    tip: text(2).parse().ok()?,
                    committed_at: time(3)?,
                });
            }
        } else if let Some(name) = full_name.strip_prefix(TAGS) {
            // An annotated tag is an object that points to the commit.
            let target = [1, 4].into_iter().find(|index| fields[*index] == b"commit");
            if let Some(index) = target {
                refs.tags.push(Tag {
                    name: name.to_owned(),
                    target: text(index + 1).parse().ok()?,
                    committed_at: time(index + 2)?,
                });
            }
        }
        Some(())
    }

    /// Returns the folder of the working tree that Git reports for a branch.
    fn checked_out_in(&self, path: &[u8]) -> Option<PathBuf> {
        let path = path_from_bytes(path);
        if path.as_os_str().is_empty() {
            None
        } else if path != self.common_folder() {
            Some(path)
        } else {
            // Git reports the folder of the repository for a bare repository and
            // for the main working tree of a submodule.
            (self.git_folder() == self.common_folder()).then(|| self.root().to_owned())
        }
    }

    /// Reads the remotes in alphabetical order.
    ///
    /// # Errors
    ///
    /// Returns an error if Git cannot read the repository.
    pub fn remotes(&self) -> Result<Vec<Remote>, Error> {
        // The command also applies the abbreviations in the configuration.
        let output = self.call(["remote", "--verbose"]).text()?;
        Ok(output.lines().filter_map(parse_remote).collect())
    }

    /// Returns the full name of the branch that finished work goes to, such as
    /// `refs/remotes/origin/main`.
    ///
    /// The default branch of the remote `origin` or of the only remote has the
    /// highest priority. The next candidates are the branches of the remote and
    /// the local branches with a common name.
    ///
    /// # Errors
    ///
    /// Returns an error if Git cannot read the repository.
    pub fn default_branch(&self) -> Result<Option<String>, Error> {
        Ok(self.find_default_branch()?.map(|branch| branch.full_name))
    }

    pub(crate) fn find_default_branch(&self) -> Result<Option<DefaultBranch>, Error> {
        let remotes = self.remotes()?;
        let remote = match &remotes[..] {
            [only] => Some(only),
            all => all.iter().find(|remote| remote.name == "origin"),
        };
        let remote_folder = remote.map(|remote| format!("{REMOTE_BRANCHES}{}/", remote.name));
        // The folder of the references and the name in the folder.
        let candidates: Vec<(&str, &str)> = remote_folder
            .iter()
            .flat_map(|folder| {
                std::iter::once("HEAD")
                    .chain(COMMON_DEFAULTS)
                    .map(move |name| (folder.as_str(), name))
            })
            .chain(COMMON_DEFAULTS.map(|name| (BRANCHES, name)))
            .collect();
        let output = self
            .call([
                "for-each-ref",
                "--format=%(refname) %(objectname) %(symref)",
            ])
            .args(
                candidates
                    .iter()
                    .map(|(folder, name)| format!("{folder}{name}")),
            )
            .output()?;
        let output = String::from_utf8_lossy(&output);
        let existing: HashMap<&str, (&str, &str)> = output
            .lines()
            .filter_map(|line| {
                let mut words = line.splitn(3, ' ');
                Some((words.next()?, (words.next()?, words.next()?)))
            })
            .collect();
        Ok(candidates.iter().find_map(|(folder, name)| {
            let full_name = format!("{folder}{name}");
            let (tip, target) = *existing.get(full_name.as_str())?;
            let full_name = if target.is_empty() {
                &full_name
            } else {
                target
            };
            Some(DefaultBranch {
                full_name: full_name.to_owned(),
                local_name: full_name.strip_prefix(folder)?.to_owned(),
                tip: tip.parse().ok()?,
            })
        }))
    }
}

/// Returns the name of a branch or a tag for the user, such as `main` for
/// `refs/heads/main`. Other texts stay the same.
pub fn short_name(full_name: &str) -> &str {
    [BRANCHES, REMOTE_BRANCHES, TAGS]
        .iter()
        .find_map(|folder| full_name.strip_prefix(folder))
        .unwrap_or(full_name)
}

/// Splits `origin/main`. The name of a remote can contain a slash.
fn split_remote<'a>(name: &'a str, remotes: &[Remote]) -> Option<(&'a str, &'a str)> {
    let length = remotes
        .iter()
        .map(|remote| remote.name.as_str())
        .filter(|remote| {
            name.strip_prefix(remote)
                .is_some_and(|rest| rest.starts_with('/'))
        })
        .map(str::len)
        .max();
    match length {
        Some(length) => Some((&name[..length], &name[length + 1..])),
        // The branches of a removed remote can remain.
        None => name.split_once('/'),
    }
}

/// Reads the state of an upstream, such as `ahead 1, behind 2` or `gone`.
fn parse_upstream(full_name: &str, state: &str) -> Option<Upstream> {
    if full_name.is_empty() {
        return None;
    }
    let count = |label: &str| {
        state
            .split(", ")
            .find_map(|part| part.strip_prefix(label)?.trim().parse().ok())
            .unwrap_or(0)
    };
    Some(Upstream {
        name: short_name(full_name).to_owned(),
        ahead: count("ahead"),
        behind: count("behind"),
        is_gone: state == "gone",
    })
}

/// Reads a line such as `origin\thttps://example.com/name.git (fetch)`. The other
/// lines contain the addresses for pushes.
fn parse_remote(line: &str) -> Option<Remote> {
    let (name, rest) = line.split_once('\t')?;
    let (url, filter) = rest.rsplit_once(" (fetch)")?;
    // The filter of a partial clone can follow in brackets.
    (filter.is_empty() || filter.starts_with(" [")).then(|| Remote {
        name: name.to_owned(),
        url: url.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Control,
        testing::{COMMIT_INTERVAL, FIRST_COMMIT_TIME, TestRepository},
    };

    #[test]
    fn a_new_repository_has_no_references() {
        let test = TestRepository::new();
        assert_eq!(test.repository().refs().unwrap(), Refs::default());
        assert_eq!(test.repository().remotes().unwrap(), []);
        assert_eq!(test.repository().default_branch().unwrap(), None);
    }

    #[test]
    fn a_branch_knows_its_upstream_and_its_working_tree() {
        let test = TestRepository::new();
        let first = test.commit("Start");
        test.add_origin();
        test.git(&["push", "--set-upstream", "origin", "main"]);
        test.git(&["push", "origin", "main:gone"]);
        test.git(&["branch", "--track", "gone", "origin/gone"]);
        test.git(&["push", "origin", "--delete", "gone"]);
        test.git(&["branch", "--track", "local", "main"]);
        let second = test.commit("Continue\nin the same paragraph\n\nBody");
        let linked = test.beside("line\nbreak");
        test.git(&["worktree", "add", &linked.to_string_lossy(), "local"]);
        let upstream = |name: &str, ahead, behind, is_gone| {
            Some(Upstream {
                name: name.to_owned(),
                ahead,
                behind,
                is_gone,
            })
        };
        let branch = |name: &str, upstream, worktree| Branch {
            name: name.to_owned(),
            tip: first,
            subject: "Start".to_owned(),
            committed_at: FIRST_COMMIT_TIME,
            upstream,
            worktree,
        };
        assert_eq!(
            test.repository().refs().unwrap().branches,
            [
                branch("gone", upstream("origin/gone", 0, 0, true), None),
                branch("local", upstream("main", 0, 1, false), Some(linked)),
                Branch {
                    tip: second,
                    subject: "Continue in the same paragraph".to_owned(),
                    committed_at: FIRST_COMMIT_TIME + COMMIT_INTERVAL,
                    ..branch(
                        "main",
                        upstream("origin/main", 1, 0, false),
                        Some(test.repository().root().to_owned())
                    )
                },
            ]
        );
    }

    #[test]
    fn the_name_of_a_remote_can_contain_a_slash() {
        let test = TestRepository::new();
        test.commit("Start");
        for remote in ["team", "team/fork"] {
            // `git remote add` refuses the second name, but older versions do not.
            test.git(&["config", &format!("remote.{remote}.url"), "/missing"]);
        }
        for name in [
            "removed/topic",
            "team/feature/new",
            "team/fork/feature/new",
            "without-remote",
        ] {
            test.git(&["update-ref", &format!("refs/remotes/{name}"), "HEAD"]);
        }
        let head = "refs/remotes/team/fork/HEAD";
        test.git(&["symbolic-ref", head, "refs/remotes/team/fork/feature/new"]);
        let refs = test.repository().refs().unwrap();
        let names: Vec<_> = refs
            .remote_branches
            .iter()
            .map(|branch| (branch.remote.as_str(), branch.name.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("removed", "topic"),
                ("team", "feature/new"),
                ("team/fork", "feature/new"),
            ]
        );
    }

    #[test]
    fn the_tag_of_the_newest_commit_is_the_first() {
        let test = TestRepository::new();
        let first = test.commit_file("file", "", "Start");
        test.git(&["tag", "z-old"]);
        let second = test.commit("Continue");
        test.git(&["tag", "--annotate", "a-new", "--message", "Release"]);
        // The time of the tag itself is irrelevant.
        test.commit("Finish");
        test.git(&["tag", "--annotate", "b-old", "z-old", "--message", "Late"]);
        test.git(&["tag", "a-file", "HEAD:file"]);
        test.git(&["tag", "--annotate", "a-tree", "HEAD^{tree}", "-m", "Tree"]);
        let tag = |name: &str, target, committed_at| Tag {
            name: name.to_owned(),
            target,
            committed_at,
        };
        assert_eq!(
            test.repository().refs().unwrap().tags,
            [
                tag("a-new", second, FIRST_COMMIT_TIME + COMMIT_INTERVAL),
                tag("b-old", first, FIRST_COMMIT_TIME),
                tag("z-old", first, FIRST_COMMIT_TIME),
            ]
        );
    }

    #[test]
    fn a_bare_repository_has_not_checked_out_its_branch() {
        let test = TestRepository::new();
        test.commit("Start");
        let origin = test.add_origin();
        test.git(&["push", "origin", "main"]);
        let path = test.beside("linked");
        let arguments = ["worktree", "add", &path.to_string_lossy(), "-b", "topic"];
        test.git_in(&origin, &arguments);
        let linked = Repository::open(test.repository().git(), &path).unwrap();
        let folders: Vec<_> = linked
            .refs()
            .unwrap()
            .branches
            .into_iter()
            .map(|branch| branch.worktree)
            .collect();
        assert_eq!(folders, [None, Some(path)]);
    }

    #[test]
    fn a_remote_has_the_address_for_fetches() {
        let test = TestRepository::new();
        test.git(&["remote", "add", "work", "work:owner/name.git"]);
        test.git(&["remote", "set-url", "--push", "work", "/other"]);
        test.git(&["config", "url.https://github.com/.insteadOf", "work:"]);
        test.git(&["config", "remote.work.promisor", "true"]);
        test.git(&["config", "remote.work.partialCloneFilter", "blob:none"]);
        test.git(&["remote", "add", "a", "/a folder (fetch)"]);
        let remote = |name: &str, url: &str| Remote {
            name: name.to_owned(),
            url: url.to_owned(),
        };
        assert_eq!(
            test.repository().remotes().unwrap(),
            [
                remote("a", "/a folder (fetch)"),
                remote("work", "https://github.com/owner/name.git"),
            ]
        );
    }

    #[test]
    fn finds_the_default_branch() {
        let test = TestRepository::new();
        let repository = test.repository();
        let default = || repository.default_branch().unwrap();
        test.commit("Start");
        test.git(&["branch", "--move", "trunk"]);
        assert_eq!(default().as_deref(), Some("refs/heads/trunk"));
        test.git(&["branch", "main"]);
        assert_eq!(default().as_deref(), Some("refs/heads/main"));

        // A remote without branches does not hide the local branch.
        test.add_origin();
        assert_eq!(default().as_deref(), Some("refs/heads/main"));
        test.git(&[
            "push",
            "origin",
            "trunk",
            "trunk:release/1",
            "trunk:develop",
        ]);
        assert_eq!(default().as_deref(), Some("refs/remotes/origin/develop"));

        test.git(&["remote", "set-head", "origin", "release/1"]);
        assert_eq!(
            repository.find_default_branch().unwrap(),
            Some(DefaultBranch {
                full_name: "refs/remotes/origin/release/1".to_owned(),
                local_name: "release/1".to_owned(),
                tip: test.tip("trunk"),
            })
        );
        // The remote renamed its default branch.
        test.git(&["push", "origin", "--delete", "release/1"]);
        assert_eq!(default().as_deref(), Some("refs/remotes/origin/develop"));
    }

    #[test]
    fn a_short_name_can_mean_more_than_one_reference() {
        let test = TestRepository::new();
        test.commit("Start");
        test.add_origin();
        test.git(&["push", "origin", "main:main", "main:work"]);
        test.git(&["branch", "origin/work"]);
        test.git(&["tag", "main"]);
        test.git(&["tag", "v1"]);
        let refs = test.repository().refs().unwrap();
        for (name, full_name) in [
            ("main", "refs/heads/main"),
            ("main~2", "refs/heads/main~2"),
            ("main@{1}", "refs/heads/main@{1}"),
            ("origin/main^", "refs/remotes/origin/main^"),
            ("origin/work", "refs/heads/origin/work"),
            ("v1^{commit}", "refs/tags/v1^{commit}"),
            ("refs/tags/main", "refs/tags/main"),
            ("HEAD~1", "HEAD~1"),
            ("@{upstream}", "@{upstream}"),
            ("missing", "missing"),
            ("", ""),
        ] {
            assert_eq!(refs.full_name(name), full_name);
        }
        for (full_name, name) in [
            ("refs/heads/main", "main"),
            ("refs/remotes/origin/main", "origin/main"),
            ("refs/remotes/origin/work", "refs/remotes/origin/work"),
            ("refs/tags/main", "refs/tags/main"),
            ("refs/tags/v1", "v1"),
            ("HEAD", "HEAD"),
        ] {
            assert_eq!(refs.unambiguous_name(full_name), name);
        }
        assert_eq!(refs.branches[0].full_name(), "refs/heads/main");
        assert_eq!(
            refs.remote_branches[0].full_name(),
            "refs/remotes/origin/main"
        );
        assert_eq!(refs.tags[0].full_name(), "refs/tags/main");
    }

    #[test]
    fn the_only_remote_can_have_any_name() {
        let test = TestRepository::new();
        test.commit("Start");
        let source = test.repository().root().to_string_lossy().into_owned();
        let clone = Repository::clone_from(
            test.repository().git(),
            &source,
            &test.beside("clone"),
            &Control::default(),
        )
        .unwrap();
        test.git_in(clone.root(), &["remote", "rename", "origin", "my/fork"]);
        let default = clone.default_branch().unwrap();
        assert_eq!(default.as_deref(), Some("refs/remotes/my/fork/main"));
    }
}
