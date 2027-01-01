//! Tests that end the app while an operation runs. The next reading of the repository
//! must find the operation. One step must restore the state before it, and another step
//! must return to the state that the reading found.

use std::{
    env,
    process::{Child, Command, Stdio},
    thread,
    time::Duration,
};

use super::{
    endings::{Ending, Points, changed_branches},
    patches::{apply, with_patches},
    *,
};
use crate::{DiffOptions, DiffTarget, PatchTarget, testing::git};

/// The variable with the working tree for [`performs_the_operation_of_another_test`].
const FOLDER: &str = "NENRIN_TEST_FOLDER";
/// The variable with the name of the operation.
const OPERATION: &str = "NENRIN_TEST_OPERATION";
/// The distance between two points that the tests check. The value 1 checks all points,
/// but it takes an hour.
const DISTANCE: usize = 25;
/// The time between two checks of another process.
const PAUSE: Duration = Duration::from_millis(5);
/// The time that Git can take to end.
const TIMEOUT: Duration = Duration::from_secs(60);

/// What ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Crash {
    /// Git ends together with the app, as after a power failure.
    AppAndGit,
    /// The user forces the app to quit. Git continues.
    OnlyApp,
}

impl Crash {
    /// Returns the points that the tests check. Git completes its work without the app, so
    /// one point is enough.
    fn points(self) -> Box<dyn Iterator<Item = usize>> {
        match self {
            Self::AppAndGit => Box::new((1..).step_by(DISTANCE)),
            Self::OnlyApp => Box::new([1].into_iter()),
        }
    }
}

/// Performs an operation until another test ends the process. A test cannot end the app
/// in its own process.
#[test]
fn performs_the_operation_of_another_test() {
    let (Some(folder), Ok(name)) = (env::var_os(FOLDER), env::var(OPERATION)) else {
        return;
    };
    let repository = Repository::open(&git(), Path::new(&folder)).unwrap();
    let operation = operation(&repository, &name);
    let result = repository.perform(&operation, &Control::default()).result;
    result.unwrap();
}

/// Returns the operation with this name. Both processes use the function.
fn operation(repository: &Repository, name: &str) -> Operation {
    let ids = |range: &str| {
        let ids = repository.call(["rev-list", "--reverse", range]).text();
        let ids = ids.unwrap();
        ids.lines()
            .map(|id| id.parse().unwrap())
            .collect::<Vec<_>>()
    };
    match name {
        "commit" => commit(repository, "Work"),
        "amend" => amend(repository, "Other work"),
        "switch" => switch("feature"),
        "merge" => merge(repository, "feature", MergeMode::Automatic),
        "squash" => merge(repository, "feature", MergeMode::Squash),
        "rebase" => rebase_onto(repository, "feature"),
        "edit the start" => {
            let ids = ids("main");
            let steps = vec![
                step(ids[1], RebaseAction::Pick, None),
                step(ids[0], RebaseAction::Pick, Some("Better")),
                step(ids[2], RebaseAction::Fixup, None),
            ];
            rebase(repository, None, steps)
        }
        "remove the start" => {
            // The file of the first remaining commit does not exist without the others.
            let steps = ids("main~2..main").into_iter();
            let steps = steps.map(|id| step(id, RebaseAction::Pick, None));
            rebase(repository, None, steps.collect())
        }
        "copy" => cherry_pick(repository, &ids("main..feature")),
        "reverse" => {
            let mut ids = ids("main~2..main");
            ids.reverse();
            revert(repository, &ids)
        }
        "hard reset" => reset(repository, "feature", ResetMode::Hard),
        "mixed reset" => reset(repository, "feature", ResetMode::Mixed),
        "discard" => discard(&["kept.txt", "shared.txt", "untracked.txt"]),
        "discard lines" => {
            let path = PathBuf::from("shared.txt");
            let target = DiffTarget::Unstaged { path: path.clone() };
            let file = repository.diff(&target, DiffOptions::default()).unwrap();
            Operation::ApplyLines {
                target: PatchTarget::Discard,
                path,
                lines: [(0, 0), (0, 1)].into(),
                fingerprint: file.fingerprint,
                without_undo: false,
            }
        }
        "stash" => Operation::SaveStash {
            message: "Work".to_owned(),
            includes_untracked: true,
        },
        "pop" => Operation::ApplyStash {
            id: repository.stashes().unwrap()[0].id,
            drops: true,
        },
        "delete" => Operation::DeleteBranches {
            names: vec!["feature".to_owned()],
        },
        "continue" => proceed(repository),
        "skip" => skip(repository),
        "abort" => abort(repository),
        _ => panic!("{name}"),
    }
}

