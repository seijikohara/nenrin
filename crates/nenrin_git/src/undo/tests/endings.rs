//! Tests that end an operation halfway, at many of the points where Git calls a hook or a
//! filter.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

use super::{
    patches::{apply, with_patches},
    *,
};

/// The hooks that Git calls while an operation runs. Git calls some of them for
/// each change of a branch and for each new index.
const HOOKS: [&str; 11] = [
    "commit-msg",
    "post-checkout",
    "post-commit",
    "post-index-change",
    "post-merge",
    "post-rewrite",
    "pre-commit",
    "pre-merge-commit",
    "pre-rebase",
    "prepare-commit-msg",
    "reference-transaction",
];
/// The folder with the hooks while Git must not call them.
const UNUSED_HOOKS: &str = "unused-hooks";
/// The distance between two points that the tests check. The value 1 checks all
/// points, but it takes minutes.
const DISTANCE: usize = 15;
/// The files that the filter reads. The other files change before, between, and
/// after them.
const FILTERED_FILES: &str = "run.sh filter=point\nshared.txt filter=point\n";
/// The command that waits until the user stops the operation.
const STOP: &str = "sleep 60";
/// The command that reports an error. Git ignores the result of the hooks that run
/// after a change.
const FAILURE: &str = "exit 1";
/// The changes of [`add_mixed_changes`] on the disk.
const CHANGES: [(&str, &str); 3] = [
    ("kept.txt", "staged\nunstaged\n"),
    ("staged.txt", "staged\n"),
    ("untracked.txt", "untracked\n"),
];

/// How an operation ends at a point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ending {
    /// The user stops it.
    Stop,
    /// The hook or the filter reports an error.
    Failure,
    /// The hook or the filter waits for [`Points::go_on`].
    Wait,
}

/// A repository in which hooks and a filter count their calls.
pub(super) struct Points {
    pub test: TestRepository,
    folder: PathBuf,
}

impl Points {
    pub fn new(test: TestRepository) -> Self {
        let folder = test.beside("points");
        fs::create_dir_all(&folder).unwrap();
        let this = Self { test, folder };
        this.select(0, Ending::Stop);
        // The first command makes the number unique, because a pipe can start two filters at
        // the same time. The shell starts no other programs, because Git calls the hooks
        // very often.
        let script = format!(
            "#!/bin/sh\n\
             read -r number < '{folder}/number'\n\
             read -r ending < '{folder}/ending'\n\
             case \"$number ${{0##*/}} $1 $ending\" in\n\
             '0 '*) exec cat;;\n\
             *' preparing '*) exit 0;;\n\
             *' post-'*' {FAILURE}' | *' committed {FAILURE}' | *' aborted {FAILURE}') exit 0;;\n\
             *' prepared {FAILURE}') grep -q ' refs/' || exit 0;;\n\
             esac\n\
             printf . >> '{folder}/calls'\n\
             read -r calls < '{folder}/calls'\n\
             if [ ${{#calls}} -eq $number ]; then\n\
             : > '{folder}/reached'\n\
             $ending\n\
             fi\n",
            folder = this.folder.display()
        );
        let hooks = this.test.repository().git_folder().join(UNUSED_HOOKS);
        fs::create_dir_all(&hooks).unwrap();
        for hook in HOOKS {
            this.write_script(&hooks.join(hook), &script);
        }
        let wait = "until test -e \"${0%/*}/go\"; do sleep 0.02; done\n";
        fs::write(this.folder.join("wait"), wait).unwrap();
        let filter = this.folder.join("filter");
        this.write_script(&filter, &format!("{script}exec cat\n"));
        let git = |arguments: &[&str]| this.test.git(arguments);
        git(&["config", "filter.point.clean", "cat"]);
        git(&["config", "filter.point.required", "true"]);
        let filter = format!("'{}'", filter.display());
        git(&["config", "filter.point.smudge", &filter]);
        let attributes = this.test.repository().git_folder().join("info/attributes");
        fs::create_dir_all(attributes.parent().unwrap()).unwrap();
        fs::write(attributes, FILTERED_FILES).unwrap();
        this
    }

