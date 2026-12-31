//! Temporary repositories for tests.

use std::{
    cell::Cell,
    env,
    ffi::OsString,
    fs,
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
};

use tempfile::TempDir;

use crate::{Control, Error, Git, JournalEntry, Oid, Operation, Repository, Side, StepId};

/// The time of the first commit in seconds since 1970.
pub const FIRST_COMMIT_TIME: i64 = 1_700_000_000;
/// The time between two commits in seconds.
pub const COMMIT_INTERVAL: i64 = 60;

/// A folder of macOS that is always empty.
const EMPTY_FOLDER: &str = "/var/empty";
/// The folders in which the tests look for Git.
const SEARCH_PATH: &str = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin";

/// Returns Git without the configuration of the user. The configuration could
/// sign commits or start hooks.
pub fn git() -> Git {
    git_from(SEARCH_PATH.into())
}

/// Returns Git with Git LFS, like [`git`]. Returns `None` if the Mac has no Git LFS.
///
/// # Panics
///
/// Panics if a folder with programs has a colon in its name.
pub fn git_with_lfs() -> Option<Git> {
    let folders = env::var_os("PATH").unwrap_or_default();
    let mut folders = env::split_paths(&folders).chain(env::split_paths(SEARCH_PATH));
    let Some(folder) = folders.find(|folder| folder.join("git-lfs").is_file()) else {
        println!("The Mac has no Git LFS, so the test has no result");
        return None;
    };
    // The search finds the same Git as in the other tests.
    let folders = env::split_paths(SEARCH_PATH).chain([folder]);
    let search_path = env::join_paths(folders).expect("folders without a colon");
    // Git LFS reads the names and the passwords of the user from the home folder.
    Some(git_from(search_path).with_env("HOME", EMPTY_FOLDER))
}

/// Returns Git from the folders in `search_path`, like [`git`].
///
/// # Panics
///
/// Panics if the folders contain no Git.
pub fn git_from(search_path: OsString) -> Git {
    let git = Git::with_search_path(search_path);
    [
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_SYSTEM", "/dev/null"),
        ("GIT_CONFIG_COUNT", "5"),
        ("GIT_CONFIG_KEY_0", "user.name"),
        ("GIT_CONFIG_VALUE_0", "Test Author"),
        ("GIT_CONFIG_KEY_1", "user.email"),
        ("GIT_CONFIG_VALUE_1", "author@example.com"),
        ("GIT_CONFIG_KEY_2", "init.defaultBranch"),
        ("GIT_CONFIG_VALUE_2", "main"),
        // The tests use remotes and submodules in local folders.
        ("GIT_CONFIG_KEY_3", "protocol.file.allow"),
        ("GIT_CONFIG_VALUE_3", "always"),
        // The repositories are small. Without the setting, each commit starts a cleanup.
        ("GIT_CONFIG_KEY_4", "maintenance.auto"),
        ("GIT_CONFIG_VALUE_4", "false"),
    ]
    .into_iter()
    .fold(git.expect("the tests need Git"), |git, (name, value)| {
        git.with_env(name, value)
    })
}

/// Reverses the newest operation, like a window that shows the current state.
///
/// # Errors
///
/// Returns the errors of [`Repository::undo`].
pub fn undo(repository: &Repository) -> Result<JournalEntry, Error> {
    let journal = repository.journal()?;
    let newest = journal.iter().find(|entry| !entry.is_undone);
    let step = repository.undo(newest.map_or(0, |entry| entry.id), &repository.head()?)?;
    Ok(step.entry)
}

/// Repeats the operation of the last undo, like a window that shows the current state.
///
/// # Errors
///
/// Returns the errors of [`Repository::redo`].
pub fn redo(repository: &Repository) -> Result<JournalEntry, Error> {
    let journal = repository.journal()?;
    let last = journal.iter().take_while(|entry| entry.is_undone).last();
    let step = repository.redo(last.map_or(0, |entry| entry.id), &repository.head()?)?;
    Ok(step.entry)
}

/// Returns the operation that continues the interrupted operation, like a window that
/// shows the current state.
///
/// # Panics
///
/// Panics if the repository is not readable.
pub fn proceed(repository: &Repository) -> Operation {
    let step = current_step(repository);
    Operation::Continue { step }
}

/// Returns the operation that leaves out the current commit, like [`proceed`].
///
/// # Panics
///
/// Panics if the repository is not readable.
pub fn skip(repository: &Repository) -> Operation {
    let step = current_step(repository);
    Operation::Skip { step }
}