/// Starts an app that performs an operation.
fn start(repository: &Repository, name: &str) -> Child {
    let test = "undo::tests::crashes::performs_the_operation_of_another_test";
    Command::new(env::current_exe().unwrap())
        .args(["--exact", "--nocapture", test])
        .env(FOLDER, repository.root())
        .env(OPERATION, name)
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

/// Returns the group of the Git process that the app started last, if it still runs.
fn running_git(repository: &Repository) -> Option<String> {
    let file = repository.git_folder().join("nenrin/git-process");
    let group = format!("-{}", fs::read_to_string(file).ok()?);
    // The signal 0 only checks whether the group has a process.
    send_signal(&group, "-0").then_some(group)
}

/// Sends a signal to a group of processes, and returns whether the group has a process.
fn send_signal(group: &str, name: &str) -> bool {
    let kill = Command::new("/bin/kill")
        .args([name, "--", group])
        .stderr(Stdio::null())
        .status();
    kill.unwrap().success()
}

fn wait_for(description: &str, condition: impl Fn() -> bool) {
    let start = std::time::Instant::now();
    while !condition() {
        assert!(start.elapsed() < TIMEOUT, "{description}");
        thread::sleep(PAUSE);
    }
}

/// Deletes the locks of an ended Git, as its message requests.
fn remove_locks(folder: &Path) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            remove_locks(&path);
        } else if path
            .extension()
            .is_some_and(|extension| extension == "lock")
        {
            fs::remove_file(path).unwrap();
        }
    }
}

/// Performs an operation in a second process. Ends the app when Git reaches the selected
/// point, and returns whether Git reached it.
fn crash(points: &Points, name: &str, crash: Crash) -> bool {
    let repository = points.test.repository();
    let mut app = start(repository, name);
    while !points.is_reached() {
        if let Some(status) = app.try_wait().unwrap() {
            assert!(status.success(), "{name}");
            return false;
        }
        thread::sleep(PAUSE);
    }
    // The app records the process after the start of Git, and Git can be faster.
    wait_for("The app does not record Git", || {
        running_git(repository).is_some()
    });
    app.kill().unwrap();
    app.wait().unwrap();
    match crash {
        Crash::AppAndGit => {
            // A process that starts at the same moment does not receive the signal, so one
            // signal is not enough.
            wait_for("Git does not end", || {
                running_git(repository).is_none_or(|group| !send_signal(&group, "-KILL"))
            });
            remove_locks(repository.git_folder());
        }
        Crash::OnlyApp => {
            let newest = repository.journal().unwrap().remove(0);
            let obstacle = newest.obstacle.unwrap();
            assert!(
                newest.is_unfinished && obstacle.contains("Git still"),
                "{obstacle}"
            );
            let refusal = repository.undo(newest.id, &head(repository)).unwrap_err();
            assert!(matches!(refusal, Error::NotPossible(_)), "{refusal:?}");
            points.go_on();
            wait_for("Git does not end", || running_git(repository).is_none());
        }
    }
    true
}

/// Aborts an operation. If Git ended before it wrote the index, it regards its new files as
/// untracked, and it refuses the abort. The user then deletes the files that Git names.
fn abort_with_new_files(test: &TestRepository) {
    let repository = test.repository();
    while repository.interruption().unwrap().is_some() {
        let step = abort(repository);
        let Err(error) = repository.perform(&step, &Control::default()).result else {
            continue;
        };
        let text = error.to_string();
        let untracked = test.git(&["ls-files", "--others"]);
        let new: Vec<_> = untracked
            .lines()
            .filter(|path| text.contains(path))
            .collect();
        assert!(!new.is_empty(), "{text}");
        for path in new {
            assert_ne!(path, "untracked.txt");
            fs::remove_file(repository.root().join(path)).unwrap();
        }
    }
}

/// Ends the app at many points of an operation. An undo then returns to the state before the
/// operation, and a redo returns to the state after the end of the app. No stash is lost.
/// `prepare` brings the repository into the state in which the operation starts.
/// `keeps_changes` is false for an operation that removes the uncommitted changes on
/// purpose.
fn check(
    points: &Points,
    name: &str,
    kind: Crash,
    keeps_changes: bool,
    prepare: impl Fn(&Repository),
) {
    let (test, repository) = (&points.test, points.test.repository());
    let (before, stashes) = (state_without_stashes(repository), stash_ids(repository));
    let index = test.git(&["write-tree"]);
    for number in kind.points() {
        prepare(repository);
        points.select(number, Ending::Wait);
        let is_reached = crash(points, name, kind);
        points.select(0, Ending::Wait);
        println!("{name}, {kind:?} at the point {number}");
        let newest = || {
            let entries = repository.journal().unwrap().into_iter();
            entries.filter(|entry| !entry.is_undone).collect::<Vec<_>>()
        };
        let entries = newest();
        // Until the end, a merge and a rebase keep the changes in a file of their own.
        if keeps_changes && repository.autostash().unwrap().is_none() {
            points.check_changes(name);
        }
        if repository.interruption().unwrap().is_some() {
            assert!(entries.iter().all(|entry| entry.obstacle.is_some()));
            abort_with_new_files(test);
        }
        match newest().as_slice() {
            [] => {
                // Git stages no changes when it puts them back.
                test.git(&["read-tree", &index]);
                pretty_assert(&state_without_stashes(repository), &before);
            }
            [entry] if entry.is_unfinished => check_restore(repository, &before, &stashes),
            [_] => {
                assert!(!is_reached);
                undo(repository).unwrap();
                pretty_assert(&state_without_stashes(repository), &before);
            }
            entries => panic!("{entries:?}"),
        }
        // The next operation starts with the same stashes.
        while let Some(index) = {
            let current = repository.stashes().unwrap();
            current
                .iter()
                .position(|stash| !stashes.contains(&stash.id))
        } {
            test.git(&["stash", "drop", &format!("stash@{{{index}}}")]);
        }
        assert_eq!(stash_ids(repository), stashes);
        if !is_reached {
            assert!(number > 1, "there are no points");
            break;
        }
    }
}

