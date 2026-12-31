//! Tests of the files that existed before an operation, although Git did not track them. An
//! undo must not delete them, even if the user adds them to the index later.

use super::*;

/// The operations that stop at a conflict in `file.txt`.
const OPERATIONS: [&str; 5] = ["merge", "rebase", "pull", "pull with a rebase", "copy"];

/// Returns an operation that stops at a conflict, in a repository of
/// [`conflicting_branches`].
fn conflicting_operation(test: &TestRepository, name: &str) -> Operation {
    let repository = test.repository();
    if name.starts_with("pull") {
        test.add_origin();
        test.git(&["push", "origin", "feature:main"]);
        test.git(&["fetch", "origin"]);
        test.git(&["branch", "--set-upstream-to=origin/main", "main"]);
    }
    match name {
        "merge" => merge(repository, "feature", MergeMode::Automatic),
        "rebase" => rebase_onto(repository, "feature"),
        "pull" => pull(repository, PullMode::Merge),
        "pull with a rebase" => pull(repository, PullMode::Rebase),
        _ => cherry_pick(repository, &[test.tip("feature~1")]),
    }
}

fn stage(paths: &[&str]) -> Operation {
    let paths = paths.iter().map(PathBuf::from).collect();
    Operation::Stage { paths }
}

fn list_file(repository: &Repository) -> PathBuf {
    repository.git_folder().join("nenrin/journal.json")
}

/// Changes the list of operations, as if an earlier version of the app had written it.
fn edit_list(repository: &Repository, edit: impl Fn(&mut serde_json::Value)) {
    let file = list_file(repository);
    let mut list = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    edit(&mut list);
    fs::write(file, list.to_string()).unwrap();
}

fn remove_field(value: &mut serde_json::Value, name: &str) {
    let removed = value.as_object_mut().unwrap().remove(name);
    assert!(removed.is_some(), "{name}");
}

#[test]
fn an_undo_keeps_the_untracked_files_from_before_the_operation() {
    for name in OPERATIONS {
        println!("{name}");
        let test = conflicting_branches();
        let repository = test.repository();
        let operation = conflicting_operation(&test, name);
        test.write("notes.txt", "notes\n");
        test.write("drafts/deep/idea.txt", "idea\n");
        let before = state(repository);
        interrupted(repository, &operation);
        resolve(&test, "resolved\n");
        // The user creates one more file. An undo deletes it, and a redo returns it.
        test.write("later.txt", "later\n");
        let paths = ["notes.txt", "drafts/deep/idea.txt", "later.txt"];
        done(repository, &stage(&paths));
        done(repository, &proceed(repository));
        assert!(test.git(&["ls-files"]).contains("notes.txt"));
        check_steps(repository, &before);
    }
}

#[test]
fn an_undo_keeps_the_latest_content_of_an_untracked_file() {
    let test = conflicting_branches();
    let repository = test.repository();
    test.write("notes.txt", "notes\n");
    let operation = merge(repository, "feature", MergeMode::Automatic);
    interrupted(repository, &operation);
    resolve(&test, "resolved\n");
    test.write("notes.txt", "more notes\n");
    done(repository, &stage(&["notes.txt"]));
    done(repository, &proceed(repository));
    // Neither direction depends on the content of the file.
    test.write("notes.txt", "even more notes\n");
    undo(repository).unwrap();
    assert_eq!(test.git(&["status", "--short"]), "?? notes.txt");
    let content = || test.read("notes.txt").unwrap();
    assert_eq!(content(), "even more notes\n");
    redo(repository).unwrap();
    assert_eq!(content(), "even more notes\n");
    assert_eq!(test.git(&["show", "HEAD:notes.txt"]), "more notes");
}

#[test]
fn an_undo_keeps_an_ignored_file_that_the_user_adds() {
    let test = conflicting_branches();
    let repository = test.repository();
    let exclude = repository.git_folder().join("info/exclude");
    fs::create_dir_all(exclude.parent().unwrap()).unwrap();
    fs::write(exclude, "*.log\nbuild/\n").unwrap();
    test.write("debug.log", "log\n");
    test.write("build/out.bin", "out\n");
    let before = state(repository);
    let operation = merge(repository, "feature", MergeMode::Automatic);
    interrupted(repository, &operation);
    resolve(&test, "resolved\n");
    test.git(&["add", "--force", "debug.log", "build/out.bin"]);
    done(repository, &proceed(repository));
    check_steps(repository, &before);
}

