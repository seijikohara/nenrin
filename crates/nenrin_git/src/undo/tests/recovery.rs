//! Tests of the state after the app ended during an operation. In contrast to
//! [`super::crashes`], the tests only bring the list of operations back to an earlier state.

use std::process::Command;

use super::*;

fn list_file(repository: &Repository) -> PathBuf {
    repository.git_folder().join("nenrin/journal.json")
}

pub(super) fn newest(repository: &Repository) -> JournalEntry {
    repository.journal().unwrap().remove(0)
}

/// Returns why the undo of the unfinished operation is not possible.
pub(super) fn refusal(repository: &Repository) -> String {
    let before = state(repository);
    assert!(newest(repository).is_unfinished);
    let refusal = undo(repository).unwrap_err();
    pretty_assert(&state(repository), &before);
    assert!(
        newest(repository).is_unfinished,
        "the operation disappeared"
    );
    match refusal {
        Error::ChangedSince(text) => text,
        error => panic!("{error:?}"),
    }
}

#[test]
fn an_unfinished_operation_returns_in_both_directions() {
    for mode in [MergeMode::Automatic, MergeMode::Squash] {
        let test = two_branches();
        test.git(&["config", "merge.autoStash", "true"]);
        add_mixed_changes(&test);
        let repository = test.repository();
        let before = state(repository);
        test.perform_unrecorded(&merge(repository, "feature", mode));
        let entry = newest(repository);
        assert!(entry.is_unfinished);
        assert_eq!(entry.title, "Merge feature into main");
        assert_eq!(entry.obstacle, None);
        assert!(entry.commands[0].starts_with("git merge"), "{entry:?}");
        // The second reading finds the same operation.
        assert_eq!(newest(repository), entry);
        check_steps(repository, &before);
        assert_eq!(repository.journal().unwrap().len(), 1);
    }
}

/// Copies the repository before an operation, and returns the state in which only the list
/// contains the operation.
fn announced(test: &TestRepository, operation: &Operation) -> Repository {
    let copy_folder = |source: &Path, target: &Path| {
        let command = Command::new("/bin/cp")
            .arg("-Rfp")
            .args([source, target])
            .status();
        assert!(command.unwrap().success());
    };
    let folder = test.beside("copy");
    copy_folder(test.repository().root(), &folder);
    let list = test.perform_and_copy_list(operation);
    let copy = Repository::open(test.repository().git(), &folder).unwrap();
    // The list refers to the objects with the state before the operation.
    let objects = test.repository().git_folder().join("objects");
    copy_folder(&objects, copy.git_folder());
    copy.data_folder().unwrap();
    fs::write(list_file(&copy), list).unwrap();
    copy
}

#[test]
fn an_operation_that_did_not_start_is_not_offered() {
    for name in ["switch", "commit", "merge", "discard"] {
        let test = two_branches();
        test.git(&["config", "merge.autoStash", "true"]);
        add_mixed_changes(&test);
        let repository = test.repository();
        let operation = match name {
            "switch" => switch("feature"),
            "commit" => commit(repository, "Work"),
            "merge" => merge(repository, "feature", MergeMode::Automatic),
            _ => discard(&["kept.txt"]),
        };
        let repository = announced(&test, &operation);
        // The user works before the next start of the app.
        fs::write(repository.root().join("main.txt"), "later\n").unwrap();
        let before = state(&repository);
        assert_eq!(repository.journal().unwrap(), []);
        pretty_assert(&state(&repository), &before);
        done(&repository, &create_branch("other"));
        assert_eq!(newest(&repository).title, "Create the branch other");
    }
}

/// The app and Git ended before the commit.
#[test]
fn a_commit_of_the_user_with_the_same_message_is_not_the_result() {
    for (amends, content, options) in [
        (false, "later\n", &["--message=Work"][..]),
        (true, "later\n", &["--message=Work", "--amend"]),
        (true, "staged\n", &["--message=Work"]),
    ] {
        println!("{amends}, {options:?}");
        let test = two_branches();
        test.write("kept.txt", "staged\n");
        test.git(&["add", "kept.txt"]);
        let repository = test.repository();
        let repository = announced(
            &test,
            &if amends {
                amend(repository, "Work")
            } else {
                commit(repository, "Work")
            },
        );
        let folder = repository.root();
        fs::write(folder.join("kept.txt"), content).unwrap();
        test.git_in(folder, &["add", "kept.txt"]);
        test.git_in(folder, &[&["commit"], options].concat());
        let before = state(&repository);
        assert_eq!(repository.journal().unwrap(), []);
        let result = undo(&repository);
        assert!(matches!(result, Err(Error::NothingToUndo)), "{result:?}");
        pretty_assert(&state(&repository), &before);
    }
}

