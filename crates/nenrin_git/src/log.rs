//! The history of commits.

use std::{
    collections::HashSet,
    ffi::OsString,
    mem,
    ops::ControlFlow,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use crate::{Control, Error, Oid, Repository};

/// The number of commits in the first part of a history. They fill a window.
const FIRST_PART: usize = 100;
/// The number of commits in the other parts.
const PART: usize = 2_000;
/// The longest time that a found commit waits for others. A search can find few
/// commits in a long time.
const MAX_SEARCH_DELAY: Duration = Duration::from_millis(100);
/// The fields of [`Commit`]. A line break ends each field, because no field can
/// contain one. The names respect the file `.mailmap`, in the same way as blame.
const COMMIT_FORMAT: &str = "%H%n%P%n%at%n%ct%n%aN%n%aE%n%s%n";

/// The author or the committer of a commit.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Person {
    /// The name.
    pub name: String,
    /// The email address.
    pub email: String,
}

impl Person {
    /// Reads `Name <email> 1700000000 +0900`. The time is optional.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let (name, rest) = text.split_once('<')?;
        let (email, _) = rest.split_once('>')?;
        Some(Self {
            name: name.trim().to_owned(),
            email: email.to_owned(),
        })
    }
}

/// The part of a commit that a list shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    /// The hash.
    pub id: Oid,
    /// The previous commits. A merge has more than one.
    pub parents: Vec<Oid>,
    /// The author. Commits of the same author share the value.
    pub author: Arc<Person>,
    /// The time when the author wrote the change, in seconds since 1970.
    pub authored_at: i64,
    /// The time when the commit got its current form, in seconds since 1970.
    pub committed_at: i64,
    /// The first line of the message.
    pub subject: String,
}

/// Shares the values of equal persons.
#[derive(Debug, Default)]
pub(crate) struct People(HashSet<Arc<Person>>);

impl People {
    pub fn share(&mut self, person: Person) -> Arc<Person> {
        if let Some(known) = self.0.get(&person) {
            return known.clone();
        }
        let person = Arc::new(person);
        self.0.insert(person.clone());
        person
    }
}

/// The commits that a history contains.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogQuery {
    /// The branches at which the history starts.
    pub scope: Scope,
    /// The commits that remain.
    pub filter: Filter,
    /// The largest number of commits. `None` reads all commits.
    pub limit: Option<usize>,
}

/// The branches at which a history starts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    /// All branches, remote branches, tags, and the positions of all working
    /// trees.
    #[default]
    All,
    /// The commit that is checked out in this working tree.
    Head,
    /// A branch, a tag, or a commit.
    Name(String),
}

/// The commits that remain in a history.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    /// All commits.
    #[default]
    None,
    /// Commits whose message, author, or hash contains the text, regardless of
    /// upper case and lower case.
    Text(String),
    /// Commits that change a file. The history continues before a rename.
    Path(PathBuf),
    /// Commits that add or remove the text in a file.
    Content(String),
}

impl Repository {
    /// Reads commits, the newest first. A commit appears before its parents.
    ///
    /// The function calls `on_commits` with parts of the history, so a list can
    /// show the first commits immediately. It ends early if `on_commits` breaks.
    ///
    /// With a filter, the parents of a commit can be missing in the history.
    ///
    /// # Errors
    ///
    /// Returns an error if Git cannot read the repository. A repository without
    /// commits has an empty history.
    pub fn log(
        &self,
        query: &LogQuery,
        on_commits: &mut dyn FnMut(Vec<Commit>) -> ControlFlow<()>,
    ) -> Result<(), Error> {
        self.log_until_canceled(query, &Control::default(), on_commits)
    }

