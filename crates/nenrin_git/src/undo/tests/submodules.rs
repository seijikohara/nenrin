//! Tests of the setting `submodule.recurse`. With the setting, some commands of Git
//! replace the content of submodules, which no undo restores.

use super::*;

/// The option that turns the setting off while a test prepares a repository.
const KEEP: &[&str] = &["-c", "submodule.recurse=false"];

/// Adds a submodule with two commits to the index.
pub(super) fn add_library(test: &TestRepository) {
    let library = test.beside("library");
    let name = library.to_string_lossy().into_owned();
    test.git(&["init", &name]);
    for version in ["one\n", "two\n"] {
        fs::write(library.join("version.txt"), version).unwrap();
        fs::write(library.join("changed.txt"), "original\n").unwrap();
        test.git_in(&library, &["add", "--all"]);
        test.git_in(&library, &["commit", "--message", version]);
    }
    test.git(&["submodule", "add", &name, "library"]);
}

/// Creates a repository in which `feature` uses a newer commit of a submodule than
/// `main`. The branch `without` contains no submodule. The submodule contains uncommitted
/// changes, and the setting is active.
pub(super) fn with_library() -> TestRepository {
    let test = two_branches();
    test.git(&["branch", "without"]);
    add_library(&test);
    let folder = test.repository().root().join("library");
    test.git_in(&folder, &["reset", "--hard", "HEAD~1"]);
    test.commit("Add the library");
    test.git(&["branch", "base"]);
    test.git(&["switch", "feature"]);
    test.git(&["merge", "--no-edit", "base"]);
    test.git_in(&folder, &["merge", "--ff-only", "origin/main"]);
    test.commit("Use the newer library");
    test.git(&["switch", "main"]);
    test.git_in(&folder, &["reset", "--hard", "HEAD~1"]);
    test.commit_file("main.txt", "more\n", "Work on main again");
    test.git(&["config", "submodule.recurse", "true"]);
    test.write("library/changed.txt", "changed\n");
    test.write("library/untracked.txt", "untracked\n");
    test
}

/// Runs Git as if the setting was inactive.
fn prepare(test: &TestRepository, arguments: &[&str]) {
    test.git(&[KEEP, arguments].concat());
}

/// Describes the submodule: the previous positions, the branches, the index, and all files.
pub(super) fn library(test: &TestRepository) -> String {
    let folder = test.repository().root().join("library");
    let git = |arguments: &[&str]| test.git_in(&folder, arguments);
    let mut files = Vec::new();
    add_files(test.repository().root(), Path::new("library"), &mut files);
    files.sort();
    let log = git(&["log", "--walk-reflogs", "--format=%H %gs", "HEAD"]);
    let refs = git(&["for-each-ref"]);
    let index = git(&["ls-files", "--stage"]);
    [log, refs, index, files.join("\n")].join("\n--\n")
}

/// Performs an operation, moves back and forth, and compares the submodule and the state
/// after every step. The function repeats the steps after the app ended too early.
fn keeps_library(test: &TestRepository, operation: &Operation) {
    let content = library(test);
    let check = |step: &str| {
        let current = library(test);
        assert!(
            current == content,
            "{operation:?} ({step}):\n{current}\n--- expected\n{content}"
        );
    };
    let before = state(test.repository());
    done(test.repository(), operation);
    check("operation");
    let after = state(test.repository());
    undo(test.repository()).unwrap();
    check("undo");
    pretty_assert(&state(test.repository()), &before);
    redo(test.repository()).unwrap();
    check("redo");
    pretty_assert(&state(test.repository()), &after);
    undo(test.repository()).unwrap();
    check("second undo");
    pretty_assert(&state(test.repository()), &before);

    let before = state_without_stashes(test.repository());
    let stashes = stash_ids(test.repository());
    test.perform_unrecorded(operation);
    check("unrecorded operation");
    check_restore(test.repository(), &before, &stashes);
    check("restore");
}

#[test]
fn a_switch_keeps_the_content_of_submodules() {
    let test = with_library();
    keeps_library(&test, &switch("feature"));
    // Git would delete the folder of the submodule together with the changes in it.
    keeps_library(&test, &switch("without"));
    let target = test.tip("feature").to_string();
    keeps_library(&test, &Operation::SwitchCommit { target });
    let create = Operation::CreateBranch {
        name: "other".to_owned(),
        start: "feature".to_owned(),
        switches: true,
    };
    keeps_library(&test, &create);

    done(test.repository(), &switch("feature"));
    let status = test.repository().status().unwrap();
    let changes = status.changes.iter();
    let paths: Vec<_> = changes
        .map(|change| (change.path.as_path(), change.is_submodule))
        .collect();
    assert_eq!(paths, [(Path::new("library"), true)]);
    test.git_in(
        &test.repository().root().join("library"),
        &["checkout", "--force", "."],
    );
    perform(test.repository(), &Operation::UpdateSubmodules);
    assert_eq!(test.read("library/version.txt").as_deref(), Some("two\n"));
}