#[test]
fn a_half_written_list_does_not_replace_the_complete_one() {
    let test = two_branches();
    let repository = test.repository();
    done(repository, &create_branch("other"));
    let earlier = repository.journal().unwrap();
    let list = fs::read(list_file(repository)).unwrap();
    let half = |list: &[u8]| list[..list.len() / 2].to_vec();
    let temporary = repository.git_folder().join("nenrin/.tmpAbCdEf");

    // The app ended while it announced the operation. Git did not start.
    fs::write(&temporary, half(&list)).unwrap();
    assert_eq!(repository.journal().unwrap(), earlier);

    // The app ended while it recorded the result.
    let before = state(repository);
    let running = test.perform_and_copy_list(&switch("feature"));
    let complete = fs::read(list_file(repository)).unwrap();
    fs::write(list_file(repository), running).unwrap();
    fs::write(&temporary, half(&complete)).unwrap();
    assert!(newest(repository).is_unfinished);
    undo(repository).unwrap();
    pretty_assert(&state(repository), &before);
}

#[test]
fn an_unfinished_operation_does_not_remove_later_commits() {
    let test = two_branches();
    let repository = test.repository();
    test.perform_unrecorded(&merge(repository, "feature", MergeMode::Automatic));
    test.commit_file("later.txt", "later\n", "Later work");
    let text = refusal(repository);
    assert!(
        text.starts_with("The branch main changed after the operation"),
        "{text}"
    );
}

#[test]
fn an_unfinished_operation_does_not_remove_later_changes_of_files() {
    let test = two_branches();
    let repository = test.repository();
    for operation in [
        switch("feature"),
        merge(repository, "feature", MergeMode::Automatic),
        reset(repository, "feature", ResetMode::Hard),
    ] {
        let before = state(repository);
        test.perform_unrecorded(&operation);
        // The user works before the next start of the app.
        test.write("shared.txt", "later\n");
        let text = refusal(repository);
        assert!(
            text.starts_with("shared.txt changed after the operation"),
            "{text}"
        );
        // The user can also continue after the start.
        test.git(&["restore", "shared.txt"]);
        test.write("run.sh", "later\n");
        let text = refusal(repository);
        assert!(text.starts_with("run.sh changed"), "{text}");
        test.git(&["restore", "run.sh"]);
        // The changes of other files remain.
        test.write("kept.txt", "later\n");
        undo(repository).unwrap();
        assert_eq!(test.read("kept.txt").as_deref(), Some("later\n"));
        test.git(&["restore", "kept.txt"]);
        pretty_assert(&state(repository), &before);
    }
}

#[test]
fn an_unfinished_operation_keeps_later_stashes_and_branches() {
    let test = two_branches();
    let repository = test.repository();
    test.write("kept.txt", "work\n");
    test.git(&["stash", "push"]);
    let id = test.tip("stash@{0}");
    test.perform_unrecorded(&Operation::ApplyStash { id, drops: true });
    test.write("untracked.txt", "later\n");
    test.git(&[
        "stash",
        "push",
        "--include-untracked",
        "--",
        "untracked.txt",
    ]);
    undo(repository).unwrap();
    let stashes = repository.stashes().unwrap();
    assert_eq!(stashes.len(), 2, "{stashes:?}");
    assert!(stashes.iter().any(|stash| stash.id == id));

    let names = vec!["feature".to_owned()];
    test.perform_unrecorded(&Operation::DeleteBranches { names });
    test.git(&["branch", "feature", "main"]);
    let text = refusal(repository);
    assert!(text.starts_with("The branch feature changed"), "{text}");
}

