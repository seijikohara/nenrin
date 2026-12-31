//! Tests of an operation that the user ends in a terminal, and then starts again. The undo
//! of the first one would remove the work between both.

use super::*;

/// Creates a repository in which each operation changes one file with a conflict and
/// another file without a conflict.
fn branches_with_conflicts() -> TestRepository {
    let test = TestRepository::new();
    test.write("other.txt", "1\n2\n3\n4\n5\n");
    test.write("kept.txt", "kept\n");
    test.commit_file("file.txt", "start\n", "Start");
    test.git(&["switch", "--create", "feature"]);
    test.write("more.txt", "more\n");
    test.write("other.txt", "1\n2\n3\n4\nfive\n");
    test.commit_file("file.txt", "feature\n", "Change on feature");
    test.commit_file("last.txt", "last\n", "Last on feature");
    test.git(&["switch", "main"]);
    test.write("main.txt", "main\n");
    test.commit_file("file.txt", "main\n", "Change on main");
    test.commit_file("file.txt", "again\n", "Change the same line");
    test
}

/// The operations with their names in a terminal.
const OPERATIONS: [&str; 6] = [
    "merge",
    "cherry-pick",
    "cherry-pick of two commits",
    "revert",
    "revert of two commits",
    "rebase",
];

/// Returns an operation, and the same operation for a terminal.
fn operation(test: &TestRepository, name: &str) -> (Operation, Vec<String>) {
    let repository = test.repository();
    let command = name.split(' ').next().unwrap();
    let ids = |names: &[&str]| names.iter().map(|name| test.tip(name)).collect::<Vec<_>>();
    let (operation, ids) = match name {
        "merge" => (merge(repository, "feature", MergeMode::Automatic), None),
        "rebase" => (rebase_onto(repository, "feature"), None),
        _ => {
            let ids = ids(match name {
                "cherry-pick" => &["feature~1"],
                "cherry-pick of two commits" => &["feature~1", "feature"],
                "revert" => &["main~1"],
                _ => &["main~1", "main"],
            });
            let operation = if command == "revert" {
                revert(repository, &ids)
            } else {
                cherry_pick(repository, &ids)
            };
            (operation, Some(ids))
        }
    };
    let targets = match ids {
        Some(ids) => ids.iter().map(Oid::to_string).collect(),
        None => vec!["feature".to_owned()],
    };
    let command = [command.to_owned()].into_iter().chain(targets);
    (operation, command.collect())
}

/// Starts an operation with a conflict. `ends_early` means that the app ends before it
/// records the result.
fn start(test: &TestRepository, operation: &Operation, ends_early: bool) {
    if ends_early {
        test.perform_unrecorded(operation);
    } else {
        interrupted(test.repository(), operation);
    }
}

/// Starts an operation with a conflict in a terminal.
fn start_in_terminal(test: &TestRepository, command: &[String]) {
    let call = test.repository().call(command);
    call.output().expect_err("the operation has a conflict");
    assert!(test.repository().interruption().unwrap().is_some());
}

#[test]
fn an_operation_at_another_commit_is_not_the_first_one() {
    for name in OPERATIONS {
        for ends_early in [false, true] {
            for (step_name, step) in [("continue", proceed as fn(&_) -> _), ("abort", abort)] {
                println!("{name}, {ends_early}, {step_name}");
                let test = branches_with_conflicts();
                let repository = test.repository();
                let (first, command) = operation(&test, name);
                start(&test, &first, ends_early);
                test.git(&[&command[0], "--abort"]);
                test.commit_file("later.txt", "later\n", "Later work");
                let before = state(repository);
                start_in_terminal(&test, &command);
                test.write("file.txt", "resolved\n");
                test.git(&["add", "file.txt"]);

                assert_eq!(repository.journal().unwrap(), []);
                if step_name == "abort" {
                    done(repository, &step(repository));
                    pretty_assert(&state(repository), &before);
                } else {
                    while repository.interruption().unwrap().is_some() {
                        perform(repository, &step(repository));
                        resolve_next(&test);
                    }
                    let messages = messages(&test, "HEAD");
                    assert!(messages.contains(&"Later work".to_owned()), "{messages:?}");
                    let content = test.read("file.txt").unwrap();
                    assert!(content.starts_with("resolved"), "{content}");
                }
                assert_eq!(repository.journal().unwrap(), []);
                let result = undo(repository);
                assert!(matches!(result, Err(Error::NothingToUndo)), "{result:?}");
                assert_eq!(test.read("later.txt").as_deref(), Some("later\n"));
            }
        }
    }
}

