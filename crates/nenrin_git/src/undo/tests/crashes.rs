//! Tests that end the app while an operation runs. The next reading of the repository
//! must find the operation, and one step must restore the complete state.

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
/// but it takes minutes.
const DISTANCE: usize = 9;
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
        "edit" => {
            let ids = ids("main");
            let steps = vec![
                step(ids[2], RebaseAction::Pick, None),
                step(ids[1], RebaseAction::Pick, Some("Better")),
            ];
            rebase(repository, Some(ids[0]), steps)
        }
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

/// Returns the Git process that the app started last, if it still runs.
fn running_git(repository: &Repository) -> Option<String> {
    let file = repository.git_folder().join("nenrin/git-process");
    let id = fs::read_to_string(file).ok()?;
    let group = format!("-{id}");
    let kill = Command::new("/bin/kill")
        .args(["-0", "--", &group])
        .stderr(Stdio::null())
        .status()
        .unwrap();
    kill.success().then_some(group)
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
    app.kill().unwrap();
    app.wait().unwrap();
    match crash {
        Crash::AppAndGit => {
            if let Some(group) = running_git(repository) {
                Command::new("/bin/kill")
                    .args(["-KILL", "--", &group])
                    .stderr(Stdio::null())
                    .status()
                    .unwrap();
            }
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
        }
    }
    wait_for("Git does not end", || running_git(repository).is_none());
    if crash == Crash::AppAndGit {
        remove_locks(repository.git_folder());
    }
    true
}

/// Ends the app at every point of an operation, and restores the state before it.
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
    let repository = points.test.repository();
    let before = state(repository);
    let index = points.test.git(&["write-tree"]);
    for number in (1..).step_by(DISTANCE) {
        prepare(repository);
        points.select(number, Ending::Wait);
        let is_reached = crash(points, name, kind);
        points.select(0, Ending::Wait);
        let context = format!("{name}, {kind:?} at the point {number}");
        let newest = repository.journal().unwrap().into_iter().next();
        // Until the end, a merge and a rebase keep the changes in a file of their own.
        if keeps_changes && repository.autostash().unwrap().is_none() {
            points.check_changes(&context);
        }
        let after = state(repository);
        if repository.interruption().unwrap().is_some()
            && newest.as_ref().is_none_or(|entry| !entry.is_unfinished)
        {
            done(repository, &abort(repository));
            points.test.git(&["read-tree", &index]);
        } else if name == "abort" && !is_reached {
            // Git stages no changes when it puts them back.
            points.test.git(&["read-tree", &index]);
        } else if state(repository) != before {
            let entry = undo(repository);
            entry.unwrap_or_else(|error| panic!("{context}: {error}\n{newest:?}\n{after}"));
        }
        assert_eq!(repository.interruption().unwrap(), None, "{context}");
        let restored = state(repository);
        assert!(
            restored == before,
            "{context}: {newest:?}\n--- restored\n{restored}\n--- before\n{before}\n--- after\n{after}"
        );
        if !is_reached {
            assert!(number > 1, "there are no points: {context}");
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
    for name in ["rebase", "edit", "edit the start"] {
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