    /// Reads commits in the same way as [`Self::log`]. A search can find nothing
    /// for a long time. `control` ends it without a call of `on_commits`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Canceled`] after a cancellation, and the errors of
    /// [`Self::log`].
    pub fn log_until_canceled(
        &self,
        query: &LogQuery,
        control: &Control,
        on_commits: &mut dyn FnMut(Vec<Commit>) -> ControlFlow<()>,
    ) -> Result<(), Error> {
        let limit = query.limit.unwrap_or(usize::MAX);
        let start = self.start_of(&query.scope)?;
        if limit == 0 || start.is_empty() {
            return Ok(());
        }
        let mut arguments: Vec<OsString> = vec!["--date-order".into()];
        let mut paths = Vec::new();
        let mut text = None;
        match &query.filter {
            Filter::None => {}
            Filter::Text(filter) => text = Some(filter.to_lowercase()),
            // `--root` also examines the first commit.
            Filter::Path(path) => {
                arguments.extend(["--root".into(), "--follow".into()]);
                paths.push(path.into());
            }
            Filter::Content(text) if text.is_empty() => {}
            Filter::Content(text) => {
                arguments.extend(["--root".into(), format!("-S{text}").into()]);
            }
        }
        arguments.extend(start);
        arguments.push("--".into());
        arguments.extend(paths);

        let is_search = query.filter != Filter::None;
        let message_format = if text.is_some() { "%B" } else { "" };
        let mut part = Vec::new();
        let mut part_size = FIRST_PART;
        let mut count = 0;
        let mut reported_at = Instant::now();
        let result = self.read_commits(arguments, message_format, control, |commit, message| {
            if text
                .as_ref()
                .is_none_or(|text| contains(&commit, message, text))
            {
                part.push(commit);
                count += 1;
            }
            if count == limit {
                return ControlFlow::Break(());
            }
            let is_late = is_search && reported_at.elapsed() >= MAX_SEARCH_DELAY;
            if part.len() < part_size && (part.is_empty() || !is_late) {
                return ControlFlow::Continue(());
            }
            part_size = PART;
            let flow = on_commits(mem::take(&mut part));
            reported_at = Instant::now();
            flow
        });
        if !part.is_empty() {
            // The history ends here, so the answer has no effect.
            let _ = on_commits(part);
        }
        result
    }

    /// Lists the commits of `tip` that `base` does not contain, the newest first.
    ///
    /// Both arguments are names that Git understands, such as `HEAD` or
    /// `origin/main`.
    ///
    /// # Errors
    ///
    /// Returns an error if a name has no commit.
    pub fn commits_between(&self, base: &str, tip: &str) -> Result<Vec<Commit>, Error> {
        let resolve = |name: &str| self.resolve(&format!("{name}^{{commit}}"));
        let arguments = [resolve(tip)?.to_string(), format!("^{}", resolve(base)?)];
        let mut commits = Vec::new();
        self.for_each_commit(arguments, "", |commit, _| {
            commits.push(commit);
            ControlFlow::Continue(())
        })?;
        Ok(commits)
    }

    /// Returns the arguments that select the first commits of a history. The
    /// result is empty if there are no commits.
    fn start_of(&self, scope: &Scope) -> Result<Vec<OsString>, Error> {
        let start = match scope {
            Scope::All => {
                let heads = self.worktrees()?;
                let heads = heads.iter().filter_map(|worktree| worktree.tip());
                ["--branches", "--remotes", "--tags"]
                    .map(OsString::from)
                    .into_iter()
                    .chain(heads.map(|id| id.to_string().into()))
                    .collect()
            }
            Scope::Head => {
                let tip = self.head()?.commit();
                tip.map(|id| id.to_string().into()).into_iter().collect()
            }
            Scope::Name(name) => match self.resolve(&format!("{name}^{{commit}}")) {
                Ok(id) => vec![id.to_string().into()],
                Err(_) if self.is_empty()? => Vec::new(),
                Err(error) => return Err(error),
            },
        };
        Ok(start)
    }

    /// Returns whether no branch and no tag has a commit.
    fn is_empty(&self) -> Result<bool, Error> {
        let commit = self.call(["rev-list", "--all", "--max-count=1"]).text()?;
        Ok(commit.is_empty())
    }

    /// Reads the commits that `git log` selects with the given arguments.
    ///
    /// `format` describes more information. `on_commit` receives the information
    /// together with the commit.
    pub(crate) fn for_each_commit<I>(
        &self,
        arguments: I,
        format: &str,
        on_commit: impl FnMut(Commit, &[u8]) -> ControlFlow<()>,
    ) -> Result<(), Error>
    where
        I: IntoIterator,
        I::Item: Into<OsString>,
    {
        self.read_commits(arguments, format, &Control::default(), on_commit)
    }

