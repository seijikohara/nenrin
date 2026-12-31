//! The entries that an operation adds to the reflog of `HEAD`.
//!
//! The entries show how far an operation came. Every other entry comes from the user or
//! from another program, so an undo must not remove its commit.

use serde::{Deserialize, Serialize};

use super::{
    StepStart,
    rest::{Patches, Rest, Source, lines},
};
use crate::{
    Error, MergeMode, Oid, Operation, PullMode, Repository,
    interruption::{InterruptionKind, read_if_exists},
    operation::UPSTREAM,
    plan::Plan,
    snapshot::Snapshot,
};

/// The actions of a new commit on the current one.
const COMMIT_ACTIONS: &[&str] = &[
    "commit",
    "commit (initial)",
    "commit (merge)",
    "commit (cherry-pick)",
    "commit (rebase)",
];
/// The action of a commit that replaces the current one.
const AMEND_ACTION: &str = "commit (amend)";
/// The action of the commit with the resolved conflicts in a rebase.
const RESOLVED_ACTION: &str = "rebase (continue)";
/// The actions of the same commit in a rebase that applies patches.
const APPLIED_ACTIONS: &[&str] = &["rebase (pick)", "rebase"];
/// The action of the first entry of a rebase.
const REBASE_START_ACTION: &str = "rebase (start)";
/// The start of the text in the first entry of a rebase.
const REBASE_START_TEXT: &str = "checkout ";
/// The ends of the action in the last entry of a rebase. Old versions of Git write the
/// second one.
const REBASE_ENDS: [&str; 2] = ["(finish)", "finished"];
/// The part of the action in the entry of an aborted rebase.
const REBASE_ABORT: &str = "(abort)";
/// The commands that return a branch to an earlier commit.
const RETURNING_COMMANDS: [&str; 3] = ["am", "rebase", "reset"];
/// The start of the sentence with the original commit in the message of a revert.
const REVERTED_COMMIT: &str = "This reverts commit ";
/// The number of digits in the shortest hash that Git writes.
const MIN_HASH_LENGTH: usize = 4;
/// The number of fields that describe an entry.
const FIELDS: usize = 4;

/// The entries that a run of Git can add.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Trace {
    /// The newest entry before the run.
    start: Option<String>,
    /// The entries in their order.
    rules: Vec<Rule>,
}

/// The description of one entry. [`Rule::RebaseSteps`] describes several entries.
#[derive(Clone, Debug, Serialize, Deserialize)]
enum Rule {
    Commit(CommitRule),
    /// A command moves the branch or the position to a known commit.
    Move {
        command: String,
        target: Oid,
    },
    /// The branch moves to `source`, or a new commit combines both branches.
    Merge {
        source: Oid,
    },
    /// The first entry of a rebase onto the commit with this name.
    RebaseStart {
        onto: Option<String>,
    },
    /// All further entries until the end of a rebase. The number depends on the commits.
    RebaseSteps,
}

/// The description of a new commit.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct CommitRule {
    actions: Vec<String>,
    /// The facts that identify the commit. One of them is sufficient, because a hook can
    /// change the message or the content.
    evidence: Vec<Evidence>,
    /// Whether the commit can replace the previous one.
    replaces: bool,
    /// Whether Git can leave out the commit.
    is_optional: bool,
}

/// A fact about a commit.
#[derive(Clone, Debug, Serialize, Deserialize)]
enum Evidence {
    Subject(String),
    Tree(Oid),
    /// The name, the email address, and the time of the author.
    Author(String),
    /// The commit that the message of a revert names.
    Reverted(Oid),
}

/// An entry in the reflog of `HEAD`.
pub(super) struct ReflogEntry {
    pub id: Oid,
    /// The command with its step, such as `commit (amend)`.
    action: String,
    /// The text after the action.
    text: String,
    tree: Oid,
    parents: Vec<Oid>,
    author: String,
    message: String,
}

