//! Tests of the state after the app ended during an operation. In contrast to
//! [`super::crashes`], the tests only bring the list of operations back to an earlier state.

use std::process::Command;

use super::{
    identity::{conflict, finish, stacked_branches},
    *,
};
use crate::{MovedReference, ReferenceKind, UndoPreview};

type Step = fn(&Repository) -> Operation;

fn list_file(repository: &Repository) -> PathBuf {
    repository.git_folder().join("nenrin/journal.json")
}

fn newest(repository: &Repository) -> JournalEntry {
    repository.journal().unwrap().remove(0)
}

fn titles(repository: &Repository) -> Vec<String> {
    let entries = repository.journal().unwrap().into_iter();
    entries.map(|entry| entry.title).collect()
}

fn preview(repository: &Repository) -> UndoPreview {
    repository.preview_undo(newest(repository).id).unwrap()
}

fn branch(name: &str, ids: [Option<Oid>; 2], subjects: &[&str]) -> MovedReference {
    MovedReference {
        kind: ReferenceKind::Branch,
        name: name.to_owned(),
        current: ids[0],
        target: ids[1],
        removed_commits: subjects.len(),
        subjects: subjects.iter().map(|text| (*text).to_owned()).collect(),
    }
}

/// Performs an operation as if the app ended before it recorded the result. Checks that both
/// directions restore the complete state.
fn check_unrecorded(test: &TestRepository, operation: &Operation) {
    let repository = test.repository();
    let (before, stashes) = (state_without_stashes(repository), stash_ids(repository));
    test.perform_unrecorded(operation);
    let entry = newest(repository);
    assert!(entry.is_unfinished && entry.obstacle.is_none(), "{entry:?}");
    // The second reading finds the same operation.
    assert_eq!(newest(repository), entry);
    check_restore(repository, &before, &stashes);
}