/// Returns the operation that ends the interrupted operation, like [`proceed`].
///
/// # Panics
///
/// Panics if the repository is not readable.
pub fn abort(repository: &Repository) -> Operation {
    let step = current_step(repository);
    Operation::Abort { step }
}

/// Returns the operation that resolves the conflicts of files, like [`proceed`].
///
/// # Panics
///
/// Panics if the repository is not readable.
pub fn resolution(repository: &Repository, paths: &[&str], side: Side) -> Operation {
    Operation::Resolve {
        paths: paths.iter().map(Into::into).collect(),
        side,
        step: current_step(repository),
    }
}

fn current_step(repository: &Repository) -> Option<StepId> {
    let status = repository.status().expect("a readable repository");
    status.step
}

/// A repository in a temporary folder. The folder disappears together with this
/// value.
#[derive(Debug)]
pub struct TestRepository {
    folder: TempDir,
    repository: Repository,
    commits: Cell<i64>,
}

impl Default for TestRepository {
    fn default() -> Self {
        Self::new()
    }
}

impl TestRepository {
    /// Creates an empty repository with the branch `main`.
    ///
    /// # Panics
    ///
    /// Panics if Git cannot create the repository.
    pub fn new() -> Self {
        Self::with_git(&git())
    }

    /// Creates an empty repository like [`Self::new`], and uses another Git.
    ///
    /// # Panics
    ///
    /// Panics if Git cannot create the repository.
    pub fn with_git(git: &Git) -> Self {
        let folder = tempfile::tempdir().expect("a temporary folder");
        let root = folder.path().join("project");
        Self {
            repository: Repository::create(git, &root).expect("a new repository"),
            folder,
            commits: Cell::new(0),
        }
    }

    /// Returns the repository.
    pub fn repository(&self) -> &Repository {
        &self.repository
    }

    /// Returns a path next to the repository, for example for another working
    /// tree or for a remote.
    pub fn beside(&self, name: &str) -> PathBuf {
        // macOS reports the temporary folder through a link. Git resolves it.
        let folder = self.folder.path().canonicalize();
        folder.expect("the temporary folder exists").join(name)
    }

    /// Runs Git in the working tree, and returns the output.
    ///
    /// # Panics
    ///
    /// Panics if Git reports an error.
    pub fn git(&self, arguments: &[&str]) -> String {
        self.git_in(self.repository.root(), arguments)
    }

    /// Runs Git in another folder, and returns the output.
    ///
    /// # Panics
    ///
    /// Panics if Git reports an error.
    pub fn git_in(&self, folder: &Path, arguments: &[&str]) -> String {
        let time = FIRST_COMMIT_TIME + self.commits.get() * COMMIT_INTERVAL;
        let date = format!("{time} +0000");
        self.repository
            .git()
            .call(folder, arguments)
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .run(&Control::default())
            .unwrap_or_else(|error| panic!("git {arguments:?}: {error}"))
    }

    /// Performs an operation, and returns the list of operations that the file contained
    /// while Git ran. Git must call a hook during the operation.
    ///
    /// # Panics
    ///
    /// Panics if the operation fails.
    pub fn perform_and_copy_list(&self, operation: &Operation) -> Vec<u8> {
        self.perform_and_copy_list_in(&self.repository, operation)
    }

    fn perform_and_copy_list_in(&self, repository: &Repository, operation: &Operation) -> Vec<u8> {
        let copy = self.beside("list.json");
        let _ = fs::remove_file(&copy);
        let folder = repository.git_folder();
        // A pull calls hooks before the list contains it.
        let script = format!(
            "#!/bin/sh\n\
             test -e '{copy}' || ! grep -q '\"running\"' '{list}' || cp '{list}' '{copy}'\n",
            copy = copy.display(),
            list = folder.join("nenrin/journal.json").display()
        );
        let hooks = [
            "post-checkout",
            "post-index-change",
            "reference-transaction",
        ];
        let hooks = hooks.map(|hook| folder.join("hooks").join(hook));
        fs::create_dir_all(folder.join("hooks")).expect("a folder for the hooks");
        for hook in &hooks {
            fs::write(hook, &script).expect("a new hook");
            let permissions = fs::Permissions::from_mode(0o755);
            fs::set_permissions(hook, permissions).expect("an executable hook");
        }
        let execution = repository.perform(operation, &Control::default());
        execution.result.expect("a successful operation");
        for hook in &hooks {
            fs::remove_file(hook).expect("the hook exists");
        }
        fs::read(copy).expect("a list with the operation")
    }