/// The undo would remove the commit of the user. Without the operation in the list, Git
/// itself continues it, and it leaves the commit in the branch.
#[test]
fn a_commit_in_a_terminal_does_not_block_the_next_step() {
    for name in ["cherry-pick of two commits", "revert of two commits"] {
        for (step_name, step) in [("continue", proceed as fn(&_) -> _), ("abort", abort)] {
            println!("{name}, {step_name}");
            let test = branches_with_conflicts();
            let repository = test.repository();
            start(&test, &operation(&test, name).0, true);
            test.write("file.txt", "by hand\n");
            test.git(&["add", "file.txt"]);
            test.git(&["commit", "--message", "By hand"]);
            let _ = repository.journal().unwrap();
            let result = undo(repository);
            assert!(result.is_err(), "{result:?}");
            perform(repository, &step(repository));
            if repository.interruption().unwrap().is_some() {
                resolve_next(&test);
                done(repository, &proceed(repository));
            }
            let messages = messages(&test, "HEAD");
            assert!(messages.contains(&"By hand".to_owned()), "{messages:?}");
            assert_eq!(repository.journal().unwrap(), []);
        }
    }
}

/// Resolves the conflict of a later commit.
fn resolve_next(test: &TestRepository) {
    let repository = test.repository();
    if !repository.unmerged_entries().unwrap().is_empty() {
        // Git would refuse a commit without a change.
        resolve(test, "resolved again\n");
    }
}

/// The same operation at the same commit leads back to the same state.
#[test]
fn an_operation_at_the_same_commit_is_the_first_one() {
    for name in OPERATIONS {
        for ends_early in [false, true] {
            println!("{name}, {ends_early}");
            let test = branches_with_conflicts();
            let repository = test.repository();
            let before = state(repository);
            let (first, command) = operation(&test, name);
            start(&test, &first, ends_early);
            test.git(&[&command[0], "--abort"]);
            start_in_terminal(&test, &command);
            assert_eq!(repository.journal().unwrap().len(), 1);
            resolve(&test, "resolved\n");
            while repository.interruption().unwrap().is_some() {
                perform(repository, &proceed(repository));
                resolve_next(&test);
            }
            let title = &repository.journal().unwrap()[0].title;
            assert!(title.starts_with(&first.title()), "{title}");
            check_steps(repository, &before);
        }
    }
}

/// Git puts the uncommitted changes aside. The undo would restore the changes from the first
/// start, and it would remove the later ones.
#[test]
fn an_operation_with_other_changes_is_not_the_first_one() {
    for name in ["merge", "rebase"] {
        for ends_early in [false, true] {
            for is_changed in [false, true] {
                println!("{name}, {ends_early}, {is_changed}");
                let test = branches_with_conflicts();
                let repository = test.repository();
                test.git(&["config", "merge.autoStash", "true"]);
                test.git(&["config", "rebase.autoStash", "true"]);
                test.write("other.txt", "one\n2\n3\n4\n5\n");
                test.write("untracked.txt", "untracked\n");
                // Git does not put the changes of a hidden file aside.
                test.git(&["update-index", "--skip-worktree", "kept.txt"]);
                test.write("kept.txt", "hidden\n");
                let before = state(repository);
                let (first, command) = operation(&test, name);
                start(&test, &first, ends_early);
                test.git(&[&command[0], "--abort"]);
                pretty_assert(&state(repository), &before);
                if is_changed {
                    test.write("other.txt", "one more\n2\n3\n4\n5\n");
                }
                start_in_terminal(&test, &command);

                let entries = repository.journal().unwrap();
                assert_eq!(entries.len(), usize::from(!is_changed), "{entries:?}");
                resolve(&test, "resolved\n");
                while repository.interruption().unwrap().is_some() {
                    perform(repository, &proceed(repository));
                    resolve_next(&test);
                }
                if is_changed {
                    let result = undo(repository);
                    assert!(matches!(result, Err(Error::NothingToUndo)), "{result:?}");
                    let content = test.read("other.txt");
                    assert_eq!(content.as_deref(), Some("one more\n2\n3\n4\nfive\n"));
                } else {
                    check_steps(repository, &before);
                }
            }
        }
    }
}

/// Git moves the branch before it deletes the name of the other commit.
#[test]
fn a_merge_that_ends_after_its_commit_is_still_the_same() {
    for has_conflict in [false, true] {
        println!("{has_conflict}");
        let test = if has_conflict {
            branches_with_conflicts()
        } else {
            two_branches()
        };
        let repository = test.repository();
        let before = state(repository);
        let first = merge(repository, "feature", MergeMode::Automatic);
        if has_conflict {
            interrupted(repository, &first);
            resolve(&test, "resolved\n");
            test.perform_unrecorded(&proceed(repository));
        } else {
            test.perform_unrecorded(&first);
        }
        let name = repository.git_folder().join("MERGE_HEAD");
        fs::write(name, format!("{}\n", test.tip("feature"))).unwrap();
        let entry = repository.journal().unwrap().remove(0);
        assert!(entry.is_unfinished && entry.obstacle.is_none(), "{entry:?}");
        done(repository, &abort(repository));
        assert_eq!(repository.interruption().unwrap(), None);
        pretty_assert(&state(repository), &before);
    }
}
