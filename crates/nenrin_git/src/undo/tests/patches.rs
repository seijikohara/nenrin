//! Tests of patches from emails. Another program starts `git am`, and the user completes
//! the application in Nenrin.

use super::*;

/// Returns the repository of [`two_branches`] with uncommitted changes, and a folder with
/// the patches of `feature`. The first patch has a conflict with `main`.
pub(super) fn with_patches() -> (TestRepository, PathBuf) {
    let test = two_branches();
    test.commit_file("shared.txt", "1\n2\n3\n4\nV\n", "Change the same line");
    test.git(&["switch", "feature"]);
    test.commit_file("extra.txt", "feature\n", "Continue on the feature");
    test.commit_file("extra.txt", "more\n", "Complete the feature");
    test.git(&["switch", "main"]);
    add_mixed_changes(&test);
    // Git applies patches only without staged changes.
    test.git(&["reset"]);
    let folder = test.beside("patches");
    let option = format!("--output-directory={}", folder.display());
    test.git(&["format-patch", &option, "main~1..feature"]);
    (test, folder)
}

/// Applies the patches until Git stops, like a user in a terminal.
pub(super) fn apply(repository: &Repository, folder: &Path) {
    let mut patches: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    patches.sort();
    let call = repository.call(["am", "--3way"]).args(patches);
    call.output().unwrap_err();
    assert!(repository.interruption().unwrap().is_some());
}

fn resolve_first(test: &TestRepository) {
    test.write("shared.txt", "resolved\n");
    let operation = resolution(test.repository(), &["shared.txt"], Side::Edited);
    done(test.repository(), &operation);
}

#[test]
fn patches_become_one_operation() {
    let (test, folder) = with_patches();
    let repository = test.repository();
    let before = state(repository);
    apply(repository, &folder);
    resolve_first(&test);
    done(repository, &proceed(repository));
    assert_eq!(
        messages(&test, "HEAD~3.."),
        [
            "Work on the feature",
            "Continue on the feature",
            "Complete the feature"
        ]
    );
    let journal = repository.journal().unwrap();
    assert_eq!(journal.len(), 1);
    assert_eq!(journal[0].title, "Apply patches");
    assert_eq!(journal[0].commands, ["git am --continue"]);
    check_steps(repository, &before);
}

#[test]
fn a_patch_can_stay_out() {
    let (test, folder) = with_patches();
    let repository = test.repository();
    let before = state(repository);
    apply(repository, &folder);
    done(repository, &skip(repository));
    assert_eq!(
        messages(&test, "HEAD~2.."),
        ["Continue on the feature", "Complete the feature"]
    );
    let commands = &repository.journal().unwrap()[0].commands;
    assert_eq!(
        commands,
        &["git -c submodule.recurse=false am --skip".to_owned()]
    );
    check_steps(repository, &before);
}

#[test]
fn an_abort_returns_to_the_state_before_the_patches() {
    let (test, folder) = with_patches();
    let repository = test.repository();
    let before = state(repository);
    apply(repository, &folder);
    done(repository, &abort(repository));
    pretty_assert(&state(repository), &before);
    assert!(repository.journal().unwrap().is_empty());
}

#[test]
fn a_second_conflict_belongs_to_the_same_operation() {
    let (test, folder) = with_patches();
    let repository = test.repository();
    // The second patch cannot replace the file.
    test.write("extra.txt", "mine\n");
    let before = state(repository);
    apply(repository, &folder);
    resolve_first(&test);
    let first = proceed(repository);
    interrupted(repository, &first);
    assert_eq!(messages(&test, "-1"), ["Work on the feature"]);
    let journal = repository.journal().unwrap();
    assert_eq!(journal.len(), 1);
    assert!(journal[0].obstacle.is_some(), "{journal:?}");
    // The step that the window showed is over.
    let result = repository.perform(&first, &Control::default()).result;
    assert!(matches!(result, Err(Error::Outdated(_))), "{result:?}");
    done(repository, &abort(repository));
    pretty_assert(&state(repository), &before);

    apply(repository, &folder);
    resolve_first(&test);
    interrupted(repository, &proceed(repository));
    interrupted(repository, &skip(repository));
    done(repository, &skip(repository));
    assert_eq!(repository.journal().unwrap().len(), 1);
    check_steps(repository, &before);
    assert_eq!(test.read("extra.txt").as_deref(), Some("mine\n"));
}

#[test]
fn a_patch_without_a_conflict_in_the_index_needs_staged_changes() {
    let (test, folder) = with_patches();
    let repository = test.repository();
    let before = state(repository);
    let first = fs::read_dir(&folder).unwrap().map(|it| it.unwrap().path());
    let first = first.min().unwrap();
    // Without the option for a merge, Git changes nothing.
    repository.call(["am"]).args([first]).output().unwrap_err();
    pretty_assert(&state(repository), &before);
    let result = repository.perform(&proceed(repository), &Control::default());
    assert!(result.result.is_err());
    assert!(repository.interruption().unwrap().is_some());
    pretty_assert(&state(repository), &before);
    test.write("shared.txt", "by hand\n");
    let paths = vec!["shared.txt".into()];
    done(repository, &Operation::Stage { paths });
    done(repository, &proceed(repository));
    assert_eq!(messages(&test, "-1"), ["Work on the feature"]);
    check_steps(repository, &before);
}