/// On most Macs, both names mean the same file.
#[test]
fn an_undo_keeps_an_untracked_file_whose_name_gets_another_case() {
    let test = conflicting_branches();
    let repository = test.repository();
    test.write("Notes.txt", "notes\n");
    test.write("Drafts/idea.txt", "idea\n");
    let operation = merge(repository, "feature", MergeMode::Automatic);
    interrupted(repository, &operation);
    resolve(&test, "resolved\n");
    let root = repository.root();
    fs::rename(root.join("Notes.txt"), root.join("notes.txt")).unwrap();
    fs::rename(root.join("Drafts"), root.join("drafts")).unwrap();
    done(repository, &stage(&["notes.txt", "drafts/idea.txt"]));
    done(repository, &proceed(repository));
    undo(repository).unwrap();
    assert_eq!(test.read("notes.txt").as_deref(), Some("notes\n"));
    assert_eq!(test.read("drafts/idea.txt").as_deref(), Some("idea\n"));
    assert_eq!(test.git(&["status", "--short"]), "?? drafts/\n?? notes.txt");
}

/// Git can write a file that is in no commit yet: it moves a new file into the new folder.
#[test]
fn an_undo_deletes_a_file_that_git_moved_into_a_renamed_folder() {
    let test = TestRepository::new();
    test.write("old/a.txt", "a\n");
    test.write("old/b.txt", "b\n");
    test.commit_file("file.txt", "start\n", "Start");
    test.git(&["switch", "--create", "feature"]);
    test.write("old/new.txt", "new\n");
    test.write("drafts/new.txt", "new\n");
    test.commit("Add files");
    test.git(&["switch", "main"]);
    test.git(&["mv", "old", "renamed"]);
    test.commit("Rename the folder");
    test.git(&["config", "merge.directoryRenames", "true"]);
    // The folder of the user gets a new file from the other branch.
    test.write("drafts/idea.txt", "idea\n");
    let repository = test.repository();
    let operation = merge(repository, "feature", MergeMode::Automatic);
    round_trip(repository, &operation);
    redo(repository).unwrap();
    assert!(test.read("renamed/new.txt").is_some());
    assert!(test.read("drafts/new.txt").is_some());
}

#[test]
fn a_restore_keeps_the_untracked_files_from_before_the_operation() {
    for commits in [false, true] {
        let test = two_branches();
        let repository = test.repository();
        test.write("notes.txt", "notes\n");
        test.write("drafts/idea.txt", "idea\n");
        let (before, stashes) = (state_without_stashes(repository), stash_ids(repository));
        test.perform_unrecorded(&merge(repository, "feature", MergeMode::Automatic));
        test.write("later.txt", "later\n");
        test.git(&["add", "--all"]);
        if commits {
            test.git(&["commit", "--message", "Notes"]);
        }
        check_restore(repository, &before, &stashes);
    }
}

/// The app ends during a step of the operation. The list is still the one from before.
#[test]
fn a_restore_after_a_step_keeps_the_untracked_files() {
    let test = conflicting_branches();
    let repository = test.repository();
    test.write("notes.txt", "notes\n");
    let (before, stashes) = (state_without_stashes(repository), stash_ids(repository));
    let operation = merge(repository, "feature", MergeMode::Automatic);
    test.perform_unrecorded(&operation);
    resolve(&test, "resolved\n");
    test.git(&["add", "notes.txt"]);
    done(repository, &proceed(repository));
    assert!(repository.journal().unwrap()[0].is_unfinished);
    check_restore(repository, &before, &stashes);
}

/// The first versions of the app did not write which untracked files existed.
#[test]
fn an_operation_that_waited_during_an_update_of_the_app_keeps_all_doubtful_files() {
    for fields in [&["untracked_names"][..], &["untracked_names", "created"]] {
        let test = conflicting_branches();
        let repository = test.repository();
        test.write("notes.txt", "notes\n");
        let before = state(repository);
        interrupted(
            repository,
            &merge(repository, "feature", MergeMode::Automatic),
        );
        edit_list(repository, |list| {
            for field in fields {
                remove_field(&mut list["pending"]["attempt"], field);
            }
        });
        resolve(&test, "resolved\n");
        done(repository, &stage(&["notes.txt"]));
        done(repository, &proceed(repository));
        let after = state(repository);
        undo(repository).unwrap();
        // Without the list of new files, the ones from the merge are doubtful, too.
        let mut left = "?? notes.txt".to_owned();
        if fields.len() == 2 {
            left.insert_str(0, "?? more.txt\n");
        }
        assert_eq!(test.git(&["status", "--short"]), left);
        redo(repository).unwrap();
        pretty_assert(&state(repository), &after);
        undo(repository).unwrap();
        let _ = fs::remove_file(repository.root().join("more.txt"));
        pretty_assert(&state(repository), &before);
    }
}