/// Checks an operation in a repository with uncommitted changes.
fn check_all(name: &str, keeps_changes: bool, prepare: impl Fn(&TestRepository)) {
    for kind in [Crash::AppAndGit, Crash::OnlyApp] {
        let test = changed_branches();
        prepare(&test);
        check(&Points::new(test), name, kind, keeps_changes, |_| {});
    }
}

#[test]
fn a_commit_survives_the_end_of_the_app() {
    for name in ["commit", "amend"] {
        check_all(name, true, |_| {});
    }
}

#[test]
fn a_switch_survives_the_end_of_the_app() {
    check_all("switch", true, |_| {});
}

#[test]
fn a_merge_survives_the_end_of_the_app() {
    for name in ["merge", "squash"] {
        check_all(name, true, |_| {});
    }
}

#[test]
fn a_rebase_survives_the_end_of_the_app() {
    for name in ["rebase", "edit the start"] {
        check_all(name, true, |_| {});
    }
}

#[test]
fn copied_commits_survive_the_end_of_the_app() {
    for name in ["copy", "reverse"] {
        // Git copies commits only without staged changes.
        check_all(name, true, |test| {
            test.git(&["reset"]);
        });
    }
}

#[test]
fn a_reset_survives_the_end_of_the_app() {
    check_all("hard reset", false, |_| {});
    check_all("mixed reset", true, |_| {});
}

#[test]
fn discarded_changes_survive_the_end_of_the_app() {
    check_all("discard", false, |test| test.write("shared.txt", "work\n"));
    check_all("discard lines", true, |test| {
        test.write("shared.txt", "one\n2\n3\n4\n5\n");
    });
}

#[test]
fn stashed_changes_survive_the_end_of_the_app() {
    check_all("stash", true, |_| {});
    check_all("pop", true, |test| {
        test.write("shared.txt", "work\n");
        test.git(&["stash", "push", "--include-untracked"]);
    });
}

#[test]
fn deleted_branches_survive_the_end_of_the_app() {
    check_all("delete", true, |_| {});
}

/// Brings the repository into the state before a step of an interrupted operation. The
/// step that continues needs a resolved conflict.
fn prepare_step(repository: &Repository, name: &str) {
    if name == "continue" {
        fs::write(repository.root().join("shared.txt"), "resolved\n").unwrap();
        let resolution = resolution(repository, &["shared.txt"], Side::Edited);
        done(repository, &resolution);
    }
}

/// Ends the app during a step that follows the first conflict of an operation.
fn check_steps(names: &[&str], first: &str, prepare: impl Fn(&TestRepository)) {
    for name in names {
        for kind in [Crash::AppAndGit, Crash::OnlyApp] {
            let test = two_branches();
            test.commit_file("shared.txt", "1\n2\n3\n4\nV\n", "Change the same line");
            test.commit_file("second.txt", "main\n", "Continue on main");
            test.git(&["config", "merge.autoStash", "true"]);
            add_mixed_changes(&test);
            prepare(&test);
            let first = operation(test.repository(), first);
            check(&Points::new(test), name, kind, true, |repository| {
                interrupted(repository, &first);
                prepare_step(repository, name);
            });
        }
    }
}

#[test]
fn the_steps_of_a_merge_survive_the_end_of_the_app() {
    check_steps(&["continue", "abort"], "merge", |_| {});
}

#[test]
fn the_steps_of_a_rebase_survive_the_end_of_the_app() {
    check_steps(&["continue", "skip", "abort"], "rebase", |_| {});
    check_steps(&["continue"], "remove the start", |_| {});
}

#[test]
fn the_steps_of_a_copy_survive_the_end_of_the_app() {
    check_steps(&["continue", "skip", "abort"], "copy", |test| {
        test.git(&["reset"]);
    });
}

#[test]
fn the_steps_of_patches_survive_the_end_of_the_app() {
    for name in ["continue", "skip", "abort"] {
        for kind in [Crash::AppAndGit, Crash::OnlyApp] {
            let (test, folder) = with_patches();
            check(&Points::new(test), name, kind, true, |repository| {
                apply(repository, &folder);
                prepare_step(repository, name);
            });
        }
    }
}