#[test]
fn a_reset_keeps_the_content_of_submodules() {
    let test = with_library();
    for mode in [ResetMode::Hard, ResetMode::Mixed, ResetMode::Soft] {
        keeps_library(&test, &reset(test.repository(), "feature", mode));
    }
    test.write("kept.txt", "changed\n");
    keeps_library(&test, &reset(test.repository(), "HEAD", ResetMode::Hard));
}

#[test]
fn new_commits_keep_the_content_of_submodules() {
    let test = with_library();
    let repository = test.repository();
    let merge = |mode| merge(repository, "feature", mode);
    keeps_library(&test, &merge(MergeMode::Automatic));
    keeps_library(&test, &merge(MergeMode::Squash));
    keeps_library(&test, &rebase_onto(repository, "feature"));
    let steps = vec![step(test.tip("main"), RebaseAction::Pick, Some("Better"))];
    keeps_library(&test, &rebase(repository, Some(test.tip("base")), steps));
    keeps_library(&test, &cherry_pick(repository, &[test.tip("feature")]));
    keeps_library(&test, &commit_all(&test, "Use another commit"));
    prepare(&test, &["reset", "--quiet"]);
    prepare(&test, &["switch", "base"]);
    keeps_library(
        &test,
        &self::merge(repository, "feature", MergeMode::FastForward),
    );
    prepare(&test, &["switch", "feature"]);
    keeps_library(&test, &revert(repository, &[test.tip("feature")]));
}

#[test]
fn removed_changes_come_back_beside_a_submodule() {
    let test = with_library();
    test.write("kept.txt", "changed\n");
    keeps_library(&test, &discard(&["kept.txt"]));
    test.write("untracked.txt", "untracked\n");
    let save = Operation::SaveStash {
        message: String::new(),
        includes_untracked: true,
    };
    keeps_library(&test, &save);
    done(test.repository(), &save);
    let id = test.repository().stashes().unwrap()[0].id;
    for drops in [false, true] {
        keeps_library(&test, &Operation::ApplyStash { id, drops });
    }
}

#[test]
fn an_interrupted_operation_with_a_submodule_is_reversible() {
    for is_moved in [false, true] {
        for name in ["merge", "rebase", "pull"] {
            let test = conflicting_branches();
            let repository = test.repository();
            test.git(&["config", "merge.autoStash", "true"]);
            test.write("work.txt", "work\n");
            add_library(&test);
            test.commit("Add the library");
            test.git(&["branch", "--set-upstream-to", "feature"]);
            if is_moved {
                let folder = repository.root().join("library");
                test.git_in(&folder, &["reset", "--hard", "HEAD~1"]);
            }
            test.write("work.txt", "changed\n");
            let before = state(repository);
            let operation = match name {
                "merge" => merge(repository, "feature", MergeMode::Automatic),
                "rebase" => rebase_onto(repository, "feature"),
                _ => pull(repository, PullMode::Rebase),
            };
            interrupted(repository, &operation);
            assert_eq!(repository.journal().unwrap().len(), 1, "{name}, {is_moved}");
            resolve(&test, "resolved\n");
            done(repository, &proceed(repository));
            check_steps(repository, &before);
        }
    }
}

#[test]
fn an_undo_does_not_change_a_new_repository_in_a_folder() {
    let test = TestRepository::new();
    let repository = test.repository();
    test.write("other.txt", "one\n");
    test.commit_file("folder/file.txt", "one\n", "One");
    test.write("other.txt", "two\n");
    test.commit_file("folder/file.txt", "two\n", "Two");
    done(repository, &reset(repository, "HEAD~1", ResetMode::Hard));
    let folder = repository.root().join("folder");
    test.git(&["init", &folder.to_string_lossy()]);
    let before = state(repository);
    let refusal = undo(repository).unwrap_err();
    let expected =
        "folder is a repository of its own. This step would change folder/file.txt in it";
    assert!(
        matches!(&refusal, Error::NotPossible(text) if text == expected),
        "{refusal:?}"
    );
    pretty_assert(&state(repository), &before);
    // The undo could not return the content.
    test.write("folder/file.txt", "changed\n");
    let result = repository.perform(&discard(&["folder/file.txt"]), &Control::default());
    let refusal = result.result.unwrap_err();
    assert!(matches!(refusal, Error::NotPossible(_)), "{refusal:?}");
    assert_eq!(test.read("folder/file.txt").as_deref(), Some("changed\n"));
}