#[test]
fn the_undo_of_an_operation_from_an_earlier_version_deletes_no_new_file() {
    let test = two_branches();
    let repository = test.repository();
    let before = state(repository);
    done(
        repository,
        &merge(repository, "feature", MergeMode::Automatic),
    );
    edit_list(repository, |list| {
        remove_field(&mut list["entries"][0], "leaves_out_older_files");
    });
    let after = state(repository);
    for _ in 0..2 {
        undo(repository).unwrap();
        let new = ["link", "run.sh", "フォルダー/新しい ファイル.txt"];
        assert_eq!(
            test.git(&["ls-files", "--others", "-z"]),
            new.join("\0") + "\0"
        );
        assert_eq!(test.read("gone.txt").as_deref(), Some("gone\n"));
        redo(repository).unwrap();
        pretty_assert(&state(repository), &after);
    }
    undo(repository).unwrap();
    test.git(&["clean", "--force", "-d"]);
    pretty_assert(&state(repository), &before);

    // The files of a discard are all in the list, so the undo is complete.
    fs::remove_file(repository.root().join("kept.txt")).unwrap();
    let before = state(repository);
    done(repository, &discard(&["kept.txt"]));
    edit_list(repository, |list| {
        remove_field(&mut list["entries"][0], "leaves_out_older_files");
    });
    check_steps(repository, &before);
}

/// Another program starts the application of patches. The list comes from the first step.
#[test]
fn the_undo_of_patches_keeps_a_file_that_no_patch_contains() {
    let (test, folder) = patches::with_patches();
    let repository = test.repository();
    test.write("notes.txt", "notes\n");
    let before = state(repository);
    patches::apply(repository, &folder);
    test.write("shared.txt", "resolved\n");
    // The user continues in the terminal. The next patch has a conflict, too.
    test.git(&["add", "shared.txt", "notes.txt"]);
    let step = Operation::Stage {
        paths: vec!["notes.txt".into()],
    };
    done(repository, &step);
    done(repository, &proceed(repository));
    check_steps(repository, &before);
}

/// Git writes each file of the current commit again when it puts the changes aside, also a
/// file that the user removed only from the index.
#[test]
fn an_undo_returns_the_changes_of_a_file_that_git_does_not_track_any_more() {
    for name in ["save", "save all", "merge", "merge with a conflict"] {
        for is_ignored in [false, true] {
            println!("{name}, {is_ignored}");
            let test = two_branches();
            let repository = test.repository();
            test.git(&["config", "merge.autoStash", "true"]);
            test.commit_file("folder/settings.txt", "old\n", "Add settings");
            test.git(&["rm", "--cached", "kept.txt", "folder/settings.txt"]);
            test.write("kept.txt", "mine\n");
            test.write("folder/settings.txt", "mine\n");
            test.write("main.txt", "mine\n");
            if name.ends_with("conflict") {
                test.write("shared.txt", "1\n2\n3\n4\nmine\n");
            }
            if is_ignored {
                test.write(".git/info/exclude", "kept.txt\nfolder/\n");
            }
            let before = state(repository);
            let is_merge = name.starts_with("merge");
            let operation = if is_merge {
                merge(repository, "feature", MergeMode::Automatic)
            } else {
                Operation::SaveStash {
                    message: "Mine".to_owned(),
                    includes_untracked: name == "save all",
                }
            };
            let result = repository.perform(&operation, &Control::default()).result;
            // Git puts the changes aside, but a merge replaces only ignored files.
            assert_eq!(result.is_err(), is_merge && !is_ignored, "{result:?}");
            assert_eq!(
                stash_ids(repository).len(),
                usize::from(name != "merge" || !is_ignored)
            );
            check_steps(repository, &before);
        }
    }
}