#[test]
fn an_unfinished_operation_returns_in_both_directions() {
    for mode in [MergeMode::Automatic, MergeMode::Squash] {
        let test = two_branches();
        test.git(&["config", "merge.autoStash", "true"]);
        add_mixed_changes(&test);
        let repository = test.repository();
        check_unrecorded(&test, &merge(repository, "feature", mode));
        let entry = newest(repository);
        assert_eq!(entry.title, "Merge feature into main");
        assert!(entry.commands[0].starts_with("git merge"), "{entry:?}");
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
fn an_operation_without_a_change_is_not_in_the_list() {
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
        let before = state(&repository);
        assert_eq!(repository.journal().unwrap(), []);
        pretty_assert(&state(&repository), &before);
        done(&repository, &create_branch("other"));
        assert_eq!(titles(&repository), ["Create the branch other"]);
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

/// Nothing shows whether the operation or the user made a change. The preview therefore
/// contains all changes, and a redo returns them.
#[test]
fn a_preview_shows_later_work_that_an_undo_removes() {
    let test = two_branches();
    let repository = test.repository();
    let (before, start) = (state_without_stashes(repository), test.tip("main"));
    test.perform_unrecorded(&merge(repository, "feature", MergeMode::Automatic));
    for number in 1..=5 {
        let path = format!("later {number}.txt");
        test.commit_file(&path, "later\n", &format!("Later work {number}"));
    }
    test.write("kept.txt", "later\n");
    test.git(&["add", "kept.txt"]);
    test.write("main.txt", "stash\n");
    test.git(&["stash", "push", "--", "main.txt"]);
    let stashes = stash_ids(repository);
    test.write("new.txt", "new\n");
    test.git(&["branch", "later"]);

    let found = state(repository);
    let mut expected = branch(
        "main",
        [Some(test.tip("main")), Some(start)],
        &[
            "Later work 5",
            "Later work 4",
            "Later work 3",
            "Later work 2",
            "Later work 1",
        ],
    );
    // The merge and the commit on the feature leave the branch, too.
    expected.removed_commits = 7;
    let deleted = [
        "later 1.txt",
        "later 2.txt",
        "later 3.txt",
        "later 4.txt",
        "later 5.txt",
        "link",
        "run.sh",
        "フォルダー/新しい ファイル.txt",
    ];
    let changed = ["gone.txt", "kept.txt", "shared.txt"];
    let expected = UndoPreview {
        references: vec![expected],
        deleted_files: deleted.map(PathBuf::from).to_vec(),
        changed_files: changed.map(PathBuf::from).to_vec(),
        ..UndoPreview::default()
    };
    assert_eq!(preview(repository), expected);
    pretty_assert(&state(repository), &found);

    undo(repository).unwrap();
    // The operation does not know the new branch and the new file, so both stay.
    assert_eq!(test.read("new.txt").as_deref(), Some("new\n"));
    assert!(test.git(&["branch"]).contains("later"));
    assert_eq!(stash_ids(repository), stashes);
    redo(repository).unwrap();
    pretty_assert(&state(repository), &found);
    undo(repository).unwrap();
    test.git(&["branch", "--delete", "--force", "later"]);
    fs::remove_file(repository.root().join("new.txt")).unwrap();
    pretty_assert(&state_without_stashes(repository), &before);
}

#[test]
fn a_preview_shows_another_position() {
    let test = two_branches();
    let repository = test.repository();
    test.write("kept.txt", "work\n");
    let (before, stashes) = (state_without_stashes(repository), stash_ids(repository));
    let main = test.tip("main");
    test.perform_unrecorded(&switch("feature"));
    test.git(&["switch", "--create", "topic"]);
    let topic = test.commit_file("later.txt", "later\n", "Later work");
    let shown = preview(repository);
    let labels = |names: [&str; 2]| Some((names[0].to_owned(), names[1].to_owned()));
    assert_eq!(shown.position, labels(["topic", "main"]));
    // The branch keeps its commits.
    assert_eq!(shown.references, []);
    assert!(shown.deleted_files.contains(&PathBuf::from("later.txt")));
    undo(repository).unwrap();
    assert_eq!(test.tip("topic"), topic);
    test.git(&["branch", "--delete", "--force", "topic"]);
    pretty_assert(&state_without_stashes(repository), &before);

    // Only the position leads to the commits without a branch.
    test.perform_unrecorded(&Operation::SwitchCommit {
        target: "feature".to_owned(),
    });
    let detached = test.commit_file("later.txt", "later\n", "Later work");
    let shown = preview(repository);
    assert_eq!(shown.position, labels([&detached.short(), "main"]));
    let expected = MovedReference {
        kind: ReferenceKind::DetachedHead,
        ..branch("", [Some(detached), Some(main)], &["Later work"])
    };
    assert_eq!(shown.references, [expected]);
    check_restore(repository, &before, &stashes);
}

#[test]
fn a_preview_shows_branches_tags_and_stashes() {
    let test = two_branches();
    let repository = test.repository();
    test.write("kept.txt", "work\n");
    test.git(&["stash", "push"]);
    let id = test.tip("stash@{0}");
    test.perform_unrecorded(&Operation::DropStash { id });
    let shown = preview(repository);
    let expected = UndoPreview {
        stashes: 1,
        ..UndoPreview::default()
    };
    assert_eq!(shown, expected);
    undo(repository).unwrap();
    assert_eq!(stash_ids(repository), [id].into());

    let feature = test.tip("feature");
    let names = vec!["feature".to_owned()];
    test.perform_unrecorded(&Operation::DeleteBranches { names });
    let expected = branch("feature", [None, Some(feature)], &[]);
    assert_eq!(preview(repository).references, [expected]);
    undo(repository).unwrap();

    test.perform_unrecorded(&create_branch("other"));
    // Other names lead to all commits, except to the new one.
    test.git(&["switch", "other"]);
    let other = test.commit_file("later.txt", "later\n", "Later work");
    test.git(&["switch", "main"]);
    let expected = branch("other", [Some(other), None], &["Later work"]);
    assert_eq!(preview(repository).references, [expected]);
    undo(repository).unwrap();

    test.perform_unrecorded(&Operation::CreateTag {
        name: "one".to_owned(),
        target: "feature".to_owned(),
        message: String::new(),
    });
    let expected = MovedReference {
        kind: ReferenceKind::Tag,
        ..branch("one", [Some(feature), None], &[])
    };
    assert_eq!(preview(repository).references, [expected]);
    undo(repository).unwrap();

    test.perform_unrecorded(&Operation::RenameBranch {
        from: "feature".to_owned(),
        to: "better".to_owned(),
    });
    let names = ("better".to_owned(), "feature".to_owned());
    assert_eq!(preview(repository).renamed_branch, Some(names));
}

/// The undo of a new branch cannot leave a working tree without a branch.
#[test]
fn a_new_branch_stays_while_it_is_checked_out() {
    for is_recorded in [true, false] {
        let test = two_branches();
        let repository = test.repository();
        if is_recorded {
            done(repository, &create_branch("other"));
        } else {
            test.perform_unrecorded(&create_branch("other"));
        }
        test.git(&["switch", "other"]);
        let before = state(repository);
        let entry = newest(repository);
        for result in [
            undo(repository).map(drop),
            repository.preview_undo(entry.id).map(drop),
        ] {
            let Err(Error::NotPossible(text)) = result else {
                panic!("{result:?}");
            };
            assert_eq!(
                text,
                "The branch other is checked out. Switch to another branch first"
            );
        }
        pretty_assert(&state(repository), &before);
        test.git(&["switch", "main"]);
        undo(repository).unwrap();
        assert!(!test.git(&["branch"]).contains("other"));
        assert_eq!(newest(repository).is_unfinished, !is_recorded);
    }
}

/// Nenrin protects the work that starts after the first reading.
#[test]
fn a_preview_explains_why_an_undo_is_not_possible() {
    let test = two_branches();
    let repository = test.repository();
    test.perform_unrecorded(&merge(repository, "feature", MergeMode::Automatic));
    let entry = newest(repository);
    test.write("shared.txt", "later\n");
    let before = state(repository);
    let refusal = repository.preview_undo(entry.id).unwrap_err();
    assert!(
        matches!(&refusal, Error::ChangedSince(text) if text.starts_with("shared.txt changed")),
        "{refusal:?}"
    );
    assert_eq!(
        undo(repository).unwrap_err().to_string(),
        refusal.to_string()
    );
    pretty_assert(&state(repository), &before);
    test.git(&["restore", "shared.txt"]);
    test.commit_file("later.txt", "later\n", "Later work");
    let refusal = undo(repository).unwrap_err();
    assert!(
        matches!(&refusal, Error::ChangedSince(text) if text.starts_with("The branch main")),
        "{refusal:?}"
    );
    let refusal = repository.preview_undo(entry.id + 1).unwrap_err();
    assert!(matches!(refusal, Error::Outdated(_)), "{refusal:?}");
}

#[test]
fn an_undo_deletes_no_stash() {
    let test = two_branches();
    let repository = test.repository();
    for content in ["one\n", "two\n", "three\n"] {
        test.write("kept.txt", content);
        test.git(&["stash", "push"]);
    }
    let (before, stashes) = (state(repository), stash_ids(repository));
    let id = test.tip("stash@{1}");
    test.perform_unrecorded(&Operation::ApplyStash { id, drops: true });
    assert_eq!(stash_ids(repository).len(), 2);
    undo(repository).unwrap();
    // The stash returns to its place.
    pretty_assert(&state(repository), &before);
    redo(repository).unwrap();
    test.write("untracked.txt", "later\n");
    let save = [
        "stash",
        "push",
        "--include-untracked",
        "--",
        "untracked.txt",
    ];
    test.git(&save);
    undo(repository).unwrap();
    let all = stash_ids(repository);
    assert_eq!(all.len(), 4);
    assert!(all.is_superset(&stashes));
    // A redo deletes only the stash that the undo returned.
    redo(repository).unwrap();
    assert_eq!(stash_ids(repository), &all - &[id].into());
}

#[test]
fn a_restore_without_a_branch_returns_all_changes() {
    for name in ["stash", "reset"] {
        let test = two_branches();
        let repository = test.repository();
        // The other branch contains the same content as the uncommitted change.
        test.git(&["switch", "--create", "other"]);
        test.commit_file("kept.txt", "mine\n", "The same change");
        test.git(&["switch", "--detach", "main"]);
        test.write("kept.txt", "mine\n");
        test.write("shared.txt", "mine\n");
        let before = state_without_stashes(repository);
        let operation = if name == "stash" {
            Operation::SaveStash {
                message: "Work".to_owned(),
                includes_untracked: true,
            }
        } else {
            reset(repository, "HEAD", ResetMode::Hard)
        };
        test.perform_unrecorded(&operation);
        test.git(&["switch", "other"]);
        assert!(newest(repository).is_unfinished);
        check_restore(repository, &before, &stash_ids(repository));
    }
}

#[test]
fn a_new_operation_keeps_the_way_back() {
    let test = two_branches();
    let repository = test.repository();
    let before = state(repository);
    test.perform_unrecorded(&merge(repository, "feature", MergeMode::Automatic));
    done(repository, &create_branch("other"));
    let entries = repository.journal().unwrap();
    assert_eq!(
        titles(repository),
        ["Create the branch other", "Merge feature into main"]
    );
    assert!(!entries[0].is_unfinished && entries[1].is_unfinished);
    undo(repository).unwrap();
    undo(repository).unwrap();
    pretty_assert(&state(repository), &before);
}

/// How the user ends an operation that waits after the end of the app.
#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    Continue,
    Abort,
    ContinueInTerminal,
    AbortInTerminal,
}

/// Other operations do not remove the unfinished operation, and Git ends it in every way.
#[test]
fn an_unfinished_operation_waits_for_the_end_of_an_interruption() {
    let all = [
        End::Continue,
        End::Abort,
        End::ContinueInTerminal,
        End::AbortInTerminal,
    ];
    for (name, ends) in [
        ("rebase", &all[..]),
        ("merge", &all[..2]),
        ("cherry-pick", &all[..2]),
    ] {
        for &end in ends {
            println!("{name}, {end:?}");
            let test = stacked_branches();
            let repository = test.repository();
            if name != "cherry-pick" {
                test.git(&["config", "merge.autoStash", "true"]);
                test.write("mid.txt", "work\n");
            }
            let (before, stashes) = (state_without_stashes(repository), stash_ids(repository));
            let operation = match name {
                "merge" => merge(repository, "feature", MergeMode::Automatic),
                "rebase" => rebase_onto(repository, "feature"),
                _ => cherry_pick(repository, &[test.tip("feature")]),
            };
            test.perform_unrecorded(&operation);
            let entry = newest(repository);
            assert!(entry.is_unfinished, "{entry:?}");
            let obstacle = entry.obstacle.unwrap();
            assert!(obstacle.contains("Continue or abort it"), "{obstacle}");
            for result in [
                undo(repository).map(drop),
                repository.preview_undo(entry.id).map(drop),
            ] {
                let Err(Error::NotPossible(text)) = result else {
                    panic!("{result:?}");
                };
                assert_eq!(text, obstacle);
            }

            done(repository, &create_branch("other"));
            test.write("new.txt", "new\n");
            let paths = || vec!["new.txt".into()];
            done(repository, &Operation::Stage { paths: paths() });
            done(repository, &Operation::Unstage { paths: paths() });
            fs::remove_file(repository.root().join("new.txt")).unwrap();
            // The app ends again, during an operation without influence on the interruption.
            test.perform_unrecorded(&create_branch("second"));
            assert_eq!(newest(repository).title, entry.title);
            assert_eq!(titles(repository).len(), 3);
            test.write("file.txt", "resolved\n");
            match end {
                End::Continue => {
                    let paths = vec!["file.txt".into()];
                    // The app ends again, during a step of the same operation.
                    test.perform_unrecorded(&Operation::Stage { paths });
                    assert!(newest(repository).is_unfinished);
                    done(repository, &proceed(repository));
                }
                End::Abort => done(repository, &abort(repository)),
                End::ContinueInTerminal => {
                    test.git(&["add", "file.txt"]);
                    test.git(&["-c", "core.editor=true", name, "--continue"]);
                }
                End::AbortInTerminal => drop(test.git(&[name, "--abort"])),
            }
            let entries = repository.journal().unwrap();
            if matches!(end, End::Abort | End::AbortInTerminal) {
                assert_eq!(entries.len(), 2, "{entries:?}");
                assert!(entries.iter().all(|entry| entry.title.contains("branch")));
            } else {
                assert_eq!(entries.len(), 3, "{entries:?}");
                assert_eq!(entries[0].title, entry.title);
                assert!(entries[0].is_unfinished && entries[0].obstacle.is_none());
                undo(repository).unwrap();
            }
            undo(repository).unwrap();
            undo(repository).unwrap();
            pretty_assert(&state_without_stashes(repository), &before);
            assert!(stash_ids(repository).is_superset(&stashes));
        }
    }
}

/// The mark shows that Git still waits for the same operation. The user then sees no
/// question about later work.
#[test]
fn a_step_that_ended_together_with_the_app_belongs_to_its_operation() {
    for name in ["resolve", "stage", "unstage", "discard", "continue"] {
        for (step_name, step) in [("continue", proceed as Step), ("abort", abort)] {
            println!("{name}, {step_name}");
            let test = conflicting_branches();
            test.git(&["branch", "extra", "main"]);
            test.git(&["switch", "extra"]);
            test.commit_file("more.txt", "other\n", "Another conflict");
            let repository = test.repository();
            test.write("other.txt", "work\n");
            let before = state(repository);
            let ids = [test.tip("feature~1"), test.tip("feature")];
            let operation = if name == "continue" {
                test.git(&["restore", "other.txt"]);
                cherry_pick(repository, &ids)
            } else {
                rebase_onto(repository, "feature")
            };
            let before = if name == "continue" {
                state(repository)
            } else {
                before
            };
            interrupted(repository, &operation);
            let title = newest(repository).title;
            if name != "resolve" {
                resolve(&test, "resolved\n");
            }
            test.write("new.txt", "new\n");
            let paths = || vec!["new.txt".into()];
            test.perform_unrecorded(&match name {
                "resolve" => {
                    test.write("file.txt", "resolved\n");
                    resolution(repository, &["file.txt"], Side::Edited)
                }
                "stage" => Operation::Stage { paths: paths() },
                "unstage" => {
                    test.git(&["add", "new.txt"]);
                    Operation::Unstage { paths: paths() }
                }
                "discard" => {
                    test.write("file.txt", "discarded\n");
                    Operation::Discard {
                        paths: vec!["file.txt".into()],
                        without_undo: true,
                    }
                }
                _ => proceed(repository),
            });
            let entry = newest(repository);
            assert_eq!(entry.title, title);
            assert!(
                !entry.is_unfinished && entry.obstacle.is_some(),
                "{entry:?}"
            );
            if name == "stage" {
                test.git(&["reset", "--quiet", "new.txt"]);
            }
            fs::remove_file(repository.root().join("new.txt")).unwrap();
            if step_name == "abort" {
                done(repository, &step(repository));
                assert_eq!(repository.journal().unwrap(), []);
                pretty_assert(&state(repository), &before);
                continue;
            }
            while repository.interruption().unwrap().is_some() {
                if !repository.unmerged_entries().unwrap().is_empty() {
                    test.write("more.txt", "resolved\n");
                    test.git(&["add", "more.txt"]);
                }
                perform(repository, &step(repository));
            }
            let entry = newest(repository);
            assert_eq!(entry.title, title);
            assert!(!entry.is_unfinished, "{entry:?}");
            check_steps(repository, &before);
        }
    }
}

/// The app can end while Git completes a step. An abort then does not always lead to the
/// state before the operation, although Git still waits.
#[test]
fn an_abort_after_an_early_end_has_a_way_back() {
    for name in ["commit", "changes in no file", "changes in two places"] {
        println!("{name}");
        let test = stacked_branches();
        let repository = test.repository();
        test.git(&["config", "merge.autoStash", "true"]);
        test.write("staged.txt", "work\n");
        test.git(&["add", "staged.txt"]);
        let (before, stashes) = (state_without_stashes(repository), stash_ids(repository));
        let operation = if name == "changes in two places" {
            rebase_onto(repository, "feature")
        } else {
            merge(repository, "feature", MergeMode::Automatic)
        };
        interrupted(repository, &operation);
        test.write("file.txt", "resolved\n");
        let paths = vec!["file.txt".into()];
        test.perform_unrecorded(&Operation::Stage { paths });
        match name {
            // Git created the commit, but it did not delete its own files.
            "commit" => {
                let tree = test.git(&["write-tree"]);
                let parents = ["-p", "HEAD", "-p", "feature", "-m", "Merge"];
                let commit = [&["commit-tree", &tree], &parents[..]].concat();
                let id = test.git(&commit);
                test.git(&["update-ref", "HEAD", &id]);
            }
            // Git deleted the name of the changes before it put them back.
            "changes in no file" => {
                fs::remove_file(repository.git_folder().join("MERGE_AUTOSTASH")).unwrap();
            }
            // Git put the changes back, but it did not delete their name.
            _ => test.write("staged.txt", "work\n"),
        }
        assert!(newest(repository).obstacle.is_some());
        done(repository, &abort(repository));
        let entry = newest(repository);
        assert!(entry.is_unfinished && entry.obstacle.is_none(), "{entry:?}");
        check_restore(repository, &before, &stashes);
    }
}

#[test]
fn an_unfinished_operation_does_not_block_the_steps() {
    for edits_early in [true, false] {
        let test = TestRepository::new();
        let repository = test.repository();
        test.write("other.txt", "1\n2\n3\n4\n5\n6\n7\n");
        test.commit_file("file.txt", "start\n", "Start");
        test.git(&["switch", "--create", "feature"]);
        test.commit_file("file.txt", "feature\n", "Feature");
        test.git(&["switch", "main"]);
        test.write("other.txt", "1\n2\n3\n4\n5\n6\nseven\n");
        test.commit_file("file.txt", "main\n", "Main");
        let (before, stashes) = (state_without_stashes(repository), stash_ids(repository));
        test.perform_unrecorded(&rebase_onto(repository, "feature"));
        if edits_early {
            test.write("other.txt", "1\n2\nuser\n4\n5\n6\nseven\n");
        }
        newest(repository);
        test.write("file.txt", "resolved\n");
        test.git(&["add", "--all"]);
        done(repository, &proceed(repository));
        assert!(newest(repository).is_unfinished);
        check_restore(repository, &before, &stashes);
    }
}

/// The user aborts the rebase, moves a branch in the middle of it, and starts it again.
#[test]
fn a_preview_shows_later_commits_on_other_branches() {
    let test = stacked_branches();
    let repository = test.repository();
    test.git(&["config", "rebase.updateRefs", "true"]);
    let (before, stashes) = (state_without_stashes(repository), stash_ids(repository));
    let mid = test.tip("mid");
    test.perform_unrecorded(&rebase_onto(repository, "feature"));
    test.git(&["rebase", "--abort"]);
    test.git(&["switch", "mid"]);
    test.commit_file("later.txt", "later\n", "Later work");
    test.git(&["switch", "main"]);
    conflict(&test, repository.root(), &["rebase", "feature"]);
    finish(&test);
    let shown = preview(repository).references;
    let expected = branch("mid", [Some(test.tip("mid")), Some(mid)], &["Later work"]);
    assert!(shown.contains(&expected), "{shown:?}");
    assert_eq!(shown[0].name, "main");
    check_restore(repository, &before, &stashes);
}

/// Git moves the branch before it deletes the name of the other commit.
#[test]
fn a_merge_can_end_between_its_commit_and_its_cleanup() {
    let test = two_branches();
    let repository = test.repository();
    let (before, stashes) = (state_without_stashes(repository), stash_ids(repository));
    test.perform_unrecorded(&merge(repository, "feature", MergeMode::Automatic));
    let name = repository.git_folder().join("MERGE_HEAD");
    fs::write(name, format!("{}\n", test.tip("feature"))).unwrap();
    assert!(newest(repository).obstacle.is_some());
    done(repository, &abort(repository));
    let entry = newest(repository);
    assert!(entry.is_unfinished && entry.obstacle.is_none(), "{entry:?}");
    check_restore(repository, &before, &stashes);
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

/// A process that another thread starts has a copy of each open file until its program runs.
#[test]
fn a_starting_process_does_not_keep_the_lock() {
    let test = two_branches();
    let repository = test.repository();
    test.perform_unrecorded(&switch("feature"));
    let lock = repository.lock_journal().unwrap();
    let copy = lock.0.try_clone().unwrap();
    drop(lock);
    assert!(newest(repository).is_unfinished);
    drop(copy);
}

#[test]
fn another_step_does_not_skip_the_unfinished_operation() {
    let test = two_branches();
    let repository = test.repository();
    done(repository, &create_branch("other"));
    let other = newest(repository).id;
    test.perform_unrecorded(&switch("feature"));
    let text = outdated(repository.undo(other, &head(repository)));
    let expected = "“Switch to feature” is the newest operation now";
    assert!(text.contains(expected), "{text}");
    undo(repository).unwrap();
    undo(repository).unwrap();
    // The next operation removes the steps that are undone.
    test.perform_unrecorded(&switch("feature"));
    let result = repository.redo(other, &head(repository));
    assert!(matches!(result, Err(Error::NothingToUndo)), "{result:?}");
}

/// The format of the first public version. It has no fields for an operation that runs, and
/// for the mark of an interrupted operation.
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
    // Nothing shows whether the merge is the one in the list.
    test.git(&["merge", "--no-commit", "feature"]);
    assert_eq!(titles(repository), ["Create the branch feature"]);
    assert!(newest(repository).obstacle.is_some());
    test.git(&["merge", "--abort"]);
    let entry = newest(repository);
    assert!(
        !entry.is_unfinished && entry.obstacle.is_none(),
        "{entry:?}"
    );
    undo(repository).unwrap();
    assert!(!test.git(&["branch"]).contains("feature"));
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

#[test]
fn an_unreadable_result_blocks_new_operations() {
    let test = two_branches();
    let repository = test.repository();
    let (before, stashes) = (state_without_stashes(repository), stash_ids(repository));
    test.perform_unrecorded(&merge(repository, "feature", MergeMode::Automatic));
    let file = repository.root().join("shared.txt");
    let set_mode = |mode| fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
    set_mode(0o000);
    let obstacle = newest(repository).obstacle.unwrap();
    let start = "Nenrin cannot read the result. Solve the following problem, and try again: ";
    assert!(obstacle.starts_with(start), "{obstacle}");
    assert!(obstacle.contains("shared.txt"), "{obstacle}");
    let result = repository.perform(&create_branch("other"), &Control::default());
    let Err(Error::NotPossible(text)) = result.result else {
        panic!("{result:?}");
    };
    let start = format!("No operation can start after “Merge feature into main”. {start}");
    assert!(text.starts_with(&start), "{text}");
    assert!(!test.git(&["branch"]).contains("other"));
    set_mode(0o644);
    assert!(newest(repository).is_unfinished);
    check_restore(repository, &before, &stashes);
}

/// Git deletes the objects without a name, for example the commit of a popped stash.
#[test]
fn a_lost_state_does_not_block_new_operations() {
    for (name, reads_before) in [
        ("pop the stash", false),
        ("squash", true),
        ("rebase", false),
    ] {
        println!("{name}, {reads_before}");
        let test = two_branches();
        let repository = test.repository();
        match name {
            "pop the stash" => {
                test.write("shared.txt", "stash\n");
                test.git(&["stash", "push"]);
                let id = test.tip("stash@{0}");
                test.write("kept.txt", "work\n");
                test.perform_unrecorded(&Operation::ApplyStash { id, drops: true });
            }
            "rebase" => {
                test.write("kept.txt", "work\n");
                test.perform_unrecorded(&rebase_onto(repository, "feature"));
            }
            _ => {
                test.write("kept.txt", "work\n");
                test.perform_unrecorded(&merge(repository, "feature", MergeMode::Squash));
            }
        }
        if reads_before {
            assert_eq!(newest(repository).obstacle, None);
        }
        test.git(&["reflog", "expire", "--expire=now", "--all"]);
        test.git(&["gc", "--quiet", "--prune=now"]);
        let entry = newest(repository);
        assert!(entry.is_unfinished);
        assert_eq!(entry.obstacle.as_deref(), Some(OBJECTS_ARE_MISSING));
        for result in [
            undo(repository).map(drop),
            repository.preview_undo(entry.id).map(drop),
        ] {
            let Err(Error::NotPossible(text)) = result else {
                panic!("{result:?}");
            };
            assert_eq!(text, OBJECTS_ARE_MISSING);
        }
        let content = test.read("shared.txt");
        done(repository, &create_branch("other"));
        assert_eq!(titles(repository)[0], "Create the branch other");
        assert_eq!(test.read("shared.txt"), content);
    }
}

/// Only the list of operations refers to the changes that Git put aside.
#[test]
fn a_lost_autostash_does_not_block_new_operations() {
    let test = two_branches();
    let repository = test.repository();
    test.commit_file("shared.txt", "main\n", "Change the file on main");
    test.write("kept.txt", "work\n");
    let (before, stashes) = (state_without_stashes(repository), stash_ids(repository));
    let rebase = rebase_onto(repository, "feature");
    let result = repository.perform(&rebase, &Control::default()).result;
    assert!(matches!(result, Ok(Outcome::Interrupted(_))), "{result:?}");
    let id = repository.autostash().unwrap().unwrap();
    test.perform_unrecorded(&abort(repository));
    assert_eq!(test.read("kept.txt").as_deref(), Some("work\n"));
    test.git(&["commit", "--all", "--message=Work"]);
    test.git(&["reflog", "expire", "--expire=now", "--all"]);
    test.git(&["gc", "--quiet", "--prune=now"]);
    assert!(!repository.missing_objects(&[id].into()).unwrap().is_empty());

    let entry = newest(repository);
    assert!(entry.is_unfinished, "{entry:?}");
    assert_eq!(entry.obstacle, None, "the commit contains the changes");
    round_trip(repository, &create_branch("other"));
    check_restore(repository, &before, &stashes);
}