    /// Performs an operation as if the app ended before it recorded the result.
    ///
    /// # Panics
    ///
    /// Panics if the operation fails.
    pub fn perform_unrecorded(&self, operation: &Operation) {
        self.perform_unrecorded_in(&self.repository, operation);
    }

    /// Performs an operation in another repository, like [`Self::perform_unrecorded`].
    ///
    /// # Panics
    ///
    /// Panics if the operation fails.
    pub fn perform_unrecorded_in(&self, repository: &Repository, operation: &Operation) {
        let list = self.perform_and_copy_list_in(repository, operation);
        let file = repository.git_folder().join("nenrin/journal.json");
        fs::write(file, list).expect("the list is writable");
    }

    /// Writes a file in the working tree.
    ///
    /// # Panics
    ///
    /// Panics if the file is not writable.
    pub fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        let path = self.repository.root().join(path);
        fs::create_dir_all(path.parent().expect("a folder")).expect("a new folder");
        fs::write(path, content).expect("a writable file");
    }

    /// Reads a file in the working tree. Returns `None` if the file does not
    /// exist.
    pub fn read(&self, path: &str) -> Option<String> {
        fs::read_to_string(self.repository.root().join(path)).ok()
    }

    /// Commits all changes in the working tree. Each commit is one minute later
    /// than the previous one.
    ///
    /// # Panics
    ///
    /// Panics if Git reports an error.
    pub fn commit(&self, message: &str) -> Oid {
        self.git(&["add", "--all"]);
        self.git(&["commit", "--allow-empty", "--message", message]);
        self.commits.set(self.commits.get() + 1);
        self.tip("HEAD")
    }

    /// Writes a file, and commits all changes.
    ///
    /// # Panics
    ///
    /// Panics if Git reports an error.
    pub fn commit_file(&self, path: &str, content: &str, message: &str) -> Oid {
        self.write(path, content);
        self.commit(message)
    }

    /// Returns the commit that a name means.
    ///
    /// # Panics
    ///
    /// Panics if the name has no meaning.
    pub fn tip(&self, name: &str) -> Oid {
        self.repository
            .resolve(&format!("{name}^{{commit}}"))
            .expect("an existing commit")
    }

    /// Applies the commits of a range as patches from emails, like a user in a terminal.
    /// The first patch must have a conflict.
    ///
    /// # Panics
    ///
    /// Panics if Git reports an error, or if it applies all patches.
    pub fn start_patches(&self, range: &str) {
        let folder = tempfile::tempdir_in(self.folder.path()).expect("a new folder");
        let option = format!("--output-directory={}", folder.path().display());
        let patches = self.git(&["format-patch", &option, range]);
        let call = self.repository.call(["am", "--3way"]).args(patches.lines());
        call.output().expect_err("the first patch has a conflict");
        let interruption = self.repository.interruption();
        assert!(interruption.expect("a readable repository").is_some());
    }

    /// Creates a bare repository next to this one, and adds it as the remote
    /// `origin`.
    ///
    /// # Panics
    ///
    /// Panics if Git reports an error.
    pub fn add_origin(&self) -> PathBuf {
        let path = self.beside("origin.git");
        let text = path.to_string_lossy().into_owned();
        self.git(&["init", "--bare", &text]);
        self.git(&["remote", "add", "origin", &text]);
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DiffOptions, DiffTarget, Error, Head};

    #[test]
    fn opens_the_working_tree_around_a_folder() {
        let test = TestRepository::new();
        let first = test.commit_file("src/main.rs", "fn main() {}\n", "Start");
        let repository = test.repository();
        let opened = Repository::open(repository.git(), &repository.root().join("src")).unwrap();
        assert_eq!(&opened, repository);
        assert_eq!(opened.name(), "project");
        assert_eq!(
            opened.head().unwrap(),
            Head::Branch {
                name: "main".to_owned(),
                tip: Some(first),
            }
        );
        let author = opened.identity().unwrap().unwrap();
        assert_eq!(author.name, "Test Author");
        assert_eq!(author.email, "author@example.com");
    }

    #[test]
    fn a_new_repository_has_a_branch_without_commits() {
        let test = TestRepository::new();
        let head = test.repository().head().unwrap();
        assert_eq!(head.branch(), Some("main"));
        assert_eq!(head.commit(), None);
    }

    #[test]
    fn a_working_tree_can_have_no_branch() {
        let test = TestRepository::new();
        let first = test.commit("Start");
        test.git(&["checkout", "--detach"]);
        let head = test.repository().head().unwrap();
        assert_eq!(head, Head::Detached(first));
        assert_eq!(head.label(), first.short());
    }

    #[test]
    fn a_linked_working_tree_shares_the_repository() {
        let test = TestRepository::new();
        test.commit("Start");
        let path = test.beside("other");
        test.git(&["worktree", "add", &path.to_string_lossy()]);
        let linked = Repository::open(test.repository().git(), &path).unwrap();
        assert_eq!(linked.common_folder(), test.repository().common_folder());
        assert_ne!(linked.git_folder(), test.repository().git_folder());
        assert_eq!(linked.root(), path);
        assert_eq!(linked.name(), "project");
    }

    #[test]
    fn other_folders_are_not_repositories() {
        let test = TestRepository::new();
        let git = test.repository().git();
        let outside = tempfile::tempdir().unwrap();
        for path in [outside.path(), &outside.path().join("missing")] {
            assert!(matches!(
                Repository::open(git, path),
                Err(Error::NoRepository(_))
            ));
        }
        let origin = test.add_origin();
        assert!(matches!(
            Repository::open(git, &origin),
            Err(Error::Bare(path)) if path == origin
        ));
    }

    #[test]
    fn a_problem_of_git_is_not_a_missing_repository() {
        let test = TestRepository::new();
        let git = test.repository().git();
        test.write(".git/config", "[core\n");
        let error = Repository::open(git, test.repository().root()).unwrap_err();
        assert!(matches!(&error, Error::Command { .. }), "{error:?}");
        // The folder belongs to a repository that is gone.
        let linked = test.beside("linked");
        fs::create_dir(&linked).unwrap();
        fs::write(linked.join(".git"), "gitdir: /missing/worktrees/linked\n").unwrap();
        let error = Repository::open(git, &linked).unwrap_err();
        assert!(matches!(&error, Error::Command { .. }), "{error:?}");
    }

    #[test]
    fn clones_a_repository() {
        let test = TestRepository::new();
        let first = test.commit("Start");
        let source = test.repository().root().to_string_lossy().into_owned();
        let clone = Repository::clone_from(
            test.repository().git(),
            &source,
            &test.beside("clone"),
            &Control::default(),
        )
        .unwrap();
        assert_eq!(clone.head().unwrap().commit(), Some(first));
        let again = Repository::clone_from(
            test.repository().git(),
            &source,
            &test.beside("clone"),
            &Control::default(),
        );
        assert!(matches!(again, Err(Error::Command { .. })), "{again:?}");
    }

    #[test]
    fn a_reading_does_not_start_a_program_of_the_repository() {
        let library = TestRepository::new();
        library.commit_file("a.txt", "a\n", "Start");
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "Start");
        let url = library.repository().root().to_string_lossy().into_owned();
        test.git(&["submodule", "add", &url, "module"]);
        test.commit("Add the module");
        let program = test.beside("monitor");
        fs::write(&program, "#!/bin/sh\ntouch \"$0-ran\"\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let program = program.to_string_lossy().into_owned();
        let module = test.repository().root().join("module");
        for folder in [test.repository().root(), &module] {
            test.git_in(folder, &["config", "core.fsmonitor", &program]);
            test.write("module/a.txt", "b\n");
            let repository =
                Repository::open(test.repository().git(), test.repository().root()).unwrap();
            assert_eq!(repository.status().unwrap().changes.len(), 1);
            let target = DiffTarget::Unstaged {
                path: "a.txt".into(),
            };
            repository.diff(&target, DiffOptions::default()).unwrap();
            assert!(!test.beside("monitor-ran").exists(), "{}", folder.display());
            test.git_in(folder, &["config", "--unset", "core.fsmonitor"]);
        }
    }

    #[test]
    fn a_reading_uses_the_monitor_of_git() {
        let test = TestRepository::new();
        let monitor = || {
            let git = test.repository().git();
            let repository = Repository::open(git, test.repository().root()).unwrap();
            assert_eq!(&repository, test.repository());
            let call = repository.call(["config", "--default=unset", "core.fsmonitor"]);
            call.text().unwrap()
        };
        assert_eq!(monitor(), "false");
        test.git(&["config", "core.fsmonitor", "yes"]);
        assert_eq!(monitor(), "yes");
    }
}