    fn write_script(&self, path: &Path, script: &str) {
        fs::write(path, script).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Selects the call that ends the next operation. The first one is 1. With the number 0,
    /// Git calls no hooks, because each call takes time.
    pub fn select(&self, number: usize, ending: Ending) {
        let folder = self.test.repository().git_folder();
        let (hooks, unused) = (folder.join("hooks"), folder.join(UNUSED_HOOKS));
        if number == 0 && hooks.exists() {
            fs::rename(hooks, unused).unwrap();
        } else if number > 0 && unused.exists() {
            fs::rename(unused, hooks).unwrap();
        }
        let ending = match ending {
            Ending::Stop => STOP.to_owned(),
            Ending::Failure => FAILURE.to_owned(),
            Ending::Wait => format!("sh {}/wait", self.folder.display()),
        };
        fs::write(self.folder.join("ending"), ending).unwrap();
        fs::write(self.folder.join("number"), number.to_string()).unwrap();
        for name in ["calls", "reached", "go"] {
            let _ = fs::remove_file(self.folder.join(name));
        }
    }

    pub fn is_reached(&self) -> bool {
        self.folder.join("reached").exists()
    }

    /// Ends [`Ending::Wait`].
    pub fn go_on(&self) {
        fs::write(self.folder.join("go"), "").unwrap();
    }

    /// Performs an operation, and stops it at the selected call.
    fn perform(&self, operation: &Operation) -> Result<Outcome, Error> {
        let control = Control::default();
        let is_done = AtomicBool::new(false);
        let reached = self.folder.join("reached");
        let stops = fs::read_to_string(self.folder.join("ending")).unwrap() == STOP;
        thread::scope(|scope| {
            scope.spawn(|| {
                while stops && !is_done.load(Ordering::Relaxed) {
                    if reached.exists() {
                        control.cancel();
                        break;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
            });
            let result = self.test.repository().perform(operation, &control).result;
            is_done.store(true, Ordering::Relaxed);
            result
        })
    }

    /// Ends an operation at many points, and checks that nothing is lost and that
    /// one step restores the complete state. `prepare` brings the repository into
    /// the state in which the operation starts, and returns the operation.
    /// `keeps_changes` is false for an operation that removes the uncommitted changes
    /// on purpose. The user stops the operation at every second point, and an error ends
    /// it at the others.
    fn check(&self, prepare: impl Fn(&Repository) -> Operation, keeps_changes: bool) {
        let repository = self.test.repository();
        let before = state(repository);
        let index = self.test.git(&["write-tree"]);
        let endings = [Ending::Stop, Ending::Failure].into_iter().cycle();
        for (number, ending) in (1..).step_by(DISTANCE).zip(endings) {
            let operation = prepare(repository);
            let is_step = repository.interruption().unwrap().is_some();
            self.select(number, ending);
            let result = self.perform(&operation);
            let is_reached = self.is_reached();
            // The hooks also run during the next steps.
            self.select(0, ending);
            let context = format!(
                "{} {ending:?} at the point {number}: {result:?}",
                operation.title()
            );
            if repository.interruption().unwrap().is_some() {
                assert!(
                    is_step || matches!(result, Ok(Outcome::Interrupted(_))),
                    "{context}"
                );
                let result = repository
                    .perform(&abort(repository), &Control::default())
                    .result;
                result.unwrap_or_else(|error| panic!("{context}: {error}"));
                assert_eq!(repository.interruption().unwrap(), None, "{context}");
                // Git stages no changes when it puts them back.
                self.test.git(&["read-tree", &index]);
            } else if matches!(operation, Operation::Abort { .. }) && result.is_ok() {
                self.test.git(&["read-tree", &index]);
            }
            if keeps_changes {
                self.check_changes(&context);
            }
            let after = state(repository);
            if after != before {
                let entry = undo(repository);
                let entry = entry.unwrap_or_else(|error| panic!("{context}: {error}\n{after}"));
                assert!(entry.is_undone);
                let restored = state(repository);
                assert!(
                    restored == before,
                    "{context}\n--- restored\n{restored}\n--- before\n{before}\n--- after\n{after}"
                );
            }
            if !is_reached {
                assert!(result.is_ok(), "{context}");
                assert!(number > 1, "there are no points: {context}");
                break;
            }
            if ending == Ending::Stop {
                assert!(result.is_err(), "{context}");
            }
        }
    }

    /// Checks that the working tree or a stash contains each uncommitted change.
    pub fn check_changes(&self, context: &str) {
        let repository = self.test.repository();
        let stashes = repository.stashes().unwrap();
        for (path, content) in CHANGES {
            let is_on_disk = self.test.read(path).as_deref() == Some(content);
            let is_in_stash = stashes.iter().any(|stash| {
                ["", "^3"].iter().any(|parent| {
                    let name = format!("{}{parent}:{path}", stash.id);
                    let text = repository.call(["show", &name]).output();
                    text.is_ok_and(|text| text == content.as_bytes())
                })
            });
            assert!(is_on_disk || is_in_stash, "{path} is lost: {context}");
        }
    }
}

/// Returns the repository of [`two_branches`] with one more commit on each branch,
/// and with uncommitted changes in other files.
pub(super) fn changed_branches() -> TestRepository {
    let test = two_branches();
    test.commit_file("second.txt", "main\n", "Continue on main");
    test.git(&["switch", "feature"]);
    test.commit_file("extra.txt", "feature\n", "Continue on the feature");
    test.git(&["switch", "main"]);
    // Without the setting, a merge fails because of the staged changes.
    test.git(&["config", "merge.autoStash", "true"]);
    add_mixed_changes(&test);
    test
}

pub(super) fn commits(test: &TestRepository, range: &str) -> Vec<Oid> {
    let ids = test.git(&["rev-list", "--reverse", range]);
    ids.lines().map(|id| id.parse().unwrap()).collect()
}

/// Ends an operation at many points.
fn check(operation: impl Fn(&TestRepository) -> Operation) {
    let test = changed_branches();
    let operation = operation(&test);
    Points::new(test).check(|_| operation.clone(), true);
}

/// Returns a step of an interrupted operation. Resolves the conflict before the step that
/// continues.
fn resolved(repository: &Repository, step: fn(&Repository) -> Operation) -> Operation {
    let step = step(repository);
    if matches!(step, Operation::Continue { .. }) {
        fs::write(repository.root().join("shared.txt"), "resolved\n").unwrap();
        done(
            repository,
            &resolution(repository, &["shared.txt"], Side::Edited),
        );
    }
    step
}

/// Ends a step at many points. The step follows the first conflict of an
/// operation that applies three commits.
fn check_step(first: impl Fn(&TestRepository) -> Operation, step: fn(&Repository) -> Operation) {
    let test = two_branches();
    test.commit_file("shared.txt", "1\n2\n3\n4\nV\n", "Change the same line");
    test.commit_file("second.txt", "main\n", "Continue on main");
    test.git(&["branch", "work"]);
    add_mixed_changes(&test);
    let first = first(&test);
    let prepare = |repository: &Repository| {
        interrupted(repository, &first);
        resolved(repository, step)
    };
    Points::new(test).check(prepare, true);
}

fn check_steps_of(first: impl Fn(&TestRepository) -> Operation) {
    for step in [proceed, skip, abort] {
        check_step(&first, step);
    }
}

#[test]
fn the_steps_of_a_rebase_can_end_at_any_point() {
    check_steps_of(|test| rebase_onto(test.repository(), "feature"));
}

#[test]
fn the_steps_of_a_copy_can_end_at_any_point() {
    check_steps_of(|test| {
        test.git(&["reset"]);
        test.git(&["checkout", "feature"]);
        cherry_pick(test.repository(), &commits(test, "feature..work"))
    });
}

#[test]
fn the_steps_of_a_merge_can_end_at_any_point() {
    for step in [proceed, abort] {
        check_step(
            |test| {
                test.git(&["config", "merge.autoStash", "true"]);
                merge(test.repository(), "feature", MergeMode::Automatic)
            },
            step,
        );
    }
}

#[test]
fn the_steps_of_patches_can_end_at_any_point() {
    for step in [proceed, skip, abort] {
        let (test, folder) = with_patches();
        let prepare = |repository: &Repository| {
            apply(repository, &folder);
            resolved(repository, step)
        };
        Points::new(test).check(prepare, true);
    }
}

#[test]
fn a_switch_can_end_at_any_point() {
    check(|_| switch("feature"));
}

#[test]
fn a_merge_can_end_at_any_point() {
    check(|test| merge(test.repository(), "feature", MergeMode::Automatic));
}

#[test]
fn a_squash_can_end_at_any_point() {
    check(|test| merge(test.repository(), "feature", MergeMode::Squash));
}

#[test]
fn a_rebase_can_end_at_any_point() {
    for backend in ["merge", "apply"] {
        check(|test| {
            test.git(&["config", "rebase.backend", backend]);
            rebase_onto(test.repository(), "feature")
        });
    }
}

#[test]
fn a_pull_can_end_at_any_point() {
    for mode in [PullMode::Merge, PullMode::Rebase] {
        check(|test| {
            test.add_origin();
            test.git(&["push", "origin", "feature:main"]);
            test.git(&["branch", "--set-upstream-to=origin/main", "main"]);
            pull(test.repository(), mode)
        });
    }
}

#[test]
fn a_change_of_the_history_can_end_at_any_point() {
    check(|test| {
        let ids = commits(test, "main");
        let steps = vec![
            step(ids[2], RebaseAction::Pick, None),
            step(ids[1], RebaseAction::Pick, Some("Better")),
        ];
        rebase(test.repository(), Some(ids[0]), steps)
    });
}

#[test]
fn a_change_of_the_first_commit_can_end_at_any_point() {
    check(|test| {
        let ids = commits(test, "main");
        let steps = vec![
            step(ids[1], RebaseAction::Pick, None),
            step(ids[0], RebaseAction::Pick, Some("Better")),
            step(ids[2], RebaseAction::Pick, None),
        ];
        rebase(test.repository(), None, steps)
    });
}

#[test]
fn copied_commits_can_end_at_any_point() {
    check(|test| {
        // Git copies no commits if the index contains changes.
        test.git(&["reset"]);
        cherry_pick(test.repository(), &commits(test, "main..feature"))
    });
}

#[test]
fn reversed_commits_can_end_at_any_point() {
    check(|test| {
        test.git(&["reset"]);
        let ids: Vec<_> = commits(test, "main~2..main").into_iter().rev().collect();
        revert(test.repository(), &ids)
    });
}

/// Performs an operation in a repository with uncommitted changes, and ends it in
/// a hook.
fn ended(
    operation: impl Fn(&Repository) -> Operation,
    hook: &str,
    ending: Ending,
) -> (Points, Error) {
    let points = Points::new(changed_branches());
    fs::remove_dir_all(points.test.repository().git_folder().join(UNUSED_HOOKS)).unwrap();
    points.select(1, ending);
    let command = fs::read_to_string(points.folder.join("filter")).unwrap();
    add_hook(&points.test, hook, &command);
    let operation = operation(points.test.repository());
    let error = points.perform(&operation).unwrap_err();
    (points, error)
}

#[test]
fn an_early_end_explains_where_the_changes_are() {
    let rebase = |repository: &Repository| rebase_onto(repository, "feature");
    let (points, error) = ended(rebase, "pre-rebase", Ending::Stop);
    let expected = "Your uncommitted changes are in the stash “autostash”. \
                    An undo restores the previous state";
    assert!(
        matches!(&error, Error::Stopped(text) if text == expected),
        "{error:?}"
    );
    points.check_changes("the hook of the rebase");

    let (points, error) = ended(|_| switch("feature"), "post-checkout", Ending::Stop);
    let expected = "Your uncommitted changes are in the working tree. \
                    An undo restores the previous state";
    assert!(
        matches!(&error, Error::Stopped(text) if text == expected),
        "{error:?}"
    );
    points.check_changes("the hook of the switch");

    // Git put the changes back, but it did not stage them.
    let (points, error) = ended(rebase, "pre-rebase", Ending::Failure);
    let Error::Command { remains, .. } = error else {
        panic!("{error:?}");
    };
    assert_eq!(remains.as_deref(), Some(expected));
    points.check_changes("the refused rebase");
}

#[test]
fn a_failed_filter_explains_where_the_changes_are() {
    // Git LFS is such a filter, and it can be missing.
    let test = changed_branches();
    test.git(&["config", "filter.missing.smudge", "false"]);
    test.git(&["config", "filter.missing.required", "true"]);
    let attributes = test.repository().git_folder().join("info/attributes");
    fs::write(attributes, "run.sh filter=missing\n").unwrap();
    let before = state(test.repository());
    let operation = rebase_onto(test.repository(), "feature");
    let result = test
        .repository()
        .perform(&operation, &Control::default())
        .result;
    let Err(Error::Command {
        remains: Some(remains),
        ..
    }) = result
    else {
        panic!("{result:?}");
    };
    assert!(remains.contains("in the stash “autostash”"), "{remains}");
    undo(test.repository()).unwrap();
    pretty_assert(&state(test.repository()), &before);
}

#[test]
fn an_abort_ends_a_rebase_with_missing_files() {
    // The app or the Mac can end while Git starts a rebase.
    let test = changed_branches();
    let id = test.git(&["stash", "create"]);
    test.git(&["reset", "--hard"]);
    let folder = test.repository().git_folder().join("rebase-merge");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("autostash"), format!("{id}\n")).unwrap();
    done(test.repository(), &abort(test.repository()));
    assert_eq!(test.repository().interruption().unwrap(), None);
    let stashes = test.repository().stashes().unwrap();
    assert_eq!(stashes[0].id.to_string(), id);
}

#[test]
fn a_helper_cannot_change_files_after_a_stop() {
    let test = changed_branches();
    let before = state(test.repository());
    let started = test.beside("started");
    let command = format!(
        "trap 'sleep 1; echo late > main.txt; exit' TERM; touch '{}'; sleep 60 & wait",
        started.display()
    );
    add_hook(&test, "post-checkout", &command);
    let control = Control::default();
    let result = thread::scope(|scope| {
        scope.spawn(|| {
            while !started.exists() {
                thread::sleep(Duration::from_millis(5));
            }
            control.cancel();
        });
        test.repository()
            .perform(&switch("feature"), &control)
            .result
    });
    assert!(matches!(result, Err(Error::Stopped(_))), "{result:?}");
    undo(test.repository()).unwrap();
    thread::sleep(Duration::from_millis(1500));
    pretty_assert(&state(test.repository()), &before);
}

#[test]
fn a_refused_copy_of_commits_does_not_wait() {
    // An abort would delete the staged changes.
    let test = changed_branches();
    let ids = commits(&test, "main..feature");
    let before = state(test.repository());
    for operation in [
        cherry_pick(test.repository(), &ids),
        revert(test.repository(), &ids),
    ] {
        let result = test
            .repository()
            .perform(&operation, &Control::default())
            .result;
        assert!(matches!(result, Err(Error::Command { .. })), "{result:?}");
        assert_eq!(test.repository().interruption().unwrap(), None);
        pretty_assert(&state(test.repository()), &before);
        assert!(test.repository().journal().unwrap().is_empty());
    }
}

#[test]
fn a_new_stash_can_end_at_any_point() {
    check(|test| {
        test.write("shared.txt", "work\n");
        Operation::SaveStash {
            message: "Work".to_owned(),
            includes_untracked: true,
        }
    });
}

#[test]
fn an_applied_stash_can_end_at_any_point() {
    for drops in [true, false] {
        check(|test| {
            test.write("shared.txt", "work\n");
            test.git(&["stash", "push", "--include-untracked"]);
            let id = test.tip("stash@{0}");
            Operation::ApplyStash { id, drops }
        });
    }
}

#[test]
fn a_hard_reset_can_end_at_any_point() {
    let test = changed_branches();
    test.write("shared.txt", "my work\n");
    let operation = reset(test.repository(), "feature", ResetMode::Hard);
    Points::new(test).check(|_| operation.clone(), false);
}

#[test]
fn a_discard_can_end_at_any_point() {
    let test = changed_branches();
    test.write("shared.txt", "my work\n");
    let operation = discard(&["kept.txt", "shared.txt", "untracked.txt"]);
    Points::new(test).check(|_| operation.clone(), false);
}