#[test]
fn the_end_of_an_interrupted_operation_keeps_the_content_of_submodules() {
    let test = with_library();
    let repository = test.repository();
    prepare(&test, &["switch", "feature"]);
    test.commit_file("shared.txt", "feature\n", "Conflict");
    prepare(&test, &["switch", "main"]);
    test.commit_file("shared.txt", "main\n", "Conflict");
    let content = library(&test);
    let check = |step: &str| {
        let current = library(&test);
        assert!(
            current == content,
            "{step}:\n{current}\n--- expected\n{content}"
        );
    };
    let before = state(repository);
    let ids = [test.tip("feature~1"), test.tip("feature")];
    type Step = fn(&Repository) -> Operation;
    let cases: [(Operation, &[Step]); 4] = [
        (merge(repository, "feature", MergeMode::Automatic), &[abort]),
        (rebase_onto(repository, "feature"), &[abort, skip]),
        (cherry_pick(repository, &ids), &[abort, skip]),
        (revert(repository, &[ids[0], test.tip("main~2")]), &[]),
    ];
    for (operation, steps) in cases {
        for step in steps {
            interrupted(repository, &operation);
            check(&format!("{operation:?}"));
            let step = step(repository);
            done(repository, &step);
            check(&format!("{step:?} after {operation:?}"));
            if state(repository) != before {
                undo(repository).unwrap();
            }
            pretty_assert(&state(repository), &before);
        }
    }

    prepare(&test, &["bisect", "start", "main", "main~3"]);
    let current = library(&test);
    for step in [
        Operation::Skip { step: None },
        Operation::Abort { step: None },
    ] {
        perform(repository, &step);
        assert_eq!(library(&test), current, "{step:?}");
    }
    pretty_assert(&state(repository), &before);
}

#[test]
fn a_worktree_does_not_change_the_submodules_of_others() {
    let test = with_library();
    let content = library(&test);
    let path = test.beside("tree");
    let add = Operation::AddWorktree {
        path: path.clone(),
        branch: "feature".to_owned(),
        start: None,
    };
    perform(test.repository(), &add);
    // Git leaves the submodules of a new working tree empty.
    assert_eq!(fs::read_dir(path.join("library")).unwrap().count(), 0);
    let discards_changes = false;
    let remove = Operation::RemoveWorktree {
        path,
        discards_changes,
    };
    perform(test.repository(), &remove);
    assert_eq!(library(&test), content);
}

/// Git does not list the files of a submodule as untracked.
#[test]
fn an_undo_keeps_the_files_of_a_submodule_that_became_a_usual_folder() {
    let test = conflicting_branches();
    let repository = test.repository();
    add_library(&test);
    test.commit("Add the library");
    let operation = merge(repository, "feature", MergeMode::Automatic);
    interrupted(repository, &operation);
    resolve(&test, "resolved\n");
    let folder = repository.root().join("library");
    fs::remove_file(folder.join(".git")).unwrap();
    test.write("library/changed.txt", "mine\n");
    test.git(&["rm", "--cached", "library"]);
    test.git(&["add", "library"]);
    done(repository, &proceed(repository));
    let after = state(repository);
    for _ in 0..2 {
        undo(repository).unwrap();
        assert_eq!(test.read("library/version.txt").as_deref(), Some("two\n"));
        assert_eq!(test.read("library/changed.txt").as_deref(), Some("mine\n"));
        assert_eq!(test.read("more.txt"), None);
        let entry = test.git(&["ls-files", "--stage", "library"]);
        assert!(entry.starts_with("160000 "), "{entry}");
        redo(repository).unwrap();
        pretty_assert(&state(repository), &after);
    }
}

/// The folder of a submodule is empty until the user downloads the content.
#[test]
fn an_undo_deletes_the_files_that_a_switch_creates_in_place_of_an_empty_submodule() {
    let test = TestRepository::new();
    let repository = test.repository();
    test.commit_file("a.txt", "a\n", "Start");
    test.git(&["switch", "--create", "usual"]);
    test.commit_file("library/version.txt", "usual\n", "Add a folder");
    test.git(&["switch", "main"]);
    add_library(&test);
    test.commit("Add the library");
    test.git(&["submodule", "deinit", "--force", "library"]);
    let folder = repository.root().join("library");
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
    round_trip(repository, &switch("usual"));
    // The folder itself can also be missing.
    assert!(!folder.exists());
    round_trip(repository, &switch("usual"));
}
