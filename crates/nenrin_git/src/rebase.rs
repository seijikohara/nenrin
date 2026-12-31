//! The plan of a rebase that changes individual commits.

use std::ops::ControlFlow;

use crate::{Commit, Error, Oid, Repository};

/// What a rebase does with a commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RebaseAction {
    /// Keeps the commit.
    Pick,
    /// Adds the changes to the previous commit, and combines both messages.
    Squash,
    /// Adds the changes to the previous commit, and drops the message.
    Fixup,
    /// Removes the commit.
    Drop,
    /// Stops after the commit, so the user can change it.
    Edit,
}

/// A commit in the plan of a rebase.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RebaseStep {
    /// The commit.
    pub id: Oid,
    /// What happens with the commit.
    pub action: RebaseAction,
    /// A new message for the commit. A squash uses it for the combined commit.
    pub message: Option<String>,
}

impl Repository {
    /// Lists the commits after `base` up to `tip`, the oldest first. `None` starts at
    /// the first commit of the branch. The list contains no merges, because a rebase
    /// removes them.
    ///
    /// # Errors
    ///
    /// Returns an error if `base` or `tip` does not exist, or if the repository does not
    /// contain the first commit.
    pub fn commits_to_rebase(&self, base: Option<Oid>, tip: Oid) -> Result<Vec<Commit>, Error> {
        if base.is_none() && self.is_shallow()? {
            return Err(Error::NotPossible(
                "The repository contains only a part of the history. Run git fetch --unshallow \
                 first"
                    .to_owned(),
            ));
        }
        // Git uses the same order for the plan of a rebase.
        let arguments = ["--topo-order", "--reverse", "--no-merges"]
            .map(str::to_owned)
            .into_iter()
            .chain([tip.to_string()])
            .chain(base.map(|base| format!("^{base}")));
        let mut commits = Vec::new();
        self.for_each_commit(arguments, "", |commit, _| {
            commits.push(commit);
            ControlFlow::Continue(())
        })?;
        Ok(commits)
    }

    /// Returns whether the history ends at a commit that has parents in the original
    /// repository.
    fn is_shallow(&self) -> Result<bool, Error> {
        let call = self.call(["rev-parse", "--is-shallow-repository"]);
        Ok(call.text()? == "true")
    }

    /// Counts the merges after `base` that [`Self::commits_to_rebase`] omits.
    /// Returns `None` if `tip` does not contain `base`. A rebase would then move the
    /// commits to another place.
    ///
    /// # Errors
    ///
    /// Returns an error if `base` or `tip` does not exist.
    pub fn merges_to_rebase(&self, base: Option<Oid>, tip: Oid) -> Result<Option<usize>, Error> {
        let (tip, base) = (tip.to_string(), base.map(|base| base.to_string()));
        if let Some(base) = &base {
            let ancestor = self.call(["merge-base", "--is-ancestor", base, &tip]);
            if ancestor.text_if_found()?.is_none() {
                return Ok(None);
            }
        }
        let range = base.map_or_else(|| tip.clone(), |base| format!("{base}..{tip}"));
        let call = self.call(["rev-list", "--count", "--merges", &range]);
        let command = call.display();
        let count = call.text()?;
        let count = count
            .parse()
            .map_err(|_| Error::UnknownOutput { command })?;
        Ok(Some(count))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestRepository;

    #[test]
    fn a_rebase_starts_with_the_oldest_commit_and_omits_merges() {
        let test = TestRepository::new();
        let first = test.commit("1");
        test.git(&["checkout", "-b", "topic"]);
        test.commit("2");
        test.git(&["checkout", "main"]);
        test.commit("3");
        test.git(&["merge", "topic", "--message", "Merge"]);
        let last = test.commit("4");
        let subjects = |base| -> Vec<String> {
            let commits = test.repository().commits_to_rebase(base, last).unwrap();
            commits.into_iter().map(|commit| commit.subject).collect()
        };
        let all = subjects(None);
        assert_eq!((all.len(), all[0].as_str(), all[3].as_str()), (4, "1", "4"));
        assert_eq!(subjects(Some(first)), all[1..]);
        assert!(subjects(Some(last)).is_empty());
        let missing = "1".repeat(40).parse().unwrap();
        let commits = test.repository().commits_to_rebase(Some(missing), last);
        assert!(commits.is_err());

        let merges = |base, tip| test.repository().merges_to_rebase(base, tip);
        assert_eq!(merges(None, last).unwrap(), Some(1));
        assert_eq!(merges(None, first).unwrap(), Some(0));
        assert_eq!(merges(Some(first), last).unwrap(), Some(1));
        assert_eq!(merges(Some(last), last).unwrap(), Some(0));
        assert_eq!(merges(Some(last), first).unwrap(), None);
        assert!(merges(Some(missing), last).is_err());
    }

    #[test]
    fn a_partial_history_has_no_first_commit() {
        let test = TestRepository::new();
        let ids: Vec<_> = (0..3)
            .map(|number| test.commit(&number.to_string()))
            .collect();
        // The same file marks the end of a history that `git clone --depth` creates.
        test.write(".git/shallow", format!("{}\n", ids[1]));
        let commits = |base| test.repository().commits_to_rebase(base, ids[2]);
        assert!(matches!(commits(None), Err(Error::NotPossible(_))));
        assert_eq!(commits(Some(ids[1])).unwrap().len(), 1);
    }
}
