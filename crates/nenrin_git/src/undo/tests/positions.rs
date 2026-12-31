//! Tests of the branches that are checked out. Two working trees must not use the same
//! branch, and a branch must not move without the files.

use super::*;

/// How another working tree uses a branch.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Use {
    CheckedOut,
    Rebase,
    RebaseWithPatches,
    Bisection,
}

const USES: [Use; 4] = [
    Use::CheckedOut,
    Use::Rebase,
    Use::RebaseWithPatches,
    Use::Bisection,
];

/// Creates another working tree that uses a branch. The branch conflicts with `side`.
fn use_elsewhere(test: &TestRepository, name: &str, kind: Use) -> PathBuf {
    let path = test.beside("other");
    test.git(&["worktree", "add", &path.to_string_lossy(), name]);
    let git = |arguments: &[&str]| test.repository().git().call(&path, arguments).output();
    match kind {
        Use::CheckedOut => return path,
        Use::Rebase => drop(git(&["rebase", "side"]).unwrap_err()),
        Use::RebaseWithPatches => drop(git(&["rebase", "--apply", "side"]).unwrap_err()),
        Use::Bisection => drop(git(&["bisect", "start", "HEAD", "HEAD~2"]).unwrap()),
    }
    let list = test.git(&["worktree", "list"]);
    assert!(list.contains("(detached HEAD)"), "{list}");
    path
}

/// Creates a repository with three commits on `main` and on `feature`. The branch `side`
/// changes the same file as both.
fn three_branches() -> TestRepository {
    let test = TestRepository::new();
    test.commit_file("file.txt", "start\n", "Start");
    for name in ["side", "feature", "main"] {
        if name != "main" {
            test.git(&["switch", "--create", name, "main"]);
        } else {
            test.git(&["switch", name]);
        }
        test.commit_file("file.txt", &format!("{name}\n"), "Change the file");
        test.commit_file(&format!("{name}.txt"), "new\n", "Add a file");
        if name != "main" {
            test.git(&["switch", "main"]);
        }
    }
    test
}

/// Checks that neither the preview nor a step in the direction changes the repository.
#[track_caller]
fn assert_not_possible(
    repository: &Repository,
    step: fn(&Repository) -> Result<JournalEntry, Error>,
    expected: &str,
) {
    let before = state(repository);
    let Err(Error::NotPossible(text)) = step(repository) else {
        panic!("the step must not be possible");
    };
    assert_eq!(text, expected);
    pretty_assert(&state(repository), &before);
}

#[test]
fn no_step_checks_out_a_branch_that_another_working_tree_uses() {
    for name in ["undo", "restore", "redo"] {
        for kind in USES {
            println!("{name}, {kind:?}");
            let test = three_branches();
            let repository = test.repository();
            let (step, branch) = match name {
                "redo" => (redo as fn(&Repository) -> _, "feature"),
                _ => (undo as fn(&Repository) -> _, "main"),
            };
            if name == "restore" {
                test.perform_unrecorded(&switch("feature"));
            } else {
                done(repository, &switch("feature"));
            }
            if name == "redo" {
                undo(repository).unwrap();
            }
            let path = use_elsewhere(&test, branch, kind);
            let expected = format!("The branch {branch} is checked out in {}", path.display());
            assert_not_possible(repository, step, &expected);
            if name == "restore" {
                let entry = repository.journal().unwrap().remove(0);
                let result = repository.preview_undo(entry.id);
                assert_eq!(result.unwrap_err().to_string(), expected);
            }
            // Git also protects the branch of a missing working tree.
            fs::remove_dir_all(&path).unwrap();
            assert_not_possible(repository, step, &expected);
            test.git(&["worktree", "prune"]);
            step(repository).unwrap();
            assert_eq!(head(repository).branch(), Some(branch));
        }
    }
}

/// The user can return the branch to its commit before the undo does.
#[test]
fn an_undo_checks_a_branch_that_is_already_in_its_place() {
    let test = two_branches();
    let repository = test.repository();
    let start = test.tip("main").to_string();
    test.perform_unrecorded(&merge(repository, "feature", MergeMode::Automatic));
    test.git(&["switch", "feature"]);
    assert!(repository.journal().unwrap()[0].is_unfinished);
    test.git(&["branch", "--force", "main", &start]);
    let path = use_elsewhere(&test, "main", Use::CheckedOut);
    let expected = format!("The branch main is checked out in {}", path.display());
    assert_not_possible(repository, undo, &expected);
}

/// The working tree of the user can bisect the same branch.
#[test]
fn the_own_working_tree_does_not_block_an_undo() {
    let test = three_branches();
    let repository = test.repository();
    done(repository, &switch("feature"));
    test.git(&["switch", "main"]);
    test.git(&["bisect", "start", "HEAD", "HEAD~2"]);
    test.git(&["switch", "feature"]);
    undo(repository).unwrap();
    assert_eq!(head(repository).branch(), Some("main"));
}

#[test]
fn an_undo_does_not_move_the_branch_that_is_checked_out() {
    let test = two_branches();
    let repository = test.repository();
    let tip = test.tip("feature").to_string();
    let names = vec!["feature".to_owned()];
    test.perform_unrecorded(&Operation::DeleteBranches { names });
    test.git(&["switch", "--create", "feature", &tip]);
    test.commit_file("later.txt", "later\n", "Later work");
    let expected = "The branch feature is checked out. Switch to another branch first";
    assert_not_possible(repository, undo, expected);
    let entry = repository.journal().unwrap().remove(0);
    let result = repository.preview_undo(entry.id);
    assert_eq!(result.unwrap_err().to_string(), expected);
    test.git(&["switch", "main"]);
    undo(repository).unwrap();
    assert_eq!(test.tip("feature").to_string(), tip);
}

/// The new commit would turn all files of the branch into staged deletions.
#[test]
fn a_redo_does_not_create_a_branch_that_is_checked_out() {
    let test = two_branches();
    let repository = test.repository();
    done(repository, &create_branch("other"));
    undo(repository).unwrap();
    test.git(&["switch", "--orphan", "other"]);
    let expected = "The branch other is checked out. Switch to another branch first";
    assert_not_possible(repository, redo, expected);
}