impl ReflogEntry {
    fn parse([heading, ids, author, message]: &[String; FIELDS]) -> Option<Self> {
        // The heading is a line such as `<hash> HEAD@{1700000000} commit: Add a page`.
        let (id, rest) = heading.split_once(' ')?;
        let (_, description) = rest.split_once(' ').unwrap_or((rest, ""));
        let (action, text) = description.split_once(": ").unwrap_or((description, ""));
        let mut ids = ids.split_whitespace().map(|id| id.parse().ok());
        Some(Self {
            id: id.parse().ok()?,
            action: action.to_owned(),
            text: text.to_owned(),
            tree: ids.next()??,
            parents: ids.collect::<Option<_>>()?,
            author: author.clone(),
            message: message.clone(),
        })
    }

    fn command(&self) -> &str {
        self.action.split(' ').next().unwrap_or_default()
    }

    pub fn is_switch(&self) -> bool {
        self.command() == "checkout"
    }

    pub fn is_rebase(&self) -> bool {
        self.command() == "rebase"
    }

    pub fn ends_rebase(&self) -> bool {
        self.is_rebase()
            && (REBASE_ENDS.iter().any(|end| self.action.ends_with(end))
                || self.action.contains(REBASE_ABORT))
    }

    /// Returns whether a command, such as an abort, returned the branch to `commit`.
    pub fn returns_to(&self, commit: Option<Oid>) -> bool {
        Some(self.id) == commit && RETURNING_COMMANDS.contains(&self.command())
    }

    fn starts_rebase(&self) -> bool {
        self.action == REBASE_START_ACTION
            || self.action == "rebase" && self.text.starts_with(REBASE_START_TEXT)
    }

    fn shows(&self, evidence: &Evidence) -> bool {
        match evidence {
            Evidence::Subject(subject) => has_same_words(&self.text, subject),
            Evidence::Tree(tree) => self.tree == *tree,
            Evidence::Author(author) => self.author == *author,
            Evidence::Reverted(id) => {
                let mut sentences = self.message.split(REVERTED_COMMIT).skip(1);
                sentences.any(|sentence| {
                    let digits = sentence.find(|digit: char| !digit.is_ascii_hexdigit());
                    let hash = &sentence[..digits.unwrap_or(sentence.len())];
                    hash.len() >= MIN_HASH_LENGTH && id.to_string().starts_with(hash)
                })
            }
        }
    }
}

/// Compares two texts. Git replaces line breaks and several spaces in the reflog.
pub(super) fn has_same_words(left: &str, right: &str) -> bool {
    left.split_whitespace().eq(right.split_whitespace())
}

/// Returns the subject of a message with comments.
fn subject(message: &str) -> String {
    let mut lines = message.lines().map(str::trim);
    let line = lines.find(|line| !line.is_empty() && !line.starts_with('#'));
    line.unwrap_or_default().to_owned()
}

impl CommitRule {
    fn new(actions: &[&str], evidence: Vec<Evidence>) -> Self {
        Self {
            actions: actions.iter().map(|&action| action.to_owned()).collect(),
            evidence,
            replaces: false,
            is_optional: false,
        }
    }
}

impl Rule {
    /// Describes a movement by one of [`RETURNING_COMMANDS`] or by a checkout.
    fn movement(command: &str, target: Option<Oid>) -> Vec<Self> {
        let rule = target.map(|target| Self::Move {
            command: command.to_owned(),
            target,
        });
        Vec::from_iter(rule)
    }

    fn rebase(onto: Option<&str>) -> Vec<Self> {
        let onto = onto.map(str::to_owned);
        vec![Self::RebaseStart { onto }, Self::RebaseSteps]
    }

    fn copy(source: &Source) -> Self {
        let evidence = Evidence::Author(source.author.clone());
        Self::Commit(CommitRule::new(&["cherry-pick"], vec![evidence]))
    }

    fn reversal(source: &Source) -> Self {
        let evidence = Evidence::Reverted(source.id);
        Self::Commit(CommitRule::new(&["revert"], vec![evidence]))
    }

    fn patch(subject: &str) -> Self {
        let evidence = Evidence::Subject(subject.to_owned());
        Self::Commit(CommitRule::new(&["am"], vec![evidence]))
    }

