//! Tests that compare the complete state of temporary repositories.

use std::{
    collections::BTreeSet,
    fmt::Write as _,
    fs,
    os::unix::fs::{PermissionsExt as _, symlink},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use super::*;
use crate::{
    Control, DiffOptions, DiffTarget, Head, MergeMode, Oid, Operation, Outcome, PatchTarget,
    PullMode, RebaseAction, RebaseStep, ResetMode, Side,
    testing::{TestRepository, abort, proceed, redo, resolution, skip, undo},
};

mod crashes;
mod endings;
mod identity;
mod large_files;
mod patches;
mod positions;
mod recovery;
mod results;
mod stashes;
mod submodules;
mod untracked;

/// Describes everything that an undo must restore: the position, the branches, the
/// tags, their settings, the stashes, the index, and all files on the disk.
fn state(repository: &Repository) -> String {
    let list = ["stash", "list", "--date=unix", "--format=%H %gd %gs"];
    let stashes = repository.call(list).text().unwrap();
    format!("{list:?}\n{stashes}\n{}", state_without_stashes(repository))
}

/// Describes the state like [`state`], but without the stashes. The way back from an
/// operation that ended together with the app deletes no stash.
fn state_without_stashes(repository: &Repository) -> String {
    let git = |arguments: &[&str]| repository.call(arguments).text_if_found().unwrap();
    // The file contains the name of the branch, or the commit without a branch.
    let head = repository.git_folder().join("HEAD");
    let mut text = format!("HEAD\n{}", fs::read_to_string(head).unwrap());
    for arguments in [
        &["for-each-ref", "refs/heads", "refs/tags"][..],
        &["config", "--local", "--get-regexp", r"^branch\."],
        &["ls-files", "--stage"],
    ] {
        writeln!(
            text,
            "{arguments:?}\n{}",
            git(arguments).unwrap_or_default()
        )
        .unwrap();
    }
    let mut files = Vec::new();
    add_files(repository.root(), Path::new(""), &mut files);
    files.sort();
    text + &files.join("\n")
}

fn add_files(root: &Path, folder: &Path, files: &mut Vec<String>) {
    for entry in fs::read_dir(root.join(folder)).unwrap() {
        let entry = entry.unwrap();
        let path = folder.join(entry.file_name());
        let metadata = entry.metadata().unwrap();
        if path.starts_with(".git") && path != Path::new(".gitattributes") {
            continue;
        } else if metadata.is_dir() {
            add_files(root, &path, files);
        } else if metadata.is_symlink() {
            files.push(format!(
                "{path:?} -> {:?}",
                fs::read_link(entry.path()).unwrap()
            ));
        } else {
            let content = fs::read(entry.path()).unwrap();
            files.push(format!(
                "{path:?} {:o} {:?}",
                metadata.permissions().mode() & 0o111,
                String::from_utf8_lossy(&content)
            ));
        }
    }
}

fn perform(repository: &Repository, operation: &Operation) -> Outcome {
    repository
        .perform(operation, &Control::default())
        .result
        .unwrap_or_else(|error| panic!("{operation:?}: {error}"))
}

fn done(repository: &Repository, operation: &Operation) {
    let outcome = perform(repository, operation);
    assert!(
        matches!(outcome, Outcome::Done(_)),
        "{operation:?}: {outcome:?}"
    );
}

fn interrupted(repository: &Repository, operation: &Operation) {
    let outcome = perform(repository, operation);
    assert!(
        matches!(outcome, Outcome::Interrupted(_)),
        "{operation:?}: {outcome:?}"
    );
}

/// Returns the commits of the stashes.
fn stash_ids(repository: &Repository) -> BTreeSet<Oid> {
    let stashes = repository.stashes().unwrap().into_iter();
    stashes.map(|stash| stash.id).collect()
}

/// Checks the way back from an operation that ended together with the app. An undo returns
/// to `before` with all stashes in `stashes`, and a redo returns to the current state.
fn check_restore(repository: &Repository, before: &str, stashes: &BTreeSet<Oid>) {
    let found = state(repository);
    let restore = || {
        let entry = undo(repository).unwrap();
        assert!(entry.is_undone && entry.is_unfinished, "{entry:?}");
        pretty_assert(&state_without_stashes(repository), before);
        assert!(stash_ids(repository).is_superset(stashes));
    };
    restore();
    let entry = redo(repository).unwrap();
    assert!(!entry.is_undone && entry.is_unfinished, "{entry:?}");
    pretty_assert(&state(repository), &found);
    restore();
}

/// Moves back and forth, and compares the state after every step.
fn check_steps(repository: &Repository, before: &str) {
    let after = state(repository);
    assert_ne!(before, after);
    assert!(undo(repository).unwrap().is_undone);
    pretty_assert(&state(repository), before);
    assert!(!redo(repository).unwrap().is_undone);
    pretty_assert(&state(repository), &after);
    undo(repository).unwrap();
    pretty_assert(&state(repository), before);
}

#[track_caller]
fn pretty_assert(left: &str, right: &str) {
    assert!(left == right, "--- actual\n{left}\n--- expected\n{right}");
}

/// Performs an operation, and checks that an undo restores the complete state.
fn round_trip(repository: &Repository, operation: &Operation) {
    let before = state(repository);
    done(repository, operation);
    check_steps(repository, &before);
}

fn head(repository: &Repository) -> Head {
    repository.head().unwrap()
}

fn commit(repository: &Repository, message: &str) -> Operation {
    Operation::Commit {
        message: message.to_owned(),
        amends: false,
        head: head(repository),
    }
}

fn amend(repository: &Repository, message: &str) -> Operation {
    Operation::Commit {
        message: message.to_owned(),
        amends: true,
        head: head(repository),
    }
}

fn switch(name: &str) -> Operation {
    Operation::SwitchBranch {
        name: name.to_owned(),
    }
}

fn discard(paths: &[&str]) -> Operation {
    Operation::Discard {
        paths: paths.iter().map(PathBuf::from).collect(),
        without_undo: false,
    }
}

/// Returns the operation that discards changed lines of a file. A selected line is the
/// number of its part of the difference, and the number in the part.
fn discard_lines(
    repository: &Repository,
    path: &str,
    lines: &[(usize, usize)],
    without_undo: bool,
) -> Operation {
    let path = PathBuf::from(path);
    let target = DiffTarget::Unstaged { path: path.clone() };
    let file = repository.diff(&target, DiffOptions::default()).unwrap();
    Operation::ApplyLines {
        target: PatchTarget::Discard,
        path,
        lines: lines.iter().copied().collect(),
        fingerprint: file.fingerprint,
        without_undo,
    }
}

fn reset(repository: &Repository, target: &str, mode: ResetMode) -> Operation {
    Operation::Reset {
        target: target.to_owned(),
        mode,
        head: head(repository),
        without_undo: false,
    }
}

fn merge(repository: &Repository, source: &str, mode: MergeMode) -> Operation {
    Operation::Merge {
        source: source.to_owned(),
        mode,
        head: head(repository),
    }
}

fn rebase_onto(repository: &Repository, onto: &str) -> Operation {
    Operation::Rebase {
        onto: onto.to_owned(),
        head: head(repository),
    }
}

fn cherry_pick(repository: &Repository, ids: &[Oid]) -> Operation {
    Operation::CherryPick {
        ids: ids.to_vec(),
        head: head(repository),
    }
}

fn revert(repository: &Repository, ids: &[Oid]) -> Operation {
    Operation::Revert {
        ids: ids.to_vec(),
        head: head(repository),
    }
}

fn pull(repository: &Repository, mode: PullMode) -> Operation {
    let head = head(repository);
    let refs = repository.refs().unwrap();
    let mut branches = refs.branches.into_iter();
    let branch = branches.find(|branch| Some(branch.name.as_str()) == head.branch());
    Operation::Pull {
        mode,
        head,
        upstream: branch.unwrap().upstream.map(|upstream| upstream.name),
    }
}

fn rebase(repository: &Repository, base: Option<Oid>, steps: Vec<RebaseStep>) -> Operation {
    Operation::RebaseCommits {
        base,
        steps,
        head: head(repository),
    }
}

fn step(id: Oid, action: RebaseAction, message: Option<&str>) -> RebaseStep {
    RebaseStep {
        id,
        action,
        message: message.map(str::to_owned),
    }
}

fn messages(test: &TestRepository, range: &str) -> Vec<String> {
    let text = test.git(&["log", "--reverse", "-z", "--format=%B", range]);
    text.split_terminator('\0')
        .map(|message| message.trim().to_owned())
        .collect()
}

/// Creates a repository in which `main` and `feature` changed different files.
///
/// `shared.txt`, `gone.txt`, and `kept.txt` exist on both branches. `feature`
/// changes the first file, deletes the second one, and adds more files.
fn two_branches() -> TestRepository {
    let test = TestRepository::new();
    test.write("gone.txt", "gone\n");
    test.write("kept.txt", "kept\n");
    test.commit_file("shared.txt", "1\n2\n3\n4\n5\n", "Start");
    test.git(&["switch", "--create", "feature"]);
    test.write("shared.txt", "1\n2\n3\n4\nfive\n");
    test.write("フォルダー/新しい ファイル.txt", "new\n");
    test.write("run.sh", "#!/bin/sh\n");
    let root = test.repository().root();
    fs::set_permissions(root.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    symlink("kept.txt", root.join("link")).unwrap();
    fs::remove_file(root.join("gone.txt")).unwrap();
    test.commit("Work on the feature");
    test.git(&["switch", "main"]);
    test.commit_file("main.txt", "main\n", "Work on main");
    test
}

/// Adds staged and unstaged changes of the same file, a staged new file, and an
/// untracked file.
fn add_mixed_changes(test: &TestRepository) {
    test.write("kept.txt", "staged\n");
    test.write("staged.txt", "staged\n");
    test.git(&["add", "kept.txt", "staged.txt"]);
    test.write("kept.txt", "staged\nunstaged\n");
    test.write("untracked.txt", "untracked\n");
}

#[test]
fn a_commit_returns_to_the_index() {
    let test = two_branches();
    add_mixed_changes(&test);
    round_trip(
        test.repository(),
        &commit(test.repository(), "-a first line\n\n# 日本語"),
    );
    redo(test.repository()).unwrap();
    assert_eq!(messages(&test, "-1"), ["-a first line\n\n# 日本語"]);
}

#[test]
fn an_amended_commit_gets_its_message_and_its_content_back() {
    let test = two_branches();
    add_mixed_changes(&test);
    round_trip(test.repository(), &amend(test.repository(), "Better"));
    assert_eq!(messages(&test, "-1"), ["Work on main"]);
}

#[test]
fn the_first_commit_disappears_from_the_branch() {
    let test = TestRepository::new();
    test.write("a.txt", "a\n");
    let paths = vec!["a.txt".into()];
    done(test.repository(), &Operation::Stage { paths });
    round_trip(test.repository(), &commit(test.repository(), "Start"));
    assert_eq!(test.repository().head().unwrap().commit(), None);
    assert_eq!(test.read("a.txt").as_deref(), Some("a\n"));
}

#[test]
fn a_commit_without_a_branch_is_reversible() {
    let test = two_branches();
    test.git(&["switch", "--detach"]);
    let operation = commit_all(&test, "Detached");
    round_trip(test.repository(), &operation);
    let target = test.tip("feature").to_string();
    round_trip(test.repository(), &Operation::SwitchCommit { target });
}

#[test]
fn an_undo_of_a_commit_keeps_later_changes() {
    let test = two_branches();
    test.write("kept.txt", "staged\n");
    test.git(&["add", "kept.txt"]);
    done(
        test.repository(),
        &commit(test.repository(), "Change a file"),
    );
    test.write("kept.txt", "later\n");
    test.write("main.txt", "later\n");
    test.git(&["add", "main.txt"]);
    undo(test.repository()).unwrap();
    assert_eq!(test.read("kept.txt").as_deref(), Some("later\n"));
    assert_eq!(test.git(&["show", ":kept.txt"]), "staged");
    assert_eq!(test.git(&["show", ":main.txt"]), "later");
}

fn add_hook(test: &TestRepository, name: &str, command: &str) {
    let hook = test.repository().git_folder().join("hooks").join(name);
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, format!("#!/bin/sh\n{command}\n")).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn a_change_during_a_slow_hook_survives_the_undo() {
    let test = two_branches();
    add_mixed_changes(&test);
    add_hook(&test, "pre-commit", "echo later > main.txt");
    done(
        test.repository(),
        &commit(test.repository(), "Change a file"),
    );
    undo(test.repository()).unwrap();
    assert_eq!(test.read("main.txt").as_deref(), Some("later\n"));
}

#[test]
fn a_hook_can_start_a_process_in_the_background() {
    let test = two_branches();
    add_mixed_changes(&test);
    let before = state(test.repository());
    add_hook(&test, "post-commit", "sleep 20 &");
    let start = std::time::Instant::now();
    done(
        test.repository(),
        &commit(test.repository(), "Change a file"),
    );
    undo(test.repository()).unwrap();
    assert!(start.elapsed() < std::time::Duration::from_secs(15));
    assert_eq!(state(test.repository()), before);
}

#[test]
fn a_change_during_a_checkout_survives_the_undo() {
    let test = two_branches();
    add_hook(&test, "post-checkout", "echo later > kept.txt");
    done(test.repository(), &switch("feature"));
    undo(test.repository()).unwrap();
    assert_eq!(test.read("kept.txt").as_deref(), Some("later\n"));
    assert_eq!(test.read("gone.txt").as_deref(), Some("gone\n"));
}

#[test]
fn a_canceled_operation_is_reversible() {
    let test = two_branches();
    add_mixed_changes(&test);
    let before = state(test.repository());
    let started = test.beside("started");
    let command = format!("touch '{}'; sleep 20", started.display());
    add_hook(&test, "post-checkout", &command);
    let control = Control::default();
    let result = std::thread::scope(|scope| {
        scope.spawn(|| {
            // The hook starts after the change of the files.
            while !started.exists() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            control.cancel();
        });
        test.repository()
            .perform(&switch("feature"), &control)
            .result
    });
    assert!(matches!(result, Err(Error::Stopped(_))), "{result:?}");
    check_steps(test.repository(), &before);
}

#[test]
fn discarded_files_come_back() {
    let test = two_branches();
    add_mixed_changes(&test);
    let root = test.repository().root();
    test.write("-dash.txt", "x\n");
    test.write("folder/*.txt", "star\n");
    test.write("folder/a.txt", "not selected\n");
    test.write("folder/new\nline", "x\n");
    test.write("tool", "#!/bin/sh\n");
    fs::set_permissions(root.join("tool"), fs::Permissions::from_mode(0o755)).unwrap();
    symlink("missing", root.join("broken link")).unwrap();
    fs::remove_file(root.join("shared.txt")).unwrap();
    let operation = discard(&[
        "kept.txt",
        "untracked.txt",
        "-dash.txt",
        "folder/*.txt",
        "folder/new\nline",
        "tool",
        "broken link",
        "shared.txt",
    ]);
    let before = state(test.repository());
    done(test.repository(), &operation);
    assert_eq!(test.read("kept.txt").as_deref(), Some("staged\n"));
    assert_eq!(test.read("shared.txt").as_deref(), Some("1\n2\n3\n4\n5\n"));
    assert_eq!(test.read("untracked.txt"), None);
    assert_eq!(test.read("folder/*.txt"), None);
    assert_eq!(test.read("folder/a.txt").as_deref(), Some("not selected\n"));
    assert!(!root.join("tool").exists());
    check_steps(test.repository(), &before);
}

#[test]
fn a_change_right_after_another_change_is_not_lost() {
    // Git recognizes most changes by the time and the size of a file.
    let test = two_branches();
    for content in ["aaa\n", "bbb\n", "ccc\n"] {
        test.write("kept.txt", content);
        test.git(&["add", "kept.txt"]);
        test.write("kept.txt", content.to_uppercase());
        done(test.repository(), &discard(&["kept.txt"]));
        assert_eq!(test.read("kept.txt").as_deref(), Some(content));
        undo(test.repository()).unwrap();
        assert_eq!(test.read("kept.txt"), Some(content.to_uppercase()));
    }
}

#[test]
fn a_discard_refuses_files_that_it_cannot_restore() {
    let test = two_branches();
    let root = test.repository().root();
    // An untracked file is in the place of a tracked folder.
    test.commit_file("folder/a.txt", "a\n", "Add a folder");
    fs::remove_file(root.join("folder/a.txt")).unwrap();
    fs::remove_dir(root.join("folder")).unwrap();
    test.write("folder", "mine\n");
    test.git(&["init", "nested"]);
    test.write("nested/a.txt", "a\n");
    let before = state(test.repository());
    for path in ["folder/a.txt", "nested"] {
        let result = test
            .repository()
            .perform(&discard(&[path]), &Control::default())
            .result;
        assert!(matches!(result, Err(Error::NotPossible(_))), "{result:?}");
        pretty_assert(&state(test.repository()), &before);
    }
    round_trip(test.repository(), &discard(&["folder", "folder/a.txt"]));
}

#[test]
fn a_discard_of_a_folder_affects_all_files_in_it() {
    let test = two_branches();
    test.commit_file("folder/a.txt", "a\n", "Add a folder");
    test.write("folder/a.txt", "changed\n");
    test.write("folder/b/c.txt", "new\n");
    test.write("folder.txt", "another file\n");
    round_trip(test.repository(), &discard(&["folder"]));
    redo(test.repository()).unwrap();
    assert_eq!(test.read("folder/a.txt").as_deref(), Some("a\n"));
    assert_eq!(test.read("folder/b/c.txt"), None);
    assert!(test.read("folder.txt").is_some());
}

#[test]
fn a_switch_with_mixed_changes_is_reversible() {
    let test = two_branches();
    add_mixed_changes(&test);
    round_trip(test.repository(), &switch("feature"));
}

#[test]
fn an_undo_keeps_changes_in_other_files() {
    let test = two_branches();
    done(test.repository(), &switch("feature"));
    test.write("kept.txt", "later\n");
    test.write("later.txt", "later\n");
    test.git(&["add", "kept.txt"]);
    undo(test.repository()).unwrap();
    assert_eq!(test.repository().head().unwrap().branch(), Some("main"));
    assert_eq!(test.read("kept.txt").as_deref(), Some("later\n"));
    assert_eq!(test.git(&["show", ":kept.txt"]), "later");
    assert_eq!(test.read("later.txt").as_deref(), Some("later\n"));
    assert_eq!(test.read("shared.txt").as_deref(), Some("1\n2\n3\n4\n5\n"));
}

/// Checks that the undo fails, names the changed part, and changes nothing.
#[track_caller]
fn assert_refused(repository: &Repository, name: &str) {
    let before = state(repository);
    match undo(repository) {
        Err(Error::ChangedSince(message)) => assert!(message.contains(name), "{message}"),
        result => panic!("{result:?}"),
    }
    pretty_assert(&state(repository), &before);
}

#[test]
fn an_undo_refuses_to_remove_later_changes_of_the_same_file() {
    let test = two_branches();
    done(test.repository(), &switch("feature"));
    test.write("shared.txt", "later\n");
    assert_refused(test.repository(), "shared.txt");
    test.git(&["restore", "shared.txt"]);

    // Git did not track the file after the operation, but the file is new.
    test.write("gone.txt", "later\n");
    assert_refused(test.repository(), "gone.txt");
    fs::remove_file(test.repository().root().join("gone.txt")).unwrap();

    // Only the staged version is different.
    let current = test.read("shared.txt").unwrap();
    test.write("shared.txt", "later\n");
    test.git(&["add", "shared.txt"]);
    test.write("shared.txt", current);
    assert_refused(test.repository(), "shared.txt");
    test.git(&["reset"]);

    undo(test.repository()).unwrap();
}

#[test]
fn an_undo_refuses_to_replace_a_new_folder() {
    let test = two_branches();
    done(test.repository(), &switch("feature"));
    test.write("gone.txt/later.txt", "later\n");
    assert_refused(test.repository(), "gone.txt/later.txt");
}

#[test]
fn an_undo_refuses_to_remove_later_commits() {
    let test = two_branches();
    done(test.repository(), &commit_all(&test, "One"));
    test.commit_file("later.txt", "later\n", "Later");
    assert_refused(test.repository(), "main");
}

/// Changes and stages a file, and returns the operation for the commit.
fn commit_all(test: &TestRepository, message: &str) -> Operation {
    test.write("kept.txt", format!("{message}\n"));
    test.git(&["add", "--all"]);
    commit(test.repository(), message)
}

#[test]
fn a_hard_reset_returns_all_changes() {
    let test = two_branches();
    add_mixed_changes(&test);
    // A hard reset replaces untracked files, even inside a folder.
    test.write("run.sh", "mine\n");
    fs::remove_file(test.repository().root().join("gone.txt")).unwrap();
    test.write("link/mine.txt", "mine\n");
    round_trip(
        test.repository(),
        &reset(test.repository(), "feature", ResetMode::Hard),
    );
    round_trip(
        test.repository(),
        &reset(test.repository(), "HEAD", ResetMode::Hard),
    );
    round_trip(
        test.repository(),
        &reset(test.repository(), "HEAD~1", ResetMode::Mixed),
    );
    round_trip(
        test.repository(),
        &reset(test.repository(), "HEAD~1", ResetMode::Soft),
    );
}

#[test]
fn a_hard_reset_can_end_a_merge() {
    let test = conflicting_branches();
    test.write("other.txt", "mine\n");
    let before = state(test.repository());
    interrupted(
        test.repository(),
        &merge(test.repository(), "feature", MergeMode::Automatic),
    );
    let reset = Operation::Reset {
        target: "HEAD".to_owned(),
        mode: ResetMode::Hard,
        head: head(test.repository()),
        without_undo: true,
    };
    done(test.repository(), &reset);
    assert_eq!(test.read("other.txt").as_deref(), Some("other\n"));
    let journal = test.repository().journal().unwrap();
    assert_eq!(journal[0].title, "Reset to HEAD");
    check_steps(test.repository(), &before);
}

#[test]
fn an_ignored_file_survives_a_checkout_that_replaces_it() {
    let test = two_branches();
    let exclude = test.repository().git_folder().join("info/exclude");
    fs::create_dir_all(exclude.parent().unwrap()).unwrap();
    fs::write(exclude, "run.sh\n").unwrap();
    test.write("run.sh", "mine\n");
    round_trip(test.repository(), &switch("feature"));
    assert_eq!(test.read("run.sh").as_deref(), Some("mine\n"));
}

#[test]
fn an_ignored_file_survives_a_rebase_that_replaces_it() {
    // A commit between the first and the last one contains the file. The rebase
    // writes the file, and it deletes the file again with the next commit.
    let test = two_branches();
    test.commit_file("cache.txt", "old\n", "Add the file");
    test.git(&["rm", "cache.txt"]);
    test.commit("Delete the file");
    let exclude = test.repository().git_folder().join("info/exclude");
    fs::create_dir_all(exclude.parent().unwrap()).unwrap();
    fs::write(exclude, "cache.txt\n").unwrap();
    test.write("cache.txt", "mine\n");
    test.add_origin();
    test.git(&["push", "origin", "feature"]);
    test.git(&["branch", "--set-upstream-to=origin/feature"]);
    for operation in [
        rebase_onto(test.repository(), "feature"),
        pull(test.repository(), PullMode::Rebase),
    ] {
        round_trip(test.repository(), &operation);
        assert_eq!(test.read("cache.txt").as_deref(), Some("mine\n"));
    }
}

#[test]
fn all_forms_of_a_merge_are_reversible() {
    for mode in [
        MergeMode::Automatic,
        MergeMode::MergeCommit,
        MergeMode::Squash,
    ] {
        let test = two_branches();
        test.write("kept.txt", "unstaged\n");
        test.write("untracked.txt", "untracked\n");
        round_trip(
            test.repository(),
            &merge(test.repository(), "feature", mode),
        );
    }
    let test = two_branches();
    test.git(&["reset", "--hard", "HEAD~1"]);
    round_trip(
        test.repository(),
        &merge(test.repository(), "feature", MergeMode::FastForward),
    );
}

#[test]
fn a_tag_can_have_the_name_of_the_branch() {
    let test = two_branches();
    test.git(&["tag", "main", "main~1"]);
    test.git(&["tag", "feature", "main"]);
    let repository = test.repository();
    assert_eq!(repository.head().unwrap().branch(), Some("main"));
    let operation = commit_all(&test, "Change nothing else");
    test.write("kept.txt", "staged\n");
    test.git(&["add", "kept.txt"]);
    round_trip(repository, &operation);
    round_trip(
        repository,
        &reset(repository, "refs/heads/main~1", ResetMode::Hard),
    );
    for name in ["feature", "refs/heads/feature"] {
        round_trip(repository, &switch(name));
        redo(repository).unwrap();
        assert_eq!(repository.head().unwrap().branch(), Some("feature"));
        undo(repository).unwrap();
    }
}

#[test]
fn a_full_name_selects_a_branch_or_a_tag() {
    let test = two_branches();
    let feature = test.tip("refs/heads/feature").to_string();
    test.git(&["tag", "feature", "main~1"]);
    test.git(&["branch", "origin/feature", "main~1"]);
    test.add_origin();
    test.git(&["push", "origin", "refs/heads/feature"]);
    let repository = test.repository();
    let mode = MergeMode::Automatic;
    for (name, title, message) in [
        (
            "refs/heads/feature",
            "Merge feature into main",
            "Merge branch 'feature'",
        ),
        (
            "refs/remotes/origin/feature",
            "Merge origin/feature into main",
            "Merge remote-tracking branch 'origin/feature'",
        ),
    ] {
        round_trip(repository, &merge(repository, name, mode));
        redo(repository).unwrap();
        assert_eq!(repository.journal().unwrap()[0].title, title);
        assert_eq!(messages(&test, "-1"), [message]);
        assert_eq!(test.git(&["rev-parse", "HEAD^2"]), feature);
        undo(repository).unwrap();
        round_trip(repository, &merge(repository, name, MergeMode::Squash));
    }

    let target = "refs/tags/feature".to_owned();
    done(repository, &Operation::SwitchCommit { target });
    assert_eq!(repository.journal().unwrap()[0].title, "Switch to feature");
    assert_eq!(
        test.git(&["rev-parse", "HEAD"]),
        test.git(&["rev-parse", "main~1"])
    );

    test.git(&["branch", "--delete", "--force", "feature"]);
    done(repository, &switch("refs/remotes/origin/feature"));
    let refs = repository.refs().unwrap();
    let branch = refs.branches.iter().find(|branch| branch.name == "feature");
    let branch = branch.unwrap();
    assert_eq!(branch.tip.to_string(), feature);
    assert_eq!(branch.upstream.as_ref().unwrap().name, "origin/feature");
}

#[test]
fn branches_and_tags_come_back() {
    let test = two_branches();
    test.add_origin();
    test.git(&["push", "--set-upstream", "origin", "feature"]);
    test.git(&["branch", "same.name"]);
    test.git(&["tag", "--annotate", "--message=First", "v1"]);
    let repository = test.repository();
    let name = "work/日本語".to_owned();
    for switches in [true, false] {
        round_trip(
            repository,
            &Operation::CreateBranch {
                name: name.clone(),
                start: "origin/feature".to_owned(),
                switches,
            },
        );
    }
    let names = vec!["feature".to_owned(), "same.name".to_owned()];
    round_trip(repository, &Operation::DeleteBranches { names });
    round_trip(
        repository,
        &Operation::RenameBranch {
            from: "feature".to_owned(),
            to: name.clone(),
        },
    );
    round_trip(
        repository,
        &Operation::RenameBranch {
            from: "main".to_owned(),
            to: name,
        },
    );
    round_trip(repository, &Operation::DeleteTag { name: "v1".into() });
    for message in ["", "#1 is done"] {
        round_trip(
            repository,
            &Operation::CreateTag {
                name: "v2".to_owned(),
                target: "HEAD~1".to_owned(),
                message: message.to_owned(),
            },
        );
    }
    let target = "v1".to_owned();
    round_trip(repository, &Operation::SwitchCommit { target });
}

#[test]
fn a_branch_without_a_commit_can_get_another_name() {
    let test = TestRepository::new();
    round_trip(
        test.repository(),
        &Operation::RenameBranch {
            from: "main".to_owned(),
            to: "trunk".to_owned(),
        },
    );
}

#[test]
fn a_failed_operation_records_the_finished_part() {
    let test = two_branches();
    test.git(&["branch", "other"]);
    let before = state(test.repository());
    let names = vec!["other".to_owned(), "missing".to_owned()];
    let result = test
        .repository()
        .perform(&Operation::DeleteBranches { names }, &Control::default())
        .result;
    assert!(matches!(result, Err(Error::Command { .. })), "{result:?}");
    check_steps(test.repository(), &before);
}

#[test]
fn an_operation_returns_its_own_entry() {
    let test = conflicting_branches();
    let repository = test.repository();
    let entry = |operation: &Operation| repository.perform(operation, &Control::default()).entry;
    let latest = || repository.journal().unwrap().into_iter().next();
    assert!(entry(&create_branch("other")).is_some());
    assert_eq!(entry(&create_branch("other")), None, "the branch exists");
    assert_eq!(entry(&Operation::Fetch), None);
    // A failed operation can have changed a part of the repository.
    let names = vec!["other".to_owned(), "missing".to_owned()];
    let deletion = entry(&Operation::DeleteBranches { names });
    assert!(deletion.is_some());
    assert_eq!(deletion, latest());

    let merge = entry(&merge(repository, "feature", MergeMode::Automatic)).unwrap();
    assert!(merge.obstacle.is_some());
    assert_eq!(Some(&merge), latest().as_ref());
    // An undo of the branch has to wait for the merge, too.
    assert!(entry(&create_branch("other")).unwrap().obstacle.is_some());
    // The merge still waits, so its entry is not new.
    assert_eq!(entry(&proceed(repository)), None);
    resolve(&test, "both\n");
    let merge = entry(&proceed(repository)).unwrap();
    assert_eq!(merge.obstacle, None);
    assert_eq!(Some(merge), latest());
}

/// Returns the message of a step that did not start because the user saw another
/// state.
#[track_caller]
fn outdated(result: Result<JournalStep, Error>) -> String {
    assert!(matches!(result, Err(Error::Outdated(_))), "{result:?}");
    result.unwrap_err().to_string()
}

#[test]
fn a_step_needs_the_operation_that_the_user_saw() {
    let test = two_branches();
    let repository = test.repository();
    for name in ["one", "two", "three"] {
        done(repository, &create_branch(name));
    }
    let ids: Vec<u64> = repository
        .journal()
        .unwrap()
        .iter()
        .map(|it| it.id)
        .collect();
    let head = head(repository);
    assert_eq!(
        outdated(repository.undo(ids[1], &head)),
        "“Create the branch three” is the newest operation now. Nothing changed. Check the \
         list of operations, and try again"
    );
    // Another window performs an operation in the middle of a series.
    repository.undo(ids[0], &head).unwrap();
    done(repository, &create_branch("other"));
    let text = outdated(repository.undo(ids[1], &head));
    assert!(text.starts_with("“Create the branch other” is"), "{text}");
    let journal = repository.journal().unwrap();
    assert!(journal.iter().all(|entry| !entry.is_undone));

    repository.undo(journal[0].id, &head).unwrap();
    let text = outdated(repository.redo(ids[1], &head));
    assert!(
        text.contains("is the next operation to repeat now"),
        "{text}"
    );
}

#[test]
fn a_step_needs_the_position_that_the_user_saw() {
    let test = two_branches();
    let repository = test.repository();
    done(repository, &create_branch("other"));
    let id = repository.journal().unwrap()[0].id;
    let before = head(repository);
    let tip = test.commit("Unknown");
    let text = outdated(repository.undo(id, &before));
    assert!(text.starts_with("The branch main changed after"), "{text}");
    let step = repository.undo(id, &head(repository)).unwrap();
    assert_eq!(step.head.commit(), Some(tip));

    // The user can undo a commit before the window shows it.
    test.write("kept.txt", "changed\n");
    test.git(&["add", "kept.txt"]);
    let before = head(repository);
    done(repository, &commit(repository, "Change"));
    let id = repository.journal().unwrap()[0].id;
    let step = repository.undo(id, &before).unwrap();
    assert_eq!(step.head, before);
    test.commit("Unknown");
    let text = outdated(repository.redo(id, &before));
    assert!(text.starts_with("The branch main changed after"), "{text}");
}

#[test]
fn a_remote_branch_gets_a_local_branch() {
    let test = two_branches();
    test.add_origin();
    test.git(&["push", "origin", "feature"]);
    test.git(&["branch", "--delete", "--force", "feature"]);
    round_trip(test.repository(), &switch("origin/feature"));
    redo(test.repository()).unwrap();
    assert_eq!(
        test.git(&["rev-parse", "--abbrev-ref", "@{upstream}"]),
        "origin/feature"
    );
    done(test.repository(), &switch("main"));
    // The second time, the local branch exists.
    done(test.repository(), &switch("origin/feature"));
    assert_eq!(test.repository().head().unwrap().branch(), Some("feature"));
}

#[test]
fn stashes_come_back_to_their_position() {
    let test = two_branches();
    let repository = test.repository();
    for number in 1..=3 {
        test.write("kept.txt", format!("{number}\n"));
        test.write("new.txt", format!("{number}\n"));
        test.git_in(repository.root(), &["add", "new.txt"]);
        test.git(&["stash", "push", "--message", &format!("-stash {number}")]);
        test.commit(&format!("Empty {number}"));
    }
    for index in 0..3 {
        let id = test.tip(&format!("stash@{{{index}}}"));
        round_trip(repository, &Operation::DropStash { id });
        for drops in [true, false] {
            round_trip(repository, &Operation::ApplyStash { id, drops });
        }
    }
}

#[test]
fn a_new_stash_returns_to_the_files() {
    let test = two_branches();
    for includes_untracked in [true, false] {
        add_mixed_changes(&test);
        let save = Operation::SaveStash {
            message: "- a new layout".to_owned(),
            includes_untracked,
        };
        round_trip(test.repository(), &save);
        redo(test.repository()).unwrap();
        // The untracked files of the stash must disappear again.
        round_trip(
            test.repository(),
            &Operation::ApplyStash {
                id: test.tip("stash@{0}"),
                drops: true,
            },
        );
        undo(test.repository()).unwrap();
    }
}

#[test]
fn an_undo_keeps_the_stashes_of_other_programs() {
    let test = two_branches();
    test.write("kept.txt", "mine\n");
    let save = Operation::SaveStash {
        message: "Mine".to_owned(),
        includes_untracked: false,
    };
    done(test.repository(), &save);
    test.write("main.txt", "other\n");
    test.git(&["stash", "push", "--message", "Other"]);
    undo(test.repository()).unwrap();
    assert_eq!(test.read("kept.txt").as_deref(), Some("mine\n"));
    let stashes = test.git(&["stash", "list", "--format=%gs"]);
    assert_eq!(stashes, "On main: Other");
}

/// Creates a repository in which `main` and `feature` changed the same line.
fn conflicting_branches() -> TestRepository {
    let test = TestRepository::new();
    test.write("other.txt", "other\n");
    test.commit_file("file.txt", "start\n", "Start");
    test.git(&["switch", "--create", "feature"]);
    test.commit_file("file.txt", "feature\n", "Change on feature");
    test.commit_file("more.txt", "more\n", "More on feature");
    test.git(&["switch", "main"]);
    test.commit_file("file.txt", "main\n", "Change on main");
    test
}

#[test]
fn lines_can_be_discarded_during_an_interrupted_operation() {
    const LINES: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n";
    for name in ["merge", "rebase", "cherry-pick", "revert"] {
        println!("{name}");
        let test = conflicting_branches();
        test.commit_file("second.txt", "second\n", "Continue on main");
        let repository = test.repository();
        for branch in ["feature", "main"] {
            test.git(&["switch", branch]);
            test.commit_file("lines.txt", LINES, "Add lines");
        }
        let before = state(repository);
        interrupted(
            repository,
            &match name {
                "merge" => merge(repository, "feature", MergeMode::Automatic),
                "rebase" => rebase_onto(repository, "feature"),
                "cherry-pick" => cherry_pick(repository, &[test.tip("feature~2")]),
                _ => revert(repository, &[test.tip("main~3")]),
            },
        );
        test.write("lines.txt", LINES.replace("1\n2", "one\nnew\n2") + "end\n");

        let line = |without_undo| discard_lines(repository, "lines.txt", &[(0, 2)], without_undo);
        let result = repository.perform(&line(false), &Control::default()).result;
        assert!(matches!(result, Err(Error::Outdated(_))), "{result:?}");
        done(repository, &line(true));
        let content = LINES.replace("1\n2", "one\n2") + "end\n";
        assert_eq!(test.read("lines.txt"), Some(content));
        let part = discard_lines(repository, "lines.txt", &[(0, 0), (0, 1)], true);
        done(repository, &part);
        assert_eq!(test.read("lines.txt"), Some(format!("{LINES}end\n")));
        let rest = discard_lines(repository, "lines.txt", &[(0, 3)], true);
        done(repository, &rest);
        assert_eq!(test.read("lines.txt").as_deref(), Some(LINES));

        // The undo of the complete operation is the only way back.
        assert_eq!(repository.journal().unwrap().len(), 1);
        resolve(&test, "resolved\n");
        while repository.interruption().unwrap().is_some() {
            perform(repository, &proceed(repository));
        }
        check_steps(repository, &before);
    }
}

/// Git compares the times of the files before an abort, but not their content.
#[test]
fn a_file_with_its_old_content_does_not_block_an_abort() {
    const LINES: &str = "1\n2\n3\n4\n5\n";
    for name in ["merge", "rebase", "cherry-pick", "revert"] {
        for step in [abort, skip] {
            for path in ["lines.txt", "new.txt"] {
                let test = TestRepository::new();
                let repository = test.repository();
                test.write("lines.txt", LINES);
                test.commit_file("file.txt", "start\n", "Start");
                // The commit adds a file, or its reversal does.
                let write = |content: &str, has_file: bool| {
                    test.write("file.txt", format!("{content}\n"));
                    test.write("lines.txt", LINES.replace('3', content));
                    if has_file {
                        test.write("new.txt", LINES);
                    } else {
                        fs::remove_file(repository.root().join("new.txt")).unwrap();
                    }
                    test.commit(content);
                };
                test.git(&["switch", "--create", "feature"]);
                write("feature", true);
                if name == "revert" {
                    write("removal", false);
                } else {
                    test.git(&["switch", "main"]);
                }
                test.commit_file("file.txt", "main\n", "Change the same line");
                let before = state(repository);
                interrupted(
                    repository,
                    &match name {
                        "merge" => merge(repository, "feature", MergeMode::Automatic),
                        "rebase" => rebase_onto(repository, "feature"),
                        "cherry-pick" => cherry_pick(repository, &[test.tip("feature")]),
                        _ => revert(repository, &[test.tip("HEAD~1")]),
                    },
                );
                let step = step(repository);
                if name == "merge" && matches!(step, Operation::Skip { .. }) {
                    continue;
                }
                println!("{name}, {}, {path}", step.title());
                let content = test.read(path).unwrap();
                test.write(path, format!("{content}more\n"));
                done(
                    repository,
                    &discard_lines(repository, path, &[(0, 3)], true),
                );
                assert_eq!(test.read(path), Some(content));
                let file = fs::File::options()
                    .write(true)
                    .open(repository.root().join(path));
                file.unwrap().set_modified(UNIX_EPOCH).unwrap();
                let is_abort = matches!(step, Operation::Abort { .. });
                done(repository, &step);
                assert_eq!(repository.interruption().unwrap(), None);
                if is_abort || name != "rebase" {
                    pretty_assert(&state(repository), &before);
                }
            }
        }
    }
}

/// Resolves the conflict in `file.txt` with a new content.
fn resolve(test: &TestRepository, content: &str) {
    test.write("file.txt", content);
    let repository = test.repository();
    done(
        repository,
        &resolution(repository, &["file.txt"], Side::Edited),
    );
}

#[test]
fn a_merge_with_a_conflict_is_one_step() {
    for concludes_with_commit in [false, true] {
        let test = conflicting_branches();
        let repository = test.repository();
        test.write("other.txt", "unstaged\n");
        let before = state(repository);
        interrupted(
            repository,
            &merge(repository, "feature", MergeMode::Automatic),
        );

        let journal = repository.journal().unwrap();
        assert_eq!(journal[0].title, "Merge feature into main");
        assert!(journal[0].obstacle.is_some());
        assert!(matches!(undo(repository), Err(Error::NotPossible(_))));
        // Git explains why the merge cannot continue yet.
        let result = repository
            .perform(&proceed(repository), &Control::default())
            .result;
        assert!(matches!(result, Err(Error::Command { .. })), "{result:?}");

        resolve(&test, "both\n");
        let last = if concludes_with_commit {
            commit(repository, "Combine both")
        } else {
            proceed(repository)
        };
        done(repository, &last);
        let journal = repository.journal().unwrap();
        assert_eq!(journal.len(), 1);
        assert_eq!(journal[0].title, "Merge feature into main");
        assert_eq!(journal[0].obstacle, None);
        assert!(journal[0].commands.len() > 2, "{:?}", journal[0].commands);
        check_steps(repository, &before);
    }
}

#[test]
fn an_aborted_merge_leaves_no_entry() {
    let test = conflicting_branches();
    let repository = test.repository();
    done(repository, &commit_all_in(&test, "other.txt"));
    let before = state(repository);
    interrupted(
        repository,
        &merge(repository, "feature", MergeMode::Automatic),
    );
    done(repository, &abort(repository));
    pretty_assert(&state(repository), &before);
    let journal = repository.journal().unwrap();
    assert_eq!(journal.len(), 1);
    assert_eq!(journal[0].title, "Commit “Change”");
    assert_eq!(journal[0].obstacle, None);
    undo(repository).unwrap();
}

fn commit_all_in(test: &TestRepository, path: &str) -> Operation {
    test.write(path, "changed\n");
    test.git(&["add", path]);
    commit(test.repository(), "Change")
}

#[test]
fn a_deletion_during_a_merge_is_a_separate_step() {
    let test = conflicting_branches();
    let repository = test.repository();
    test.write("other.txt", "stashed\n");
    test.git(&["stash", "push"]);
    test.git(&["branch", "old", "main~1"]);
    let before = state(repository);
    interrupted(
        repository,
        &merge(repository, "feature", MergeMode::Automatic),
    );
    let id = test.tip("stash@{0}");
    done(repository, &Operation::DropStash { id });
    let names = vec!["old".to_owned()];
    done(repository, &Operation::DeleteBranches { names });
    assert!(matches!(undo(repository), Err(Error::NotPossible(_))));
    resolve(&test, "both\n");
    done(repository, &proceed(repository));

    let journal = repository.journal().unwrap();
    let titles: Vec<_> = journal.iter().map(|entry| entry.title.as_str()).collect();
    let expected = [
        "Merge feature into main",
        "Delete the branch old",
        &*format!("Delete the stash {}", id.short()),
    ];
    assert_eq!(titles, expected);
    assert!(journal.is_sorted_by(|newer, older| newer.id > older.id));
    for _ in 0..3 {
        undo(repository).unwrap();
    }
    pretty_assert(&state(repository), &before);
}

#[test]
fn an_operation_that_ended_in_a_terminal_leaves_no_entry() {
    let test = conflicting_branches();
    let repository = test.repository();
    interrupted(
        repository,
        &merge(repository, "feature", MergeMode::Automatic),
    );
    test.git(&["merge", "--abort"]);
    assert!(repository.journal().unwrap().is_empty());
    assert!(matches!(undo(repository), Err(Error::NothingToUndo)));
    // Another operation waits now. The journal must not mix both.
    let id = test.tip("feature~1");
    repository
        .call(["cherry-pick", &id.to_string()])
        .output()
        .unwrap_err();
    assert!(repository.journal().unwrap().is_empty());
    resolve(&test, "both\n");
    done(repository, &proceed(repository));
    assert!(repository.journal().unwrap().is_empty());

    interrupted(
        repository,
        &merge(repository, "feature", MergeMode::Automatic),
    );
    test.git(&["merge", "--abort"]);
    // The kind and the start are the same, but the other side is different.
    let other = test.git(&["rev-parse", "feature~1"]);
    let conflict = repository.call(["merge", &other]).output();
    conflict.unwrap_err();
    assert!(repository.journal().unwrap().is_empty());
}

#[test]
fn a_failed_operation_does_not_end_the_operation_of_another_app() {
    let test = conflicting_branches();
    let repository = test.repository();
    test.write("other.txt", "staged\n");
    test.git(&["add", "other.txt"]);
    // The commands stand for a terminal, which starts a rebase while the hook runs.
    let command = "unset GIT_DIR GIT_INDEX_FILE; git rebase --autostash feature; exit 1";
    add_hook(&test, "pre-commit", command);
    let commit = commit(repository, "Change");
    let result = repository.perform(&commit, &Control::default()).result;
    assert!(matches!(result, Err(Error::Command { .. })), "{result:?}");
    assert!(repository.interruption().unwrap().is_some());
    assert!(repository.stashes().unwrap().is_empty());
    test.git(&["rebase", "--abort"]);
    assert_eq!(repository.head().unwrap().branch(), Some("main"));
    assert_eq!(test.read("other.txt").as_deref(), Some("staged\n"));
}

#[test]
fn conflicts_can_keep_one_side_or_the_deletion() {
    let test = TestRepository::new();
    for name in ["both.txt", "ours.txt", "theirs.txt"] {
        test.write(name, "start\n");
    }
    test.commit("Start");
    test.git(&["switch", "--create", "feature"]);
    let root = test.repository().root();
    test.write("both.txt", "theirs\n");
    test.write("ours.txt", "theirs\n");
    fs::remove_file(root.join("theirs.txt")).unwrap();
    test.commit("Feature");
    test.git(&["switch", "main"]);
    test.write("both.txt", "ours\n");
    test.write("theirs.txt", "ours\n");
    fs::remove_file(root.join("ours.txt")).unwrap();
    test.commit("Main");
    let paths = ["both.txt", "ours.txt", "theirs.txt"];
    let before = state(test.repository());
    for (side, expected) in [
        (Side::Ours, [Some("ours\n"), None, Some("ours\n")]),
        (Side::Theirs, [Some("theirs\n"), Some("theirs\n"), None]),
    ] {
        interrupted(
            test.repository(),
            &merge(test.repository(), "feature", MergeMode::Automatic),
        );
        let result = test
            .repository()
            .perform(
                &resolution(test.repository(), &["other.txt"], side),
                &Control::default(),
            )
            .result;
        assert!(matches!(result, Err(Error::NotPossible(_))), "{result:?}");
        done(
            test.repository(),
            &resolution(test.repository(), &paths, side),
        );
        let content = paths.map(|name| test.read(name));
        assert_eq!(
            content.each_ref().map(|content| content.as_deref()),
            expected
        );
        done(test.repository(), &proceed(test.repository()));
        check_steps(test.repository(), &before);
    }
}

#[test]
fn a_stash_with_a_conflict_is_reversible_at_once() {
    let test = TestRepository::new();
    test.commit_file("file.txt", "start\n", "Start");
    test.write("file.txt", "stash\n");
    test.git(&["stash", "push"]);
    test.commit_file("file.txt", "main\n", "Main");
    let before = state(test.repository());
    let pop = Operation::ApplyStash {
        id: test.tip("stash@{0}"),
        drops: true,
    };
    interrupted(test.repository(), &pop);
    check_steps(test.repository(), &before);
}

#[test]
fn a_rebase_with_changes_is_reversible() {
    let test = two_branches();
    test.git(&["switch", "feature"]);
    add_mixed_changes(&test);
    round_trip(test.repository(), &rebase_onto(test.repository(), "main"));
}

#[test]
fn a_rebase_with_conflicts_is_one_step() {
    let test = conflicting_branches();
    let repository = test.repository();
    test.git(&["switch", "feature"]);
    test.write("other.txt", "unstaged\n");
    let before = state(repository);
    let onto = || rebase_onto(repository, "main");
    interrupted(repository, &onto());
    done(repository, &abort(repository));
    pretty_assert(&state(repository), &before);

    interrupted(repository, &onto());
    resolve(&test, "both\n");
    done(repository, &proceed(repository));
    assert_eq!(repository.journal().unwrap().len(), 1);
    check_steps(repository, &before);

    interrupted(repository, &onto());
    done(repository, &skip(repository));
    assert_eq!(messages(&test, "main..HEAD"), ["More on feature"]);
    check_steps(repository, &before);
}

#[test]
fn a_rebase_can_leave_a_stash_with_a_conflict() {
    let test = conflicting_branches();
    let repository = test.repository();
    test.git(&["switch", "--create", "third", "main~1"]);
    test.commit_file("third.txt", "third\n", "Third");
    test.write("file.txt", "unstaged\n");
    let before = state(repository);
    interrupted(repository, &rebase_onto(repository, "main"));
    assert_eq!(test.git(&["stash", "list", "--format=%gs"]), "autostash");
    check_steps(repository, &before);
}

#[test]
fn a_rebase_moves_other_branches_back() {
    let test = two_branches();
    test.git(&["switch", "feature"]);
    test.git(&["branch", "lower"]);
    test.git(&["branch", "unrelated", "main"]);
    test.commit_file("more.txt", "more\n", "More");
    test.git(&["config", "rebase.updateRefs", "true"]);
    let lower = test.tip("lower");
    round_trip(test.repository(), &rebase_onto(test.repository(), "main"));
    redo(test.repository()).unwrap();
    assert_ne!(test.tip("lower"), lower);
}

/// Creates a branch with four commits of different files.
fn four_commits() -> (TestRepository, Vec<Oid>) {
    let test = TestRepository::new();
    let commits = (1..=4)
        .map(|number| {
            let path = format!("{number}.txt");
            test.commit_file(&path, &format!("{number}\n"), &format!("Commit {number}"))
        })
        .collect();
    (test, commits)
}

#[test]
fn commits_can_change_their_order_and_their_messages() {
    use RebaseAction::{Drop, Fixup, Pick, Squash};
    let (test, commits) = four_commits();
    test.write("1.txt", "unstaged\n");
    let [first, second, third, fourth] = commits[..] else {
        panic!("four commits");
    };
    let cases = [
        (
            vec![
                step(fourth, Pick, None),
                step(second, Pick, Some("# 2\n\n-new 'text'")),
                step(third, Pick, None),
            ],
            vec!["Commit 4", "# 2\n\n-new 'text'", "Commit 3"],
        ),
        (
            vec![
                step(second, Pick, None),
                step(third, Squash, None),
                step(fourth, Fixup, None),
            ],
            vec!["Commit 2\n\nCommit 3"],
        ),
        (
            vec![
                step(second, Pick, Some("New 2")),
                step(third, Fixup, None),
                step(fourth, Squash, Some("#4 combined\n\n# body")),
            ],
            vec!["#4 combined\n\n# body"],
        ),
        (
            vec![
                step(second, Drop, None),
                step(third, Pick, None),
                step(fourth, Drop, Some("ignored")),
            ],
            vec!["Commit 3"],
        ),
    ];
    for (steps, expected) in cases {
        let repository = test.repository();
        round_trip(repository, &rebase(repository, Some(first), steps));
        redo(test.repository()).unwrap();
        assert_eq!(messages(&test, &format!("{first}..HEAD")), expected);
        undo(test.repository()).unwrap();
    }
}

#[test]
fn a_rebase_can_change_the_first_commit() {
    use RebaseAction::{Fixup, Pick};
    let (test, commits) = four_commits();
    let steps = vec![
        step(commits[1], Pick, None),
        step(commits[0], Fixup, Some("A new start")),
        step(commits[2], Pick, None),
        step(commits[3], Pick, None),
    ];
    let repository = test.repository();
    round_trip(repository, &rebase(repository, None, steps));
    redo(test.repository()).unwrap();
    assert_eq!(
        messages(&test, "HEAD"),
        ["A new start", "Commit 3", "Commit 4"]
    );
    let author = test.git(&["log", "--format=%an %at", "--reverse"]);
    assert!(author.starts_with("Test Author 1700000060\n"), "{author}");
}

#[test]
fn the_first_commit_can_move_or_disappear() {
    use RebaseAction::{Drop, Pick, Squash};
    let (test, commits) = four_commits();
    add_mixed_changes(&test);
    let [first, second, third, fourth] = commits[..] else {
        panic!("four commits");
    };
    let cases = [
        (
            vec![
                step(fourth, Pick, None),
                step(third, Pick, None),
                step(second, Pick, None),
                step(first, Pick, None),
            ],
            vec!["Commit 4", "Commit 3", "Commit 2", "Commit 1"],
        ),
        (
            vec![
                step(first, Drop, None),
                step(second, Pick, None),
                step(third, Drop, None),
                step(fourth, Pick, Some("New 4")),
            ],
            vec!["Commit 2", "New 4"],
        ),
        (
            vec![
                step(first, Pick, None),
                step(second, Squash, Some("Start")),
                step(third, Squash, None),
                step(fourth, Drop, None),
            ],
            vec!["Start\n\nCommit 3"],
        ),
    ];
    let repository = test.repository();
    for (steps, expected) in cases {
        round_trip(repository, &rebase(repository, None, steps));
        redo(repository).unwrap();
        assert_eq!(messages(&test, "HEAD"), expected);
        undo(repository).unwrap();
    }
}

#[test]
fn a_rebase_of_the_first_commit_can_stop() {
    use RebaseAction::{Drop, Edit, Pick};
    let test = TestRepository::new();
    let commits: Vec<Oid> = (0..3)
        .map(|number| test.commit_file("a.txt", &format!("{number}\n"), &format!("C{number}")))
        .collect();
    let repository = test.repository();
    let before = state(repository);
    let steps = |first| {
        vec![
            step(commits[0], first, None),
            step(commits[1], Pick, None),
            step(commits[2], Pick, None),
        ]
    };
    // Without the first commit, the file of the second one is missing.
    interrupted(repository, &rebase(repository, None, steps(Drop)));
    done(repository, &abort(repository));
    pretty_assert(&state(repository), &before);
    interrupted(repository, &rebase(repository, None, steps(Drop)));
    done(
        repository,
        &resolution(repository, &["a.txt"], Side::Theirs),
    );
    done(repository, &proceed(repository));
    assert_eq!(messages(&test, "HEAD"), ["C1", "C2"]);
    check_steps(repository, &before);

    // The user can also create the commit.
    interrupted(repository, &rebase(repository, None, steps(Drop)));
    done(
        repository,
        &resolution(repository, &["a.txt"], Side::Theirs),
    );
    let own = Operation::Commit {
        message: "Own".to_owned(),
        amends: false,
        head: head(repository),
    };
    done(repository, &own);
    done(repository, &proceed(repository));
    assert_eq!(messages(&test, "HEAD"), ["Own", "C2"]);
    check_steps(repository, &before);

    interrupted(repository, &rebase(repository, None, steps(Edit)));
    done(repository, &amend(repository, "Start"));
    done(repository, &proceed(repository));
    assert_eq!(messages(&test, "HEAD"), ["Start", "C1", "C2"]);
    check_steps(repository, &before);
}

#[test]
fn impossible_steps_do_not_start_a_rebase() {
    use RebaseAction::{Drop, Fixup};
    let (test, commits) = four_commits();
    let before = state(test.repository());
    let drop_all = commits.iter().map(|id| step(*id, Drop, None)).collect();
    let combine_first = vec![step(commits[0], Drop, None), step(commits[1], Fixup, None)];
    for operation in [
        rebase(test.repository(), None, drop_all),
        rebase(test.repository(), None, combine_first),
        rebase(test.repository(), Some(commits[3]), Vec::new()),
    ] {
        let result = test
            .repository()
            .perform(&operation, &Control::default())
            .result;
        assert!(result.is_err(), "{result:?}");
        pretty_assert(&state(test.repository()), &before);
    }
}

#[test]
fn a_rebase_stops_for_a_change_of_a_commit() {
    use RebaseAction::{Edit, Pick};
    let (test, commits) = four_commits();
    let repository = test.repository();
    let before = state(repository);
    let steps = vec![
        step(commits[1], Edit, Some("Changed")),
        step(commits[2], Pick, None),
        step(commits[3], Edit, None),
    ];
    interrupted(repository, &rebase(repository, Some(commits[0]), steps));
    assert_eq!(messages(&test, "-1"), ["Changed"]);
    test.write("2.txt", "changed\n");
    done(
        repository,
        &Operation::Stage {
            paths: vec!["2.txt".into()],
        },
    );
    done(repository, &amend(repository, "Changed again"));
    interrupted(repository, &proceed(repository));
    assert!(matches!(undo(repository), Err(Error::NotPossible(_))));
    done(repository, &proceed(repository));
    let expected = ["Commit 1", "Changed again", "Commit 3", "Commit 4"];
    assert_eq!(messages(&test, "HEAD"), expected);
    assert_eq!(repository.journal().unwrap().len(), 1);
    check_steps(repository, &before);
}

#[test]
fn a_skipped_commit_does_not_give_its_message_to_another_commit() {
    use RebaseAction::Pick;
    let test = TestRepository::new();
    let commits: Vec<Oid> = (0..4)
        .map(|number| test.commit_file("a.txt", &format!("{number}\n"), &format!("C{number}")))
        .collect();
    // Without the commit between them, the last commit has a conflict.
    let steps = vec![
        step(commits[1], Pick, None),
        step(commits[3], Pick, Some("Lost")),
    ];
    let repository = test.repository();
    interrupted(repository, &rebase(repository, Some(commits[0]), steps));
    done(repository, &skip(repository));
    assert_eq!(messages(&test, "HEAD"), ["C0", "C1"]);
}

#[test]
fn copied_and_reversed_commits_disappear() {
    let test = two_branches();
    add_mixed_changes(&test);
    test.git(&["stash", "push"]);
    test.write("untracked.txt", "untracked\n");
    let ids = [test.tip("feature")];
    round_trip(test.repository(), &cherry_pick(test.repository(), &ids));
    let ids = [test.tip("HEAD"), test.tip("HEAD~1")];
    round_trip(test.repository(), &revert(test.repository(), &ids));
}

#[test]
fn a_sequence_of_copies_with_a_conflict_is_one_step() {
    let test = conflicting_branches();
    let repository = test.repository();
    let before = state(repository);
    let ids = [test.tip("feature~1"), test.tip("feature")];
    interrupted(repository, &cherry_pick(repository, &ids));
    resolve(&test, "both\n");
    // The commit ends only the first copy. The second copy still waits.
    done(repository, &commit(repository, "Both"));
    assert!(matches!(undo(repository), Err(Error::NotPossible(_))));
    done(repository, &proceed(repository));
    assert_eq!(messages(&test, "HEAD~2.."), ["Both", "More on feature"]);
    check_steps(repository, &before);
}

/// Adds a second clone, and pushes a commit from it.
fn push_from_another_clone(test: &TestRepository, path: &str, content: &str) {
    let origin = test.add_origin();
    test.git(&["push", "--set-upstream", "origin", "main"]);
    let clone = test.beside("clone");
    let names = [&origin, &clone].map(|path| path.to_string_lossy().into_owned());
    test.git(&["clone", "--branch", "main", &names[0], &names[1]]);
    fs::write(clone.join(path), content).unwrap();
    test.git_in(&clone, &["add", "--all"]);
    test.git_in(&clone, &["commit", "--message", "Remote"]);
    test.git_in(&clone, &["push"]);
}

#[test]
fn all_forms_of_a_pull_are_reversible() {
    for mode in [PullMode::FastForward, PullMode::Rebase, PullMode::Merge] {
        let test = two_branches();
        push_from_another_clone(&test, "remote.txt", "remote\n");
        if mode != PullMode::FastForward {
            test.commit_file("local.txt", "local\n", "Local");
        }
        test.write("kept.txt", "unstaged\n");
        let exclude = test.repository().git_folder().join("info/exclude");
        fs::create_dir_all(exclude.parent().unwrap()).unwrap();
        fs::write(exclude, "remote.txt\n").unwrap();
        test.write("remote.txt", "mine\n");
        round_trip(test.repository(), &pull(test.repository(), mode));
        // The second pull has no effect, so an undo still reverses the first one.
        redo(test.repository()).unwrap();
        done(test.repository(), &pull(test.repository(), mode));
        assert_eq!(test.repository().journal().unwrap().len(), 1);
    }
}

#[test]
fn a_pull_does_not_combine_without_permission() {
    let test = two_branches();
    push_from_another_clone(&test, "remote.txt", "remote\n");
    test.commit_file("local.txt", "local\n", "Local");
    let before = state(test.repository());
    let operation = pull(test.repository(), PullMode::FastForward);
    let result = test
        .repository()
        .perform(&operation, &Control::default())
        .result;
    assert!(matches!(result, Err(Error::Command { .. })), "{result:?}");
    pretty_assert(&state(test.repository()), &before);
    assert!(test.repository().journal().unwrap().is_empty());
}

#[test]
fn other_working_trees_are_not_affected() {
    let test = two_branches();
    let path = test.beside("linked");
    test.git(&["worktree", "add", &path.to_string_lossy(), "feature"]);
    let linked = Repository::open(test.repository().git(), &path).unwrap();
    let main = state(test.repository());

    // Each working tree has its own list.
    fs::write(path.join("kept.txt"), "linked\n").unwrap();
    let before = state(&linked);
    done(
        &linked,
        &Operation::Stage {
            paths: vec!["kept.txt".into()],
        },
    );
    let staged = state(&linked);
    done(&linked, &commit(&linked, "In the linked working tree"));
    assert!(test.repository().journal().unwrap().is_empty());
    check_steps(&linked, &staged);
    done(
        &linked,
        &Operation::Unstage {
            paths: vec!["kept.txt".into()],
        },
    );
    pretty_assert(&state(&linked), &before);
    pretty_assert(&state(test.repository()), &main);

    // A rename also changes the position of the other working tree.
    let rename = Operation::RenameBranch {
        from: "feature".to_owned(),
        to: "renamed".to_owned(),
    };
    done(test.repository(), &rename);
    assert_eq!(linked.head().unwrap().branch(), Some("renamed"));
    undo(test.repository()).unwrap();
    pretty_assert(&state(&linked), &before);
}

#[test]
fn a_branch_in_another_working_tree_does_not_move() {
    let test = two_branches();
    let create = Operation::CreateBranch {
        name: "new".to_owned(),
        start: "main".to_owned(),
        switches: false,
    };
    done(test.repository(), &create);
    let path = test.beside("linked");
    test.git(&["worktree", "add", &path.to_string_lossy(), "new"]);
    let before = state(test.repository());
    let result = undo(test.repository());
    assert!(matches!(result, Err(Error::NotPossible(_))), "{result:?}");
    pretty_assert(&state(test.repository()), &before);
}

#[test]
fn commits_of_other_working_trees_survive_the_undo_of_a_long_merge() {
    let test = conflicting_branches();
    let path = test.beside("linked");
    test.git(&["worktree", "add", "-b", "parallel", &path.to_string_lossy()]);
    interrupted(
        test.repository(),
        &merge(test.repository(), "feature", MergeMode::Automatic),
    );
    // Another program works while the user resolves the conflict.
    test.git_in(&path, &["commit", "--allow-empty", "--message", "Parallel"]);
    fs::write(path.join("other.txt"), "parallel\n").unwrap();
    test.git_in(&path, &["stash", "push", "--message", "Parallel"]);
    let parallel = test.tip("parallel");
    resolve(&test, "both\n");
    done(test.repository(), &proceed(test.repository()));
    undo(test.repository()).unwrap();
    assert_eq!(test.tip("parallel"), parallel);
    assert_eq!(
        test.git(&["stash", "list", "--format=%gs"]),
        "On parallel: Parallel"
    );
}

#[test]
fn files_and_folders_can_replace_each_other() {
    let test = TestRepository::new();
    test.write("a", "file\n");
    test.write("b/c/d", "in a folder\n");
    test.write("Readme", "text\n");
    test.commit("Start");
    test.git(&["switch", "--create", "feature"]);
    let root = test.repository().root();
    fs::remove_file(root.join("a")).unwrap();
    test.write("a/x/y", "in a folder\n");
    test.git(&["rm", "-r", "b"]);
    test.write("b", "file\n");
    test.git(&["mv", "Readme", "README"]);
    test.commit("Swap");
    round_trip(test.repository(), &switch("main"));
}

#[test]
fn a_restored_file_has_the_line_breaks_of_its_attributes() {
    let test = TestRepository::new();
    test.commit_file("a.md", "1\n2\n", "Start");
    test.git(&["switch", "--create", "windows"]);
    test.write(".gitattributes", "*.txt text eol=crlf\n");
    test.commit_file("b.txt", "1\r\n2\r\n", "Use other line breaks");
    test.git(&["config", "core.safecrlf", "true"]);
    round_trip(test.repository(), &switch("main"));
    // A file with both kinds of line breaks must not block the operation.
    test.write("b.txt", "1\n2\r\n");
    done(test.repository(), &discard(&["b.txt"]));
}

#[test]
fn hidden_changes_of_a_file_survive() {
    let test = two_branches();
    test.git(&["update-index", "--skip-worktree", "shared.txt"]);
    test.write("shared.txt", "hidden\n");
    let files = |test: &TestRepository| test.read("shared.txt");
    let result = test
        .repository()
        .perform(
            &reset(test.repository(), "feature", ResetMode::Hard),
            &Control::default(),
        )
        .result;
    if result.is_ok() {
        undo(test.repository()).unwrap();
    }
    assert_eq!(files(&test).as_deref(), Some("hidden\n"));
}

#[test]
fn files_outside_of_a_sparse_checkout_stay_away() {
    let test = TestRepository::new();
    test.write("in/a.txt", "1\n");
    test.commit_file("out/b.txt", "1\n", "Start");
    test.git(&["switch", "--create", "feature"]);
    test.write("in/a.txt", "2\n");
    test.write("out/c.txt", "2\n");
    test.commit_file("out/b.txt", "2\n", "Change");
    test.git(&["sparse-checkout", "set", "in"]);
    round_trip(test.repository(), &switch("main"));
    assert_eq!(test.git(&["status", "--short"]), "");
    assert_eq!(test.read("out/b.txt"), None);
}

#[test]
fn an_undo_does_not_touch_submodules() {
    let test = two_branches();
    let library = test.beside("library");
    let name = library.to_string_lossy().into_owned();
    test.git(&["init", &name]);
    test.git_in(&library, &["commit", "--allow-empty", "--message", "One"]);
    test.git(&["submodule", "add", &name, "library"]);
    test.commit("Add the library");
    test.git(&["switch", "--create", "newer"]);
    let folder = test.repository().root().join("library");
    test.git_in(&folder, &["commit", "--allow-empty", "--message", "Two"]);
    test.commit("Use a newer library");
    let newer = test.git_in(&folder, &["rev-parse", "HEAD"]);
    done(test.repository(), &switch("main"));
    undo(test.repository()).unwrap();
    redo(test.repository()).unwrap();
    undo(test.repository()).unwrap();
    assert_eq!(test.git_in(&folder, &["rev-parse", "HEAD"]), newer);
    assert_eq!(test.git(&["status", "--short"]), "");

    test.git_in(&folder, &["commit", "--allow-empty", "--message", "Three"]);
    let result = test
        .repository()
        .perform(&discard(&["library"]), &Control::default())
        .result;
    assert!(matches!(result, Err(Error::NotPossible(_))), "{result:?}");
}

#[test]
fn a_second_attempt_completes_a_failed_undo() {
    let test = two_branches();
    add_mixed_changes(&test);
    let before = state(test.repository());
    done(test.repository(), &switch("feature"));
    // Another command locks the branches, so only the last part fails.
    let lock = test.repository().git_folder().join("HEAD.lock");
    fs::write(&lock, "").unwrap();
    let result = undo(test.repository());
    assert!(matches!(result, Err(Error::Command { .. })), "{result:?}");
    fs::remove_file(&lock).unwrap();
    undo(test.repository()).unwrap();
    pretty_assert(&state(test.repository()), &before);
}

#[test]
fn a_locked_index_blocks_an_undo_without_a_change() {
    let test = two_branches();
    done(test.repository(), &switch("feature"));
    let after = state(test.repository());
    let lock = test.repository().git_folder().join("index.lock");
    fs::write(&lock, "").unwrap();
    undo(test.repository()).unwrap_err();
    pretty_assert(&state(test.repository()), &after);
    fs::remove_file(&lock).unwrap();
    undo(test.repository()).unwrap();
}

#[test]
fn a_new_operation_removes_the_steps_that_are_undone() {
    let test = two_branches();
    let repository = test.repository();
    assert!(matches!(undo(repository), Err(Error::NothingToUndo)));
    for name in ["one", "two", "three"] {
        done(repository, &create_branch(name));
    }
    undo(repository).unwrap();
    undo(repository).unwrap();
    let undone = || {
        let journal = repository.journal().unwrap();
        journal
            .iter()
            .map(|entry| entry.is_undone)
            .collect::<Vec<_>>()
    };
    assert_eq!(undone(), [true, true, false]);
    // These operations are not in the list, so they keep the undone steps.
    done(repository, &Operation::Fetch);
    assert_eq!(redo(repository).unwrap().title, "Create the branch two");
    done(repository, &create_branch("four"));
    assert_eq!(undone(), [false, false, false]);
    assert!(matches!(redo(repository), Err(Error::NothingToUndo)));
    let ids: BTreeSet<u64> = repository
        .journal()
        .unwrap()
        .iter()
        .map(|entry| entry.id)
        .collect();
    assert_eq!(ids.len(), 3);
}

fn create_branch(name: &str) -> Operation {
    Operation::CreateBranch {
        name: name.to_owned(),
        start: "HEAD".to_owned(),
        switches: false,
    }
}

#[test]
fn old_operations_cannot_be_undone() {
    let test = two_branches();
    done(test.repository(), &create_branch("one"));
    let path = test.repository().git_folder().join("nenrin/journal.json");
    let content = fs::read_to_string(&path).unwrap();
    let time = test.repository().journal().unwrap()[0].performed_at;
    let earlier = time - OBJECT_LIFETIME - 1;
    let old = content.replace(
        &format!(r#""performed_at":{time}"#),
        &format!(r#""performed_at":{earlier}"#),
    );
    fs::write(&path, old).unwrap();
    assert!(test.repository().journal().unwrap()[0].obstacle.is_some());
    assert!(matches!(
        undo(test.repository()),
        Err(Error::NotPossible(_))
    ));
}

#[test]
fn a_damaged_list_counts_as_empty() {
    let test = two_branches();
    done(test.repository(), &create_branch("one"));
    let path = test.repository().git_folder().join("nenrin/journal.json");
    for content in [
        "",
        "{",
        r#"{"version":99,"next_id":1,"entries":[],"pending":null}"#,
    ] {
        fs::write(&path, content).unwrap();
        assert!(test.repository().journal().unwrap().is_empty());
        assert!(matches!(undo(test.repository()), Err(Error::NothingToUndo)));
    }
    done(test.repository(), &create_branch("two"));
    assert_eq!(test.repository().journal().unwrap().len(), 1);
}

/// Makes all objects of a repository older than the time that Git keeps them.
fn make_objects_old(folder: &Path) {
    let time = std::time::SystemTime::now() - std::time::Duration::from_secs(30 * 24 * 60 * 60);
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            make_objects_old(&path);
        } else {
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(time).unwrap();
        }
    }
}

#[test]
fn the_garbage_collection_keeps_old_commits_of_a_deleted_branch() {
    let test = two_branches();
    test.git(&["config", "core.logAllRefUpdates", "false"]);
    test.git(&["tag", "--annotate", "--message=First", "v1", "feature"]);
    test.git(&["reflog", "expire", "--expire=now", "--all"]);
    let before = state(test.repository());
    make_objects_old(&test.repository().git_folder().join("objects"));
    done(
        test.repository(),
        &Operation::DeleteTag { name: "v1".into() },
    );
    let names = vec!["feature".to_owned()];
    done(test.repository(), &Operation::DeleteBranches { names });
    test.git(&["gc", "--prune=2.weeks.ago"]);
    undo(test.repository()).unwrap();
    undo(test.repository()).unwrap();
    pretty_assert(&state(test.repository()), &before);
    test.git(&["fsck", "--full", "--strict"]);
}

#[test]
fn missing_objects_are_an_obstacle() {
    let test = two_branches();
    test.write("kept.txt", "unstaged\n");
    done(test.repository(), &discard(&["kept.txt"]));
    test.git(&["prune", "--expire=now"]);
    let obstacle = test.repository().journal().unwrap()[0].obstacle.clone();
    assert_eq!(obstacle.as_deref(), Some(OBJECTS_ARE_MISSING));
    assert!(matches!(
        undo(test.repository()),
        Err(Error::NotPossible(_))
    ));
}