    fn read_commits<I>(
        &self,
        arguments: I,
        format: &str,
        control: &Control,
        mut on_commit: impl FnMut(Commit, &[u8]) -> ControlFlow<()>,
    ) -> Result<(), Error>
    where
        I: IntoIterator,
        I::Item: Into<OsString>,
    {
        let call = self
            .call(["--literal-pathspecs", "log", "-z", "--encoding=UTF-8"])
            .args([format!("--format={COMMIT_FORMAT}{format}")])
            .args(arguments);
        let command = call.display();
        let mut people = People::default();
        let mut is_known_format = true;
        call.for_each_record(0, control, |record| {
            if let Some((commit, rest)) = parse_commit(record, &mut people) {
                on_commit(commit, rest)
            } else {
                is_known_format = false;
                ControlFlow::Break(())
            }
        })?;
        if is_known_format {
            Ok(())
        } else {
            Err(Error::UnknownOutput { command })
        }
    }
}

/// Reads a commit in [`COMMIT_FORMAT`]. Also returns the bytes after the commit.
fn parse_commit<'a>(record: &'a [u8], people: &mut People) -> Option<(Commit, &'a [u8])> {
    let mut rest = record;
    let mut field = || {
        let end = rest.iter().position(|byte| *byte == b'\n')?;
        let field = String::from_utf8_lossy(&rest[..end]);
        rest = &rest[end + 1..];
        Some(field)
    };
    let commit = Commit {
        id: field()?.parse().ok()?,
        parents: field()?
            .split_whitespace()
            .map(|id| id.parse().ok())
            .collect::<Option<_>>()?,
        // Git prints nothing if the time in the commit is damaged.
        authored_at: field()?.parse().unwrap_or_default(),
        committed_at: field()?.parse().unwrap_or_default(),
        author: people.share(Person {
            name: field()?.into_owned(),
            email: field()?.into_owned(),
        }),
        subject: field()?.into_owned(),
    };
    Some((commit, rest))
}

