//! Tests of the operations without a record of the files that ended together with the app.
//! Only a known commit shows that the files on the disk belong to the current position.

use super::*;
use crate::UndoPreview;

const UNKNOWN_COMMIT: &str = "The current commit is not the result of the operation, and Nenrin \
                              recorded no files. Find the previous commit with `git reflog`";

type Create = fn(&Repository) -> Operation;

/// The operations that change the commit and the index, but no file.
const OPERATIONS: [Create; 5] = [
    |repository| commit(repository, "Mine"),
    |repository| amend(repository, "Mine"),
    |repository| reset(repository, "HEAD~1", ResetMode::Soft),
    |repository| reset(repository, "HEAD~1", ResetMode::Mixed),
    |repository| reset(repository, "feature", ResetMode::Mixed),
];

fn newest(repository: &Repository) -> JournalEntry {
    let mut entries = repository.journal().unwrap().into_iter();
    entries.find(|entry| !entry.is_undone).unwrap()
}

/// Creates a repository with two commits on `main`, and with staged changes.
fn staged_changes() -> TestRepository {
    let test = two_branches();
    test.commit_file("main.txt", "main\n", "Work on main");
    test.write("kept.txt", "mine\n");
    test.git(&["add", "kept.txt"]);
    test.write("kept.txt", "later\n");
    test
}

/// Checks that all functions refuse the way back with the same reason.
fn check_refusal(repository: &Repository) {
    let found = state(repository);
    let entry = newest(repository);
    assert!(entry.is_unfinished, "{entry:?}");
    assert_eq!(entry.obstacle.as_deref(), Some(UNKNOWN_COMMIT));
    for result in [
        undo(repository).map(drop),
        repository.preview_undo(entry.id).map(drop),
    ] {
        let Err(Error::NotPossible(text)) = result else {
            panic!("{result:?}");
        };
        assert_eq!(text, UNKNOWN_COMMIT);
    }
    pretty_assert(&state(repository), &found);
}

#[test]
fn another_commit_after_an_early_end_has_no_way_back() {
    let [commit, amend, soft, mixed, to_feature] = OPERATIONS;
    let cases: [(Create, &[&[&str]]); 9] = [
        (commit, &[&["switch", "--force", "feature"]]),
        (commit, &[&["reset", "--hard"], &["merge", "feature"]]),
        (commit, &[&["commit", "--allow-empty", "--message=Later"]]),
        (commit, &[&["switch", "--detach"]]),
        (amend, &[&["reset", "--hard", "feature"]]),
        (soft, &[&["reset", "--hard"], &["merge", "feature"]]),
        (soft, &[&["commit", "--message=Later"]]),
        (mixed, &[&["switch", "--force", "feature"]]),
        // The commit is correct, but the branch differs.
        (to_feature, &[&["switch", "--force", "feature"]]),
    ];
    for (create, commands) in cases {
        let test = staged_changes();
        let repository = test.repository();
        test.perform_unrecorded(&create(repository));
        for arguments in commands {
            test.git(arguments);
        }
        check_refusal(repository);
    }
}

#[test]
fn an_operation_without_a_way_back_blocks_only_the_older_ones() {
    let test = staged_changes();
    let repository = test.repository();
    test.perform_unrecorded(&commit(repository, "Mine"));
    test.git(&["switch", "--force", "feature"]);
    // The start of the next operation finds the result.
    done(repository, &create_branch("next"));
    let entries = repository.journal().unwrap();
    let obstacles: Vec<_> = entries.iter().map(|it| it.obstacle.as_deref()).collect();
    assert_eq!(obstacles, [None, Some(UNKNOWN_COMMIT)]);
    undo(repository).unwrap();
    check_refusal(repository);
    redo(repository).unwrap();
    assert!(test.git(&["branch"]).contains("next"));
}