#[test]
fn a_new_operation_keeps_the_way_back() {
    let test = two_branches();
    let repository = test.repository();
    let before = state(repository);
    test.perform_unrecorded(&merge(repository, "feature", MergeMode::Automatic));
    let id = newest(repository).id;
    done(repository, &create_branch("other"));
    let entries = repository.journal().unwrap();
    let titles: Vec<_> = entries.iter().map(|entry| entry.title.as_str()).collect();
    assert_eq!(
        titles,
        ["Create the branch other", "Merge feature into main"]
    );
    assert!(entries.iter().all(|entry| !entry.is_unfinished));
    assert_eq!(entries[1].id, id);
    undo(repository).unwrap();
    undo(repository).unwrap();
    pretty_assert(&state(repository), &before);
}

#[test]
fn a_conflict_after_the_end_of_the_app_waits_for_the_user() {
    let test = conflicting_branches();
    let repository = test.repository();
    let before = state(repository);
    test.perform_unrecorded(&merge(repository, "feature", MergeMode::Automatic));
    let entry = newest(repository);
    assert!(!entry.is_unfinished, "{entry:?}");
    assert!(entry.obstacle.unwrap().contains("Continue or abort"));
    resolve(&test, "resolved\n");
    done(repository, &proceed(repository));
    undo(repository).unwrap();
    pretty_assert(&state(repository), &before);
}

#[test]
fn a_half_finished_step_can_only_be_aborted() {
    let test = conflicting_branches();
    let repository = test.repository();
    let before = state(repository);
    test.perform_unrecorded(&merge(repository, "feature", MergeMode::Automatic));
    // Git wrote a file, but it ended before it wrote the index.
    test.git(&["rm", "--cached", "--quiet", "more.txt"]);
    let entry = newest(repository);
    assert!(entry.is_unfinished && entry.obstacle.is_none(), "{entry:?}");
    let result = repository.perform(&proceed(repository), &Control::default());
    let Err(Error::NotPossible(text)) = result.result else {
        panic!("{result:?}");
    };
    assert_eq!(
        text,
        "Nenrin stopped in the middle of “Merge feature into main”. \
         Abort it to restore the state before it"
    );
    done(repository, &abort(repository));
    assert_eq!(repository.interruption().unwrap(), None);
    pretty_assert(&state(repository), &before);
}

#[test]
fn an_operation_of_another_window_is_not_offered() {
    let test = two_branches();
    let repository = test.repository();
    test.perform_unrecorded(&switch("feature"));
    let lock = repository.lock_journal().unwrap();
    assert!(repository.journal().unwrap().is_empty());
    drop(lock);
    assert!(newest(repository).is_unfinished);
}

#[test]
fn another_step_does_not_skip_the_unfinished_operation() {
    let test = two_branches();
    let repository = test.repository();
    done(repository, &create_branch("other"));
    let other = newest(repository).id;
    undo(repository).unwrap();
    test.perform_unrecorded(&switch("feature"));
    let expected = "“Switch to feature” is the newest operation now";
    for result in [
        repository.undo(other, &head(repository)),
        repository.redo(other, &head(repository)),
    ] {
        let text = outdated(result);
        assert!(text.contains(expected), "{text}");
    }
}

