//! A repository and its working tree.

use std::path::{Path, PathBuf};

use crate::{
    Error, Oid, Person,
    git::{Call, Control, Git},
    short_name,
};

/// The start of the message of Git for a folder outside all repositories. Git reports
/// a damaged link to a repository with other words.
const NO_REPOSITORY: &str = "not a git repository (or any";

/// A working tree together with the repository that it belongs to.
///
/// The main working tree and each linked working tree of a repository are
/// separate values. They share [`Repository::common_folder`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    git: Git,
    root: PathBuf,
    git_folder: PathBuf,
    common_folder: PathBuf,
}

/// The position of a working tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Head {
    /// A branch is checked out. The branch has no commit in a new repository.
    Branch {
        /// The name without `refs/heads/`.
        name: String,
        /// The latest commit.
        tip: Option<Oid>,
    },
    /// A commit is checked out without a branch.
    Detached(Oid),
}

impl Head {
    /// Returns the commit that is checked out.
    pub fn commit(&self) -> Option<Oid> {
        match self {
            Self::Branch { tip, .. } => *tip,
            Self::Detached(id) => Some(*id),
        }
    }

    /// Returns the name of the branch.
    pub fn branch(&self) -> Option<&str> {
        match self {
            Self::Branch { name, .. } => Some(name),
            Self::Detached(_) => None,
        }
    }

    /// Returns the name of the branch or the abbreviated hash of the commit.
    pub fn label(&self) -> String {
        match self {
            Self::Branch { name, .. } => name.clone(),
            Self::Detached(id) => id.short(),
        }
    }
}

impl Repository {
    /// Opens the working tree that contains `path`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NoRepository`] if `path` is not in a repository,
    /// [`Error::Bare`] if the repository has no working tree at this path, and
    /// [`Error::Command`] if Git cannot open the repository for another reason.
    pub fn open(git: &Git, path: &Path) -> Result<Self, Error> {
        if !path.is_dir() {
            return Err(Error::NoRepository(path.to_owned()));
        }
        let call = git.call(
            path,
            [
                "rev-parse",
                "--path-format=absolute",
                "--git-dir",
                "--git-common-dir",
                "--is-inside-work-tree",
            ],
        );
        let command = call.display();
        let folders = call.text().map_err(|error| match error {
            Error::Command { message, .. } if message.starts_with(NO_REPOSITORY) => {
                Error::NoRepository(path.to_owned())
            }
            error => error,
        })?;
        let mut lines = folders.lines();
        let (Some(git_folder), Some(common_folder), Some(has_working_tree)) =
            (lines.next(), lines.next(), lines.next())
        else {
            return Err(Error::UnknownOutput { command });
        };
        if has_working_tree != "true" {
            return Err(Error::Bare(common_folder.into()));
        }
        let root = git
            .call(
                path,
                ["rev-parse", "--path-format=absolute", "--show-toplevel"],
            )
            .text()?;
        // The setting is `true` for the monitor of Git. It can also name a program, and
        // the repository can come from somebody else. A submodule has its own setting,
        // but it follows the setting of a command.
        let git = git.clone().without_monitor(false);
        let monitor = git
            .call(path, ["config", "--type=bool", "core.fsmonitor"])
            .text();
        let has_own_monitor = monitor.is_ok_and(|value| value == "true");
        Ok(Self {
            git: git.without_monitor(!has_own_monitor),
            root: root.into(),
            git_folder: git_folder.into(),
            common_folder: common_folder.into(),
        })
    }

    /// Creates an empty repository in a folder, and opens it.
    ///
    /// # Errors
    ///
    /// Returns an error if Git cannot create the repository.
    pub fn create(git: &Git, folder: &Path) -> Result<Self, Error> {
        std::fs::create_dir_all(folder)?;
        git.call(folder, ["init"]).run(&Control::default())?;
        Self::open(git, folder)
    }

    /// Copies the repository at `url` to a new folder, and opens it.
    ///
    /// # Errors
    ///
    /// Returns an error if the folder is not empty or if Git cannot read the
    /// repository.
    pub fn clone_from(
        git: &Git,
        url: &str,
        folder: &Path,
        control: &Control,
    ) -> Result<Self, Error> {
        let parent = folder.parent().unwrap_or(folder);
        std::fs::create_dir_all(parent)?;
        git.call(parent, ["clone", "--progress", "--", url])
            .args([folder])
            .run(control)?;
        Self::open(git, folder)
    }

    /// Returns the Git executable.
    pub fn git(&self) -> &Git {
        &self.git
    }

    /// Returns the folder of the working tree.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Returns the folder with the state of this working tree, such as `HEAD` and
    /// the index.
    pub fn git_folder(&self) -> &Path {
        &self.git_folder
    }

    /// Returns the folder that all working trees of the repository share.
    pub fn common_folder(&self) -> &Path {
        &self.common_folder
    }

    /// Returns the name of the repository for the user: the name of the folder
    /// that contains the main working tree.
    pub fn name(&self) -> String {
        let folder = match self.common_folder.file_name() {
            Some(name) if name == ".git" => self.common_folder.parent(),
            _ => Some(self.common_folder.as_path()),
        };
        folder
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().trim_end_matches(".git").to_owned())
            .unwrap_or_default()
    }

    /// Returns the position of the working tree.
    ///
    /// # Errors
    ///
    /// Returns an error if Git cannot read the repository.
    pub fn head(&self) -> Result<Head, Error> {
        let tip = self
            .call(["rev-parse", "--quiet", "--verify", "HEAD^{commit}"])
            .text_if_found()?
            .and_then(|id| id.parse().ok());
        // The short name of Git contains the folder `heads` if a tag has the same
        // name as the branch.
        let name = self
            .call(["symbolic-ref", "--quiet", "HEAD"])
            .text_if_found()?
            .map(|name| short_name(&name).to_owned());
        match (name, tip) {
            (Some(name), tip) => Ok(Head::Branch { name, tip }),
            (None, Some(id)) => Ok(Head::Detached(id)),
            (None, None) => Err(Error::NoRepository(self.root.clone())),
        }
    }

    /// Returns the author of the next commit, or `None` if the user has not
    /// configured a name and an email address.
    ///
    /// # Errors
    ///
    /// Returns an error if Git cannot start.
    pub fn identity(&self) -> Result<Option<Person>, Error> {
        match self.call(["var", "GIT_AUTHOR_IDENT"]).text() {
            Ok(identity) => Ok(Person::parse(&identity)),
            Err(Error::Command { .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Finds the object that a name such as `main` or `HEAD~2` means.
    ///
    /// # Errors
    ///
    /// Returns an error if the name has no meaning in this repository.
    pub fn resolve(&self, name: &str) -> Result<Oid, Error> {
        let call = self.call(["rev-parse", "--verify", "--end-of-options", name]);
        let command = call.display();
        call.text()?
            .parse()
            .map_err(|_| Error::UnknownOutput { command })
    }

    /// Starts to describe a run of Git in the working tree.
    pub(crate) fn call<I>(&self, arguments: I) -> Call<'_>
    where
        I: IntoIterator,
        I::Item: Into<std::ffi::OsString>,
    {
        self.git.call(&self.root, arguments)
    }
}
