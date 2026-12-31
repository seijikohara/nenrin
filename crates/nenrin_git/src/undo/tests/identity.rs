//! Tests of the facts that connect a change of the repository to an operation. Without such
//! a fact, the change comes from the user, and an undo leaves it alone.

use super::*;
use crate::snapshot::{FileFootprint, Footprint, StashFootprint, branch_ref};

/// Creates a repository in which `main` and `feature` conflict in `file.txt`. The branch
/// `mid` is in the middle of the commits on `main`.
pub(super) fn stacked_branches() -> TestRepository {
    let test = TestRepository::new();
    test.commit_file("file.txt", "start\n", "Start");
    test.git(&["switch", "--create", "feature"]);
    test.commit_file("file.txt", "feature\n", "Feature");
    test.git(&["switch", "main"]);
    test.commit_file("mid.txt", "mid\n", "Mid");
    test.git(&["branch", "mid"]);
    test.commit_file("file.txt", "main\n", "Main");
    test
}

/// Resolves the conflict in `file.txt`, and continues.
pub(super) fn finish(test: &TestRepository) {
    test.write("file.txt", "resolved\n");
    test.git(&["add", "file.txt"]);
    done(test.repository(), &proceed(test.repository()));
}

/// Runs a command of Git that ends with a conflict.
pub(super) fn conflict(test: &TestRepository, folder: &Path, arguments: &[&str]) {
    let call = test.repository().git().call(folder, arguments);
    call.output().unwrap_err();
}

#[test]
fn an_undo_keeps_later_commits_on_other_branches() {
    let test = stacked_branches();
    let repository = test.repository();
    test.git(&["config", "rebase.updateRefs", "true"]);
    interrupted(repository, &rebase_onto(repository, "feature"));
    test.git(&["rebase", "--abort"]);
    test.git(&["switch", "mid"]);
    test.commit_file("later.txt", "later\n", "Later work");
    test.git(&["switch", "main"]);
    conflict(&test, repository.root(), &["rebase", "feature"]);
    finish(&test);
    let found = test.tip("mid");
    assert!(matches!(undo(repository), Err(Error::NothingToUndo)));
    assert_eq!(test.tip("mid"), found);
}

#[test]
fn an_operation_that_starts_again_on_another_branch_is_another_one() {
    for name in ["merge", "rebase"] {
        let test = stacked_branches();
        let repository = test.repository();
        let operation = if name == "merge" {
            merge(repository, "feature", MergeMode::Automatic)
        } else {
            rebase_onto(repository, "feature")
        };
        interrupted(repository, &operation);
        test.git(&[name, "--abort"]);
        test.git(&["switch", "--create", "topic"]);
        conflict(&test, repository.root(), &[name, "feature"]);
        assert_eq!(repository.journal().unwrap(), [], "{name}");
        finish(&test);
        assert!(
            matches!(undo(repository), Err(Error::NothingToUndo)),
            "{name}"
        );
    }
}

#[test]
fn an_interrupted_operation_without_a_mark_counts_as_another_one() {
    let test = stacked_branches();
    let repository = test.repository();
    interrupted(
        repository,
        &merge(repository, "feature", MergeMode::Automatic),
    );
    let list = repository.git_folder().join("nenrin/journal.json");
    let text = fs::read_to_string(&list).unwrap();
    let mut journal: serde_json::Value = serde_json::from_str(&text).unwrap();
    // The first versions of the app wrote another field in place of the mark.
    let pending = journal["pending"].as_object_mut().unwrap();
    assert!(pending.remove("mark").unwrap().is_object());
    pending.insert(
        "identity".to_owned(),
        test.tip("feature").to_string().into(),
    );
    fs::write(&list, journal.to_string()).unwrap();
    assert_eq!(repository.journal().unwrap(), []);
    finish(&test);
    assert_eq!(repository.journal().unwrap(), []);
}

#[test]
fn an_undo_keeps_the_stash_of_another_rebase() {
    let test = stacked_branches();
    let repository = test.repository();
    interrupted(
        repository,
        &merge(repository, "feature", MergeMode::Automatic),
    );
    let other = test.beside("other");
    let path = other.to_string_lossy();
    test.git(&["worktree", "add", &path, "-b", "side", "main~1"]);
    fs::write(other.join("file.txt"), "valuable\n").unwrap();
    // The rebase ends, but the changes conflict with the new content.
    let call = repository
        .git()
        .call(&other, ["rebase", "--autostash", "feature"]);
    call.output().unwrap();
    let stashes = test.git(&["stash", "list", "--format=%H %gs"]);
    assert!(stashes.ends_with(" autostash"), "{stashes}");
    finish(&test);
    undo(repository).unwrap();
    assert_eq!(test.git(&["stash", "list", "--format=%H %gs"]), stashes);
}