/// The format of the first public version. It has no field for an operation that runs.
#[test]
fn the_list_of_the_first_version_is_readable() {
    let test = two_branches();
    let repository = test.repository();
    let (main, feature) = (test.tip("main"), test.tip("feature"));
    let tree = test.git(&["rev-parse", "main^{tree}"]);
    let position = |id: Oid| format!(r#"{{"branch":"main","commit":"{id}"}}"#);
    let list = format!(
        r#"{{"version":1,"next_id":4,"entries":[{{"id":2,"title":"Create the branch feature",
        "commands":["git branch feature"],"performed_at":{now},"is_undone":false,"change":{{
        "head":null,"refs":{{"refs/heads/feature":{{"before":null,"after":"{feature}"}}}},
        "settings":{{}},"renamed_branch":null,"stashes":null,"index":null,"files":null}}}}],
        "pending":{{"kind":"Merge","identity":"{feature}","attempt":{{"id":3,
        "title":"Merge feature into main","commands":["git merge feature"],"started_at":{now},
        "footprint":{{"refs":[],"stashes":"OnlyAutostash","files":"Checkout"}},
        "before":{{"head":{position},"refs":{{"refs/heads/main":"{main}"}},"settings":{{}},
        "stashes":[],"index":{{"tree":"{tree}","unmerged":[]}},"files":"{tree}"}}}}}}}}"#,
        now = crate::journal::now(),
        position = position(main),
    );
    fs::create_dir_all(list_file(repository).parent().unwrap()).unwrap();
    fs::write(list_file(repository), list).unwrap();
    test.git(&["merge", "--no-commit", "feature"]);
    let titles = |entries: Vec<JournalEntry>| {
        let titles = entries.into_iter().map(|entry| entry.title);
        titles.collect::<Vec<_>>()
    };
    let both = ["Merge feature into main", "Create the branch feature"];
    assert_eq!(titles(repository.journal().unwrap()), both);
    test.git(&["merge", "--abort"]);
    assert_eq!(titles(repository.journal().unwrap()), both[1..]);
    // The same merge at another commit is not the one in the list.
    test.commit_file("later.txt", "later\n", "Later work");
    test.git(&["merge", "--no-commit", "feature"]);
    assert_eq!(titles(repository.journal().unwrap()), both[1..]);
    test.git(&["merge", "--abort"]);
    undo(repository).unwrap();
    assert!(!test.git(&["branch"]).contains("feature"));
}

/// Performs an operation as if the app ended before it recorded the result, and checks
/// that both directions restore the complete state.
fn check_unrecorded(test: &TestRepository, operation: &Operation) {
    let repository = test.repository();
    let before = state(repository);
    test.perform_unrecorded(operation);
    let entry = newest(repository);
    assert!(entry.is_unfinished, "{entry:?}");
    check_steps(repository, &before);
}

#[test]
fn all_other_operations_survive_the_end_of_the_app() {
    let test = two_branches();
    let repository = test.repository();
    test.write("kept.txt", "stash\n");
    test.git(&["stash", "push"]);
    add_mixed_changes(&test);
    let tag = |name: &str, message: &str| Operation::CreateTag {
        name: name.to_owned(),
        target: "feature".to_owned(),
        message: message.to_owned(),
    };
    for operation in [
        reset(repository, "main~1", ResetMode::Soft),
        Operation::RenameBranch {
            from: "main".to_owned(),
            to: "trunk".to_owned(),
        },
        Operation::RenameBranch {
            from: "feature".to_owned(),
            to: "other".to_owned(),
        },
        create_branch("other"),
        Operation::CreateBranch {
            name: "other".to_owned(),
            start: "feature".to_owned(),
            switches: true,
        },
        Operation::SwitchCommit {
            target: "feature~1".to_owned(),
        },
        tag("one", ""),
        tag("two", "The second tag"),
        Operation::DropStash {
            id: test.tip("stash@{0}"),
        },
        Operation::ApplyStash {
            id: test.tip("stash@{0}"),
            drops: false,
        },
    ] {
        if let Operation::ApplyStash { .. } = operation {
            test.git(&["reset", "--hard"]);
        }
        check_unrecorded(&test, &operation);
    }
}

#[test]
fn a_popped_stash_returns_with_its_untracked_files() {
    let test = two_branches();
    test.write("shared.txt", "1\n2\n3\n4\nstash\n");
    test.write("untracked.txt", "untracked\n");
    test.git(&["stash", "push", "--include-untracked"]);
    // Git combines the changes in the stash with the commit.
    test.commit_file("shared.txt", "one\n2\n3\n4\n5\n", "Change the first line");
    let id = test.tip("stash@{0}");
    for drops in [false, true] {
        check_unrecorded(&test, &Operation::ApplyStash { id, drops });
    }
}

#[test]
fn a_pull_survives_the_end_of_the_app() {
    for mode in [PullMode::Merge, PullMode::Rebase] {
        let test = two_branches();
        let repository = test.repository();
        test.add_origin();
        test.git(&["push", "origin", "feature:main"]);
        test.git(&["branch", "--set-upstream-to=origin/main", "main"]);
        test.git(&["fetch", "origin"]);
        test.git(&["config", "merge.autoStash", "true"]);
        test.git(&["config", "rebase.updateRefs", "true"]);
        test.git(&["branch", "earlier", "main"]);
        add_mixed_changes(&test);
        check_unrecorded(&test, &pull(repository, mode));
    }
}