    /// Describes the commits after the one that waits for the user.
    fn next(rest: &Rest) -> Vec<Self> {
        match rest {
            Rest::Merge { .. } | Rest::Rebase { .. } => Vec::new(),
            Rest::Copies(sources) => sources.iter().skip(1).map(Self::copy).collect(),
            Rest::Reversals(sources) => sources.iter().skip(1).map(Self::reversal).collect(),
            Rest::Patches(Patches { subjects, .. }) => subjects
                .iter()
                .skip(1)
                .map(|subject| Self::patch(subject))
                .collect(),
        }
    }

    fn is_optional(&self) -> bool {
        matches!(self, Self::Commit(rule) if rule.is_optional)
    }

    /// Returns whether a run can have written an entry after the commit `previous` with
    /// the given parents.
    fn explains(&self, entry: &ReflogEntry, previous: Option<Oid>, parents: &[Oid]) -> bool {
        match self {
            Self::Commit(rule) => {
                let is_next = entry.parents.first().copied() == previous
                    || rule.replaces && entry.parents == parents;
                is_next
                    && rule.actions.contains(&entry.action)
                    && rule.evidence.iter().any(|fact| entry.shows(fact))
            }
            Self::Move { command, target } => entry.command() == command && entry.id == *target,
            Self::Merge { source } => {
                let combines = previous.is_some_and(|id| entry.parents == [id, *source]);
                entry.command() == "merge" && (entry.id == *source || combines)
            }
            Self::RebaseStart { onto } => {
                let name = entry.text.strip_prefix(REBASE_START_TEXT);
                entry.starts_rebase() && (onto.is_none() || onto.as_deref() == name)
            }
            // The user made the commit with the action `RESOLVED_ACTION`.
            Self::RebaseSteps => {
                entry.is_rebase()
                    && !entry.starts_rebase()
                    && entry.action != RESOLVED_ACTION
                    && !entry.action.contains(REBASE_ABORT)
            }
        }
    }
}

impl Trace {
    /// Returns whether a complete run adds an entry.
    pub fn is_visible(&self) -> bool {
        !self.rules.is_empty()
    }

    /// Returns the number of entries that belong to the run. `entries` follow the commit
    /// `previous` with the given parents, and the oldest is the first.
    fn count(
        &self,
        entries: &[ReflogEntry],
        mut previous: Option<Oid>,
        mut parents: Vec<Oid>,
    ) -> usize {
        let mut rules = self.rules.iter().peekable();
        for (count, entry) in entries.iter().enumerate() {
            let explains = |rule: &Rule| rule.explains(entry, previous, &parents);
            while rules
                .next_if(|rule| rule.is_optional() && !explains(rule))
                .is_some()
            {}
            let Some(rule) = rules.peek().filter(|rule| explains(rule)) else {
                return count;
            };
            if !matches!(rule, Rule::RebaseSteps) || entry.ends_rebase() {
                rules.next();
            }
            previous = Some(entry.id);
            parents.clone_from(&entry.parents);
        }
        entries.len()
    }
}