#[test]
fn an_undo_keeps_a_stash_of_an_earlier_rebase_in_the_same_working_tree() {
    let test = stacked_branches();
    let repository = test.repository();
    interrupted(repository, &rebase_onto(repository, "feature"));
    test.git(&["rebase", "--abort"]);
    test.git(&["switch", "--create", "side", "main~1"]);
    test.write("file.txt", "valuable\n");
    // The rebase ends, but the changes conflict with the new content.
    test.git(&["rebase", "--autostash", "feature"]);
    test.git(&["reset", "--hard"]);
    test.git(&["switch", "main"]);
    let stashes = test.git(&["stash", "list", "--format=%H %gs"]);
    assert!(stashes.ends_with(" autostash"), "{stashes}");
    test.write("mid.txt", "changed\n");
    let before = state(repository);
    interrupted(repository, &rebase_onto(repository, "feature"));
    finish(&test);
    check_steps(repository, &before);
}

#[test]
fn an_undo_removes_the_stash_of_its_own_operation() {
    // The changes conflict with the resolved file.
    let test = stacked_branches();
    let repository = test.repository();
    test.write("mid.txt", "changed\n");
    let before = state(repository);
    interrupted(repository, &rebase_onto(repository, "feature"));
    test.write("mid.txt", "resolved\n");
    test.write("file.txt", "resolved\n");
    test.git(&["add", "mid.txt", "file.txt"]);
    interrupted(repository, &proceed(repository));
    assert_eq!(test.git(&["stash", "list", "--format=%gs"]), "autostash");
    check_steps(repository, &before);
}

#[test]
fn a_branch_without_a_reflog_stays_after_the_undo_of_a_rebase() {
    for has_reflog in [true, false] {
        let test = stacked_branches();
        let repository = test.repository();
        test.git(&["config", "rebase.updateRefs", "true"]);
        if !has_reflog {
            test.git(&["config", "core.logAllRefUpdates", "false"]);
            fs::remove_file(repository.git_folder().join("logs/refs/heads/mid")).unwrap();
        }
        let start = [test.tip("main"), test.tip("mid")];
        interrupted(repository, &rebase_onto(repository, "feature"));
        finish(&test);
        let end = [test.tip("main"), test.tip("mid")];
        assert_ne!(end[0], start[0]);
        assert_ne!(end[1], start[1]);
        undo(repository).unwrap();
        assert_eq!(test.tip("main"), start[0]);
        assert_eq!(test.tip("mid"), if has_reflog { start[1] } else { end[1] });
        redo(repository).unwrap();
        assert_eq!([test.tip("main"), test.tip("mid")], end);
    }
}

#[test]
fn only_the_reflog_connects_other_branches_to_a_rebase() {
    let test = stacked_branches();
    let repository = test.repository();
    test.git(&["config", "rebase.updateRefs", "true"]);
    test.git(&["reset", "--hard", "HEAD~1"]);
    test.git(&["branch", "upper"]);
    test.commit_file("upper.txt", "upper\n", "Upper");
    let footprint = Footprint {
        refs: ["mid", "upper"].map(branch_ref).into(),
        stashes: StashFootprint::OnlyAutostash,
        files: FileFootprint::None,
    };
    let capture = || repository.capture(&footprint.files, &[], None).unwrap();
    let before = capture();
    test.git(&["rebase", "feature"]);
    let mut after = capture();
    let moved = after.refs.clone();
    assert_ne!(moved[&branch_ref("mid")], before.refs[&branch_ref("mid")]);
    repository
        .keep_other_moves(&before, &mut after, &footprint)
        .unwrap();
    assert_eq!(after.refs, moved);

    // The user moves one branch, and the previous value of the other one was different.
    test.git(&["branch", "--force", "mid", "feature"]);
    let other = [(branch_ref("upper"), test.tip("feature~1"))];
    let mut earlier = before.clone();
    earlier.refs.extend(other);
    let mut after = capture();
    repository
        .keep_other_moves(&earlier, &mut after, &footprint)
        .unwrap();
    for name in ["mid", "upper"].map(branch_ref) {
        assert_eq!(after.refs[&name], earlier.refs[&name], "{name}");
    }
    assert_eq!(after.refs[&branch_ref("main")], moved[&branch_ref("main")]);
}
