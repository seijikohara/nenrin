//! Tests of the facts that connect a change of the repository to an operation. Without such
//! a fact, the change comes from the user, and an undo leaves it alone.

use super::*;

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