impl Repository {
    /// Describes the entries that a run can add. `before` is the state before the
    /// complete operation.
    pub(super) fn trace(
        &self,
        operation: &Operation,
        plan: &Plan,
        before: &Snapshot,
        start: &StepStart<'_>,
        rest: Option<&Rest>,
    ) -> Result<Trace, Error> {
        let kind = start.interruption.map(|interruption| interruption.kind);
        let index = start.files.unwrap_or(before).index.as_ref();
        let tree = index.map(|index| index.tree);
        let target = plan.sources.first().copied();
        let rules = match (operation, rest) {
            (Operation::Continue { .. }, Some(rest)) => {
                self.rules_of_continuation(rest, plan, start, tree)?
            }
            (Operation::Skip { .. }, Some(rest)) => self.rules_of_skip(rest, start)?,
            (Operation::Abort { .. }, Some(rest)) => {
                let command = match rest {
                    Rest::Rebase { .. } => "rebase",
                    Rest::Patches(_) => "am",
                    Rest::Merge { .. } | Rest::Copies(_) | Rest::Reversals(_) => "reset",
                };
                Rule::movement(command, before.head.commit)
            }
            (
                Operation::Commit {
                    message, amends, ..
                },
                _,
            ) => {
                let evidence = [Some(Evidence::Subject(first_line(message)))];
                let evidence = evidence.into_iter().chain([tree.map(Evidence::Tree)]);
                let mut rule = CommitRule::new(COMMIT_ACTIONS, evidence.flatten().collect());
                if *amends {
                    rule.actions = vec![AMEND_ACTION.to_owned()];
                } else if kind == Some(InterruptionKind::Rebase) {
                    // The commit can replace the empty commit at the start of the rebase.
                    rule.actions.push(AMEND_ACTION.to_owned());
                }
                rule.replaces = rule.actions.iter().any(|action| action == AMEND_ACTION);
                vec![Rule::Commit(rule)]
            }
            (
                Operation::SwitchBranch { .. }
                | Operation::SwitchCommit { .. }
                | Operation::CreateBranch { switches: true, .. },
                _,
            ) => Rule::movement("checkout", target),
            (Operation::Reset { .. } | Operation::SaveStash { .. }, _) => {
                Rule::movement("reset", target)
            }
            (Operation::Merge { mode, .. }, _) if *mode == MergeMode::Squash => Vec::new(),
            (Operation::Rebase { onto, .. }, _) => Rule::rebase(Some(onto)),
            (Operation::RebaseCommits { base, .. }, _) => {
                Rule::rebase(base.map(|base| base.to_string()).as_deref())
            }
            (Operation::Pull { mode, .. }, _) if *mode == PullMode::Rebase => {
                Rule::rebase(Some(UPSTREAM))
            }
            (Operation::Merge { .. } | Operation::Pull { .. }, _) => {
                let rule = target.map(|source| Rule::Merge { source });
                Vec::from_iter(rule)
            }
            (Operation::CherryPick { ids, .. }, _) => {
                let sources = self.sources(lines(ids))?;
                sources.iter().map(Rule::copy).collect()
            }
            (Operation::Revert { ids, .. }, _) => {
                let sources = self.sources(lines(ids))?;
                sources.iter().map(Rule::reversal).collect()
            }
            _ => Vec::new(),
        };
        Ok(Trace {
            start: self.newest_reflog_entry()?,
            rules,
        })
    }

    /// Describes the entries of a step that commits the resolved conflicts. `tree` is the
    /// content of the index before the step.
    fn rules_of_continuation(
        &self,
        rest: &Rest,
        plan: &Plan,
        start: &StepStart<'_>,
        tree: Option<Oid>,
    ) -> Result<Vec<Rule>, Error> {
        let read_subject = |file: &str| -> Result<_, Error> {
            let message = read_if_exists(&self.git_folder().join(file))?.unwrap_or_default();
            let subject = subject(&String::from_utf8_lossy(&message));
            Ok(Some(subject).filter(|subject| !subject.is_empty()))
        };
        let resolved = |actions: &[&str], file: &str| -> Result<_, Error> {
            let subject = read_subject(file)?.map(Evidence::Subject);
            let evidence = tree.map(Evidence::Tree).into_iter().chain(subject);
            let rule = CommitRule::new(actions, evidence.collect());
            Ok(Rule::Commit(rule))
        };
        Ok(match rest {
            Rest::Merge { .. } => vec![resolved(&["commit (merge)"], "MERGE_MSG")?],
            Rest::Rebase { .. } => {
                let mut rules = Vec::new();
                // Without a staged change, Git goes on with the next commit.
                if tree != self.current_tree(start)? {
                    let mut actions = APPLIED_ACTIONS.to_vec();
                    actions.push(match plan.invocations.len() {
                        1 => RESOLVED_ACTION,
                        // The first run replaces the empty commit at the start.
                        _ => AMEND_ACTION,
                    });
                    let evidence = tree.map(Evidence::Tree).into_iter().collect();
                    rules.push(Rule::Commit(CommitRule {
                        replaces: true,
                        ..CommitRule::new(&actions, evidence)
                    }));
                }
                rules.push(Rule::RebaseSteps);
                rules
            }
            Rest::Copies(_) | Rest::Reversals(_) => {
                let has_commit = start.interruption.is_some_and(|step| step.has_commit);
                let first = has_commit.then(|| resolved(COMMIT_ACTIONS, "MERGE_MSG"));
                let first = first.transpose()?.into_iter();
                first.chain(Rule::next(rest)).collect()
            }
            Rest::Patches(_) => {
                let first = resolved(&["am"], "rebase-apply/final-commit")?;
                [first].into_iter().chain(Rule::next(rest)).collect()
            }
        })
    }

