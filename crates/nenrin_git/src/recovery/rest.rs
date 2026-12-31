//! The part of an interrupted operation that remains.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use crate::{
    Error, Oid, Repository,
    interruption::{Interruption, InterruptionKind, read_if_exists},
    snapshot::{TemporaryIndex, parse_paths},
};

/// The file with the commits that Git still copies or reverses.
const SEQUENCE_FILE: &str = "sequencer/todo";
/// The folder with the patches that Git applies.
pub(super) const PATCH_FOLDER: &str = "rebase-apply";

/// What an interrupted operation still does.
pub(super) enum Rest {
    Merge {
        source: Option<Oid>,
    },
    Rebase {
        onto: Option<Oid>,
    },
    /// The commits that Git copies. The first one waits for the user.
    Copies(Vec<Source>),
    /// The commits that Git reverses. The first one waits for the user.
    Reversals(Vec<Source>),
    Patches(Patches),
}

/// A commit that Git copies or reverses.
pub(super) struct Source {
    pub id: Oid,
    /// The name, the email address, and the time. A copy has the same author.
    pub author: String,
}

/// The patches from emails that Git applies.
pub(super) struct Patches {
    /// The first patch waits for the user.
    pub patches: Vec<Vec<u8>>,
    /// The options for `git apply`.
    pub options: Vec<String>,
    /// Whether Git combines the versions of a file if it cannot apply a patch.
    pub combines_versions: bool,
    pub paths: BTreeSet<PathBuf>,
}

impl Repository {
    /// Reads what an interrupted operation still does.
    pub(super) fn rest(&self, interruption: &Interruption) -> Result<Rest, Error> {
        // The last part of the identity is the commit that Git combines with the branch.
        let other = interruption.identity.split_whitespace().last();
        let other = other.and_then(|id| id.parse().ok());
        Ok(match interruption.kind {
            InterruptionKind::Merge => Rest::Merge { source: other },
            InterruptionKind::Rebase => Rest::Rebase { onto: other },
            InterruptionKind::CherryPick => {
                Rest::Copies(self.rest_of_sequence("CHERRY_PICK_HEAD")?)
            }
            InterruptionKind::Revert => Rest::Reversals(self.rest_of_sequence("REVERT_HEAD")?),
            InterruptionKind::Patches => Rest::Patches(self.rest_of_patches()?),
        })
    }

    /// `current` is the name of the commit at which Git stopped.
    fn rest_of_sequence(&self, current: &str) -> Result<Vec<Source>, Error> {
        let ids = match read_if_exists(&self.git_folder().join(SEQUENCE_FILE))? {
            // The file contains lines such as `pick 1a2b3c4 Add a login page`.
            Some(content) => String::from_utf8_lossy(&content)
                .lines()
                .filter(|line| !line.starts_with('#'))
                .filter_map(|line| line.split(' ').nth(1))
                .map(|id| format!("{id}\n"))
                .collect(),
            None => format!("{}\n", self.resolve(current)?),
        };
        self.sources(ids)
    }

    /// Reads commits. `ids` contains one short or complete hash in each line.
    pub(super) fn sources(&self, ids: String) -> Result<Vec<Source>, Error> {
        // Git reads the current commit if it gets no commits.
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let call = self
            .call(["log", "--no-walk=unsorted", "--stdin"])
            .args(["--format=%H %an <%ae> %at"])
            .input(ids);
        let command = call.display();
        let source = |line: &str| {
            let (id, author) = line.split_once(' ')?;
            Some(Source {
                id: id.parse().ok()?,
                author: author.to_owned(),
            })
        };
        let sources: Option<_> = call.text()?.lines().map(source).collect();
        sources.ok_or(Error::UnknownOutput { command })
    }

    fn rest_of_patches(&self) -> Result<Patches, Error> {
        let folder = self.git_folder().join(PATCH_FOLDER);
        let text = |name: &str| -> Result<String, Error> {
            let content = read_if_exists(&folder.join(name))?.unwrap_or_default();
            Ok(String::from_utf8_lossy(&content).into_owned())
        };
        let number = |name: &str| Ok::<_, Error>(text(name)?.trim().parse().unwrap_or(0));
        let (next, last): (usize, usize) = (number("next")?, number("last")?);
        let output = tempfile::tempdir()?;
        let mut patches = Vec::new();
        for number in next..=last {
            patches.push(self.read_email(&folder.join(format!("{number:04}")), output.path())?);
        }
        // The user can select another folder for the files. Git quotes each option.
        let options = text("apply-opt")?;
        let options: Vec<_> = options.split('\'').skip(1).step_by(2).collect();
        let call = self.call(["apply", "--numstat", "-z", "--whitespace=nowarn"]);
        let numbers = match call.args(&options).input(patches.concat()).output() {
            // An email can contain no patch. The user then leaves it out.
            Err(Error::Command { .. }) => Vec::new(),
            result => result?,
        };
        // A record contains two numbers and a path between tabs.
        let paths = numbers.split_inclusive(|byte| *byte == 0);
        let paths = paths.filter_map(|record| record.splitn(3, |byte| *byte == b'\t').nth(2));
        Ok(Patches {
            patches,
            options: options.into_iter().map(str::to_owned).collect(),
            combines_versions: text("threeway")?.trim() == "t",
            paths: parse_paths(&paths.collect::<Vec<_>>().concat()),
        })
    }

    /// Returns the patch in an email. `folder` is for temporary files.
    fn read_email(&self, email: &Path, folder: &Path) -> Result<Vec<u8>, Error> {
        let (message, patch) = (folder.join("message"), folder.join("patch"));
        self.call(["mailinfo"])
            .args([&message, &patch])
            .input(read_if_exists(email)?.unwrap_or_default())
            .output()?;
        Ok(fs::read(&patch)?)
    }

    /// Applies the next patches to the tree `files`, like `git am`. Returns the tree after
    /// each patch until the first one with a conflict.
    pub(super) fn trees_after_patches(
        &self,
        patches: &Patches,
        files: Oid,
    ) -> Result<Vec<Oid>, Error> {
        let index = TemporaryIndex::from_tree(self, files)?;
        let mut trees = Vec::new();
        for patch in patches.patches.iter().skip(1) {
            let apply = |arguments: &[&str]| {
                let call = index.call(arguments.iter().copied()).args(&patches.options);
                match call.input(patch.clone()).output() {
                    Err(Error::Command { .. }) => Ok(false),
                    result => result.map(|_| true),
                }
            };
            let is_applied = apply(&["apply", "--cached"])?
                || patches.combines_versions && apply(&["apply", "--cached", "--3way"])?;
            if !is_applied {
                break;
            }
            trees.push(index.write_tree()?);
        }
        Ok(trees)
    }
}

/// Returns the list of commits in the format that Git reads with the option `--stdin`.
pub(super) fn lines(ids: &[Oid]) -> String {
    ids.iter().map(|id| format!("{id}\n")).collect()
}