/// Returns whether a commit contains a text in lower case.
fn contains(commit: &Commit, message: &[u8], text: &str) -> bool {
    let message = String::from_utf8_lossy(message);
    // The subject joins the first lines of the message.
    [
        commit.subject.as_str(),
        &commit.author.name,
        &commit.author.email,
        &message,
    ]
    .iter()
    .any(|field| field.to_lowercase().contains(text))
        || commit.id.to_string().starts_with(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{COMMIT_INTERVAL, FIRST_COMMIT_TIME, TestRepository};

    fn parts(repository: &Repository, query: &LogQuery) -> Vec<Vec<Commit>> {
        let mut parts = Vec::new();
        repository
            .log(query, &mut |commits| {
                parts.push(commits);
                ControlFlow::Continue(())
            })
            .unwrap();
        parts
    }

    fn subjects(test: &TestRepository, scope: Scope, filter: Filter) -> Vec<String> {
        let query = LogQuery {
            scope,
            filter,
            limit: None,
        };
        let commits = parts(test.repository(), &query).concat();
        commits.into_iter().map(|commit| commit.subject).collect()
    }

    #[test]
    fn two_branches_differ_in_their_own_commits() {
        let test = TestRepository::new();
        test.commit("1");
        test.git(&["checkout", "-b", "topic"]);
        test.commit("2");
        test.commit("3");
        test.git(&["checkout", "main"]);
        test.commit("4");
        let subjects = |base: &str, tip: &str| -> Vec<String> {
            let commits = test.repository().commits_between(base, tip).unwrap();
            commits.into_iter().map(|commit| commit.subject).collect()
        };
        assert_eq!(subjects("main", "topic"), ["3", "2"]);
        assert_eq!(subjects("topic", "HEAD"), ["4"]);
        assert!(subjects("main", "main").is_empty());
        assert!(
            test.repository()
                .commits_between("missing", "main")
                .is_err()
        );
    }

    #[test]
    fn reads_the_commits() {
        let test = TestRepository::new();
        let first = test.commit("Start");
        let second = test.commit("Continue\nin the same paragraph\n\nBody");
        let commits = parts(test.repository(), &LogQuery::default()).concat();
        let author = Arc::new(Person {
            name: "Test Author".to_owned(),
            email: "author@example.com".to_owned(),
        });
        assert_eq!(
            commits,
            [
                Commit {
                    id: second,
                    parents: vec![first],
                    author: author.clone(),
                    authored_at: FIRST_COMMIT_TIME + COMMIT_INTERVAL,
                    committed_at: FIRST_COMMIT_TIME + COMMIT_INTERVAL,
                    subject: "Continue in the same paragraph".to_owned(),
                },
                Commit {
                    id: first,
                    parents: Vec::new(),
                    author,
                    authored_at: FIRST_COMMIT_TIME,
                    committed_at: FIRST_COMMIT_TIME,
                    subject: "Start".to_owned(),
                },
            ]
        );
        assert!(Arc::ptr_eq(&commits[0].author, &commits[1].author));
    }

    #[test]
    fn a_repository_without_commits_has_an_empty_history() {
        let test = TestRepository::new();
        for scope in [Scope::All, Scope::Head, Scope::Name("main".to_owned())] {
            assert!(subjects(&test, scope, Filter::None).is_empty());
        }
    }

    #[test]
    fn a_name_without_a_meaning_is_an_error() {
        let test = TestRepository::new();
        test.commit("Start");
        for name in ["missing", "--all", ""] {
            let query = LogQuery {
                scope: Scope::Name(name.to_owned()),
                ..LogQuery::default()
            };
            let result = test
                .repository()
                .log(&query, &mut |_| ControlFlow::Continue(()));
            assert!(matches!(result, Err(Error::Command { .. })), "{result:?}");
        }
    }

    #[test]
    fn the_scope_selects_the_branches() {
        let test = TestRepository::new();
        test.commit("Start");
        test.git(&["checkout", "-b", "topic"]);
        test.commit("Topic");
        test.git(&["checkout", "--detach", "main"]);
        test.commit("Tagged");
        test.git(&["tag", "v1"]);
        test.git(&["checkout", "--detach", "main"]);
        test.commit("Remote");
        test.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let linked = test.beside("linked").to_string_lossy().into_owned();
        test.git(&["worktree", "add", "--detach", &linked, "main"]);
        test.git_in(
            linked.as_ref(),
            &["commit", "--allow-empty", "--message", "Linked"],
        );
        test.git(&["checkout", "main"]);
        test.write("file", "");
        test.git(&["stash", "push", "--include-untracked"]);
        test.git(&["notes", "add", "--message", "Note"]);

        let mut all = subjects(&test, Scope::All, Filter::None);
        assert_eq!(all.pop().as_deref(), Some("Start"));
        all.sort();
        assert_eq!(all, ["Linked", "Remote", "Tagged", "Topic"]);
        assert_eq!(subjects(&test, Scope::Head, Filter::None), ["Start"]);
        assert_eq!(
            subjects(&test, Scope::Name("topic".to_owned()), Filter::None),
            ["Topic", "Start"]
        );
    }

    #[test]
    fn a_commit_appears_before_its_parents() {
        let test = TestRepository::new();
        test.commit("1");
        test.git(&["checkout", "-b", "topic"]);
        test.commit("2");
        test.git(&["checkout", "main"]);
        test.commit("3");
        // The clock of this author is wrong: the commit is older than its parent.
        let date = "GIT_COMMITTER_DATE";
        test.repository()
            .call(["commit", "--allow-empty", "--message", "4"])
            .env(date, format!("{} +0000", FIRST_COMMIT_TIME - 1))
            .run(&Default::default())
            .unwrap();
        test.git(&["merge", "topic", "--message", "5"]);
        let commits = parts(test.repository(), &LogQuery::default()).concat();
        assert_eq!(commits.len(), 5);
        for (index, commit) in commits.iter().enumerate() {
            for parent in &commit.parents {
                let parent = commits.iter().position(|commit| commit.id == *parent);
                assert!(parent.unwrap() > index);
            }
        }
    }

    #[test]
    fn a_long_history_arrives_in_parts() {
        let test = TestRepository::new();
        let count = FIRST_PART + PART + 1;
        let commits: String = (0..count)
            .map(|index| {
                format!(
                    "commit refs/heads/main\n\
                     committer A <a@example.com> {} +0000\n\
                     data 1\nx\n",
                    FIRST_COMMIT_TIME + index as i64
                )
            })
            .collect();
        test.repository()
            .call(["fast-import", "--quiet"])
            .input(commits)
            .run(&Default::default())
            .unwrap();
        let sizes = |limit| {
            let query = LogQuery {
                limit,
                ..LogQuery::default()
            };
            let parts = parts(test.repository(), &query);
            parts.iter().map(Vec::len).collect::<Vec<_>>()
        };
        assert_eq!(sizes(None), [FIRST_PART, PART, 1]);
        assert_eq!(sizes(Some(FIRST_PART + 1)), [FIRST_PART, 1]);
        assert_eq!(sizes(Some(FIRST_PART)), [FIRST_PART]);
        assert!(sizes(Some(0)).is_empty());

        let mut calls = 0;
        test.repository()
            .log(&LogQuery::default(), &mut |_| {
                calls += 1;
                ControlFlow::Break(())
            })
            .unwrap();
        assert_eq!(calls, 1);
    }

    #[test]
    fn a_text_matches_the_message_the_author_and_the_hash() {
        let test = TestRepository::new();
        let first = test.commit("Start\n\nFix the Ärger in the body");
        test.git(&["config", "user.name", "Other"]);
        test.repository()
            .call(["commit", "--allow-empty", "--message", "日本語 [a-z]"])
            .env("GIT_AUTHOR_NAME", "Someone Else")
            .env("GIT_AUTHOR_EMAIL", "else@example.org")
            .run(&Default::default())
            .unwrap();
        let find = |text: &str| subjects(&test, Scope::All, Filter::Text(text.to_owned()));
        assert_eq!(find("fix THE ärger"), ["Start"]);
        assert_eq!(find("語 [A-Z]"), ["日本語 [a-z]"]);
        assert_eq!(find("someone"), ["日本語 [a-z]"]);
        assert_eq!(find("AUTHOR@example"), ["Start"]);
        assert_eq!(find(&first.to_string().to_uppercase()[..12]), ["Start"]);
        // The digits in the middle of a hash have no meaning for the user.
        assert!(find(&first.to_string()[1..13]).is_empty());
        assert_eq!(find("").len(), 2);

        let query = LogQuery {
            filter: Filter::Text("start".to_owned()),
            limit: Some(1),
            ..LogQuery::default()
        };
        assert_eq!(parts(test.repository(), &query).concat().len(), 1);
    }

    #[test]
    fn the_history_of_a_file_continues_before_a_rename() {
        let test = TestRepository::new();
        let content = "1\n2\n3\n4\n5\n6\n";
        test.commit_file("old [a]\n名", content, "Create");
        test.commit_file("old a", "", "Create a file that the brackets match");
        test.commit_file("old [a]\n名", &format!("{content}7\n"), "Change");
        test.git(&["mv", "old [a]\n名", ":new *"]);
        test.commit("Rename");
        test.commit_file("other", "", "Create another file");
        // Git hides the first commit with this setting.
        test.git(&["config", "log.showRoot", "false"]);
        assert_eq!(
            subjects(&test, Scope::Head, Filter::Path(":new *".into())),
            ["Rename", "Change", "Create"]
        );
        assert_eq!(
            subjects(&test, Scope::All, Filter::Path("missing".into())),
            [""; 0]
        );
    }

    #[test]
    fn finds_the_commits_that_add_or_remove_a_text() {
        let test = TestRepository::new();
        test.commit_file("file", "a.c --x\n", "Add");
        test.commit_file("file", "a.c --x\nabc\n", "Add a similar text");
        test.commit_file("file", "abc\n", "Remove");
        let find = |text: &str| subjects(&test, Scope::All, Filter::Content(text.to_owned()));
        assert_eq!(find("a.c --x"), ["Remove", "Add"]);
        assert_eq!(find("").len(), 3);
    }
}