    /// Describes the entries of a step that leaves out the current commit.
    fn rules_of_skip(&self, rest: &Rest, start: &StepStart<'_>) -> Result<Vec<Rule>, Error> {
        Ok(match rest {
            // A merge has no commits to leave out.
            Rest::Merge { .. } => Vec::new(),
            Rest::Rebase { .. } => {
                // Git can change the message of a commit that already combines others.
                let evidence = self.current_tree(start)?.map(Evidence::Tree);
                let rule = Rule::Commit(CommitRule {
                    replaces: true,
                    is_optional: true,
                    ..CommitRule::new(&[RESOLVED_ACTION], Vec::from_iter(evidence))
                });
                vec![rule, Rule::RebaseSteps]
            }
            Rest::Copies(_) | Rest::Reversals(_) => {
                let mut rules = Rule::movement("reset", start.head.commit);
                rules.extend(Rule::next(rest));
                rules
            }
            Rest::Patches(_) => Rule::next(rest),
        })
    }

    /// Returns the tree of the commit before a run.
    fn current_tree(&self, start: &StepStart<'_>) -> Result<Option<Oid>, Error> {
        let commit = start.head.commit;
        commit
            .map(|id| self.resolve(&format!("{id}^{{tree}}")))
            .transpose()
    }

    /// Reads the entries after the start of a run that followed the commit `previous`. The
    /// first list contains the entries of the run, and the second one the later entries.
    pub(super) fn entries_since(
        &self,
        trace: &Trace,
        previous: Option<Oid>,
    ) -> Result<(Vec<ReflogEntry>, Vec<ReflogEntry>), Error> {
        let mut entries = self.reflog_since(trace.start.as_deref())?;
        let parents = match previous {
            Some(id) => {
                let ids = self.call(["rev-parse", &format!("{id}^@")]).text()?;
                ids.lines().filter_map(|id| id.parse().ok()).collect()
            }
            None => Vec::new(),
        };
        let later = entries.split_off(trace.count(&entries, previous, parents));
        Ok((entries, later))
    }

    /// Returns the newest entry in the reflog of `HEAD`.
    fn newest_reflog_entry(&self) -> Result<Option<String>, Error> {
        let text = self.reflog(&["--max-count=1", "--format=%H %gd %gs"])?;
        let text = String::from_utf8_lossy(&text).trim_end().to_owned();
        Ok((!text.is_empty()).then_some(text))
    }

    /// Reads the entries after `start`. The oldest is the first.
    fn reflog_since(&self, start: Option<&str>) -> Result<Vec<ReflogEntry>, Error> {
        const FORMAT: &str = "--format=%H %gd %gs%x00%T %P%x00%an <%ae> %at%x00%B";
        let output = self.reflog(&["-z", FORMAT])?;
        let fields: Vec<_> = output
            .split(|byte| *byte == 0)
            .map(|field| String::from_utf8_lossy(field).into_owned())
            .collect();
        let mut entries: Vec<_> = fields
            .as_chunks::<FIELDS>()
            .0
            .iter()
            .take_while(|fields| Some(fields[0].trim_end()) != start)
            .filter_map(ReflogEntry::parse)
            .collect();
        entries.reverse();
        Ok(entries)
    }

    /// Reads the reflog of `HEAD`. The newest entry is the first.
    fn reflog(&self, options: &[&str]) -> Result<Vec<u8>, Error> {
        let call = self.call(["log", "--walk-reflogs", "--date=unix"]);
        match call.args(options).args(["HEAD"]).output() {
            // A new repository has no commit.
            Err(Error::Command { .. }) => Ok(Vec::new()),
            result => result,
        }
    }
}

/// Returns the subject of a message without comments.
fn first_line(message: &str) -> String {
    let line = message.trim().lines().next();
    line.unwrap_or_default().to_owned()
}