/// The commit has the correct parent. Its content shows that the user made it.
#[test]
fn a_commit_with_other_content_has_no_way_back() {
    for creates in [commit, amend] {
        let test = staged_changes();
        let repository = test.repository();
        let start = test.tip("HEAD");
        test.perform_unrecorded(&creates(repository, "Mine"));
        test.git(&["reset", "--soft", &start.to_string()]);
        let operation = creates(repository, "Other");
        let is_amended = matches!(operation, Operation::Commit { amends: true, .. });
        test.git(&["add", "kept.txt"]);
        let amends = is_amended.then_some("--amend");
        let arguments = ["commit", "--message=Other"].into_iter().chain(amends);
        test.git(&arguments.collect::<Vec<_>>());
        check_refusal(repository);
    }
}

/// Nothing shows whether the hook or the user made the difference.
#[test]
fn a_commit_that_a_hook_changes_has_no_way_back() {
    let test = staged_changes();
    let repository = test.repository();
    let hook = repository.git_folder().join("hooks/pre-commit");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, "#!/bin/sh\ngit add kept.txt\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    test.perform_unrecorded(&commit(repository, "Mine"));
    assert_eq!(test.git(&["show", "HEAD:kept.txt"]).trim(), "later");
    check_refusal(repository);
}

#[test]
fn the_result_of_an_operation_has_a_way_back() {
    for create in OPERATIONS {
        for is_detached in [false, true] {
            let test = staged_changes();
            if is_detached {
                test.git(&["switch", "--detach"]);
            }
            let repository = test.repository();
            let before = state_without_stashes(repository);
            test.perform_unrecorded(&create(repository));
            assert_eq!(newest(repository).obstacle, None);
            check_restore(repository, &before, &BTreeSet::new());
        }
    }
}

#[test]
fn the_first_commit_and_a_merge_have_a_way_back() {
    let test = TestRepository::new();
    let repository = test.repository();
    test.write("a.txt", "one\n");
    test.git(&["add", "a.txt"]);
    // With the same message, both commits would be the same in the same second. The amending
    // would then change nothing.
    for (creates, message) in [commit, amend].into_iter().zip(["First", "Second"]) {
        let before = state_without_stashes(repository);
        test.perform_unrecorded(&creates(repository, message));
        check_restore(repository, &before, &BTreeSet::new());
        redo(repository).unwrap();
    }

    let test = staged_changes();
    let repository = test.repository();
    test.git(&["reset", "--hard"]);
    test.git(&["merge", "feature"]);
    test.write("kept.txt", "mine\n");
    test.git(&["add", "kept.txt"]);
    let before = state_without_stashes(repository);
    test.perform_unrecorded(&amend(repository, "Merge"));
    check_restore(repository, &before, &BTreeSet::new());
}

/// The app can end before Git moves the commit. The files then belong to the position.
#[test]
fn a_position_without_a_change_has_a_way_back() {
    for create in OPERATIONS {
        let test = staged_changes();
        let repository = test.repository();
        let before = state_without_stashes(repository);
        let start = test.tip("HEAD").to_string();
        test.perform_unrecorded(&create(repository));
        test.git(&["reset", "--soft", &start]);
        test.git(&["add", "main.txt", "kept.txt"]);
        test.write("main.txt", "main\n");
        check_restore(repository, &before, &BTreeSet::new());
    }
}

#[test]
fn a_preview_separates_the_kinds_of_files() {
    let test = two_branches();
    let repository = test.repository();
    test.write("notes.txt", "notes\n");
    test.perform_unrecorded(&merge(repository, "feature", MergeMode::Automatic));
    test.write("kept.txt", "later\n");
    test.commit_file("notes.txt", "notes\n", "Add the notes");
    let paths = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
    let shown = repository.preview_undo(newest(repository).id).unwrap();
    let UndoPreview {
        deleted_files,
        changed_files,
        staged_files,
        ..
    } = shown;
    let deleted = ["link", "run.sh", "フォルダー/新しい ファイル.txt"];
    assert_eq!(deleted_files, paths(&deleted));
    assert_eq!(
        changed_files,
        paths(&["gone.txt", "kept.txt", "shared.txt"])
    );
    assert_eq!(staged_files, paths(&["notes.txt"]));
    undo(repository).unwrap();
    assert_eq!(test.read("notes.txt").as_deref(), Some("notes\n"));
}
