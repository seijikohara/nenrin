//! Tests of files in Git LFS. They need the program `git-lfs`, except the tests of a Mac
//! without the program.

use super::*;
use crate::{
    DiffContent, DiffOptions, DiffTarget, LfsFile, LineSelection, PatchTarget, RemoteBranchName,
    testing::{git, git_from, git_with_lfs},
};

/// The filter of Git LFS in the format of a file with settings.
const FILTER: &str = "[filter \"lfs\"]\n\
                      clean = git-lfs clean -- %f\n\
                      smudge = git-lfs smudge -- %f\n\
                      process = git-lfs filter-process\n\
                      required = true\n";

/// Creates a repository in which `main` and `feature` have other versions of a large
/// file. Returns `None` if the Mac has no Git LFS.
fn with_large_file() -> Option<TestRepository> {
    let test = TestRepository::with_git(&git_with_lfs()?);
    test.git(&["lfs", "install", "--local"]);
    test.git(&["lfs", "track", "*.bin"]);
    test.write("kept.txt", "kept\n");
    test.write("data.bin", "one\n");
    test.commit("Start");
    test.git(&["switch", "--create", "feature"]);
    test.write("data.bin", "feature\n");
    test.write("more.bin", "more\n");
    test.commit("Work on the feature");
    test.git(&["switch", "main"]);
    test.commit_file("main.txt", "main\n", "Work on main");
    Some(test)
}

fn unstaged(test: &TestRepository, path: &str) -> crate::FileDiff {
    let target = DiffTarget::Unstaged { path: path.into() };
    let diff = test.repository().diff(&target, DiffOptions::default());
    diff.unwrap()
}

/// Returns the sizes of both versions in the difference.
fn sizes(test: &TestRepository, path: &str) -> (Option<u64>, Option<u64>) {
    let content = unstaged(test, path).content;
    let DiffContent::Lfs { from, to } = content else {
        panic!("{content:?}");
    };
    let size = |file: Option<LfsFile>| file.map(|file| file.size);
    (size(from), size(to))
}

#[test]
fn large_files_come_back() {
    let Some(test) = with_large_file() else {
        return;
    };
    let repository = test.repository();
    round_trip(repository, &switch("feature"));
    round_trip(
        repository,
        &merge(repository, "feature", MergeMode::Automatic),
    );
    round_trip(repository, &rebase_onto(repository, "feature"));
    round_trip(repository, &cherry_pick(repository, &[test.tip("feature")]));
    test.write("data.bin", "changed\n");
    test.write("new.bin", "new\n");
    assert_eq!(sizes(&test, "data.bin"), (Some(4), Some(8)));
    assert_eq!(sizes(&test, "new.bin"), (None, Some(4)));
    round_trip(repository, &reset(repository, "feature", ResetMode::Hard));
    round_trip(repository, &discard(&["data.bin"]));
    let save = Operation::SaveStash {
        message: String::new(),
        includes_untracked: true,
    };
    round_trip(repository, &save);
    round_trip(repository, &commit_all(&test, "Change large files"));
}

/// The commit contains the content itself, because the file is older than the use of Git LFS.
#[test]
fn the_changes_of_a_large_file_without_a_pointer_come_back() {
    let Some(git) = git_with_lfs() else {
        return;
    };
    let test = TestRepository::with_git(&git);
    let repository = test.repository();
    stashes::keep_index_old(&test);
    test.git(&["lfs", "install", "--local"]);
    test.commit_file("data.bin", "one\n", "Start");
    test.git(&["lfs", "track", "*.bin"]);
    test.git(&["add", ".gitattributes"]);
    test.git(&["commit", "--message", "Use Git LFS"]);
    test.write("data.bin", "changed\n");
    let save = Operation::SaveStash {
        message: String::new(),
        includes_untracked: false,
    };
    for operation in [save, reset(repository, "HEAD", ResetMode::Hard)] {
        round_trip(repository, &operation);
        assert_eq!(test.read("data.bin").as_deref(), Some("changed\n"));
    }
}

#[test]
fn a_part_of_a_large_file_cannot_change() {
    let Some(test) = with_large_file() else {
        return;
    };
    let repository = test.repository();
    test.write("data.bin", "changed\n");
    let before = state(repository);
    let fingerprint = unstaged(&test, "data.bin").fingerprint;
    // The lines of the pointer: the version, both hashes, and both sizes.
    for lines in [vec![(0, 1), (0, 3)], (1..5).map(|line| (0, line)).collect()] {
        for target in [PatchTarget::Stage, PatchTarget::Discard] {
            let operation = Operation::ApplyLines {
                target,
                path: "data.bin".into(),
                lines: lines.iter().copied().collect::<LineSelection>(),
                fingerprint,
                without_undo: false,
            };
            let result = repository.perform(&operation, &Control::default()).result;
            let Err(Error::NotPossible(reason)) = result else {
                panic!("{operation:?}: {result:?}");
            };
            assert!(reason.contains("Git LFS"), "{reason}");
            pretty_assert(&state(repository), &before);
        }
    }
    let paths = vec!["data.bin".into()];
    done(repository, &Operation::Stage { paths });
    assert_eq!(test.git(&["status", "--short"]), "M  data.bin");
}

#[test]
fn a_conflict_offers_both_versions_of_a_large_file() {
    let Some(test) = with_large_file() else {
        return;
    };
    let repository = test.repository();
    test.commit_file("data.bin", "conflict\n", "Change the file on main");
    let path = Path::new("data.bin");
    assert_eq!(repository.lfs_files_in_conflict(path).unwrap(), None);
    let before = state(repository);
    for (side, content) in [(Side::Ours, "conflict\n"), (Side::Theirs, "feature\n")] {
        interrupted(
            repository,
            &merge(repository, "feature", MergeMode::Automatic),
        );
        let files = repository.lfs_files_in_conflict(path).unwrap().unwrap();
        let [ours, theirs] = files.map(|file| file.unwrap().size);
        assert_eq!((ours, theirs), (9, 8));
        perform(repository, &resolution(repository, &["data.bin"], side));
        assert_eq!(test.read("data.bin").as_deref(), Some(content));
        done(repository, &proceed(repository));
        check_steps(repository, &before);
    }
}

#[test]
fn a_remote_keeps_the_large_files() {
    let Some(test) = with_large_file() else {
        return;
    };
    let remote = test.beside("remote.git");
    let url = format!("file://{}", remote.display());
    test.git(&["init", "--bare", &remote.to_string_lossy()]);
    test.git(&["remote", "add", "origin", &url]);
    let push = Operation::Push {
        branch: "main".to_owned(),
        destination: RemoteBranchName {
            remote: "origin".to_owned(),
            branch: "main".to_owned(),
        },
        replaces: None,
    };
    done(test.repository(), &push);
    let settings = test.beside("settings");
    fs::write(&settings, FILTER).unwrap();
    let git = git_with_lfs().unwrap();
    let git = git.with_env("GIT_CONFIG_GLOBAL", &settings);
    let folder = test.beside("clone");
    let clone = Repository::clone_from(&git, &url, &folder, &Control::default()).unwrap();
    let content = || fs::read_to_string(folder.join("data.bin")).unwrap();
    assert_eq!(content(), "one\n");

    test.commit_file("data.bin", "two\n", "Change the file");
    done(test.repository(), &push);
    round_trip(&clone, &pull(&clone, PullMode::FastForward));
    redo(&clone).unwrap();
    assert_eq!(content(), "two\n");

    fs::write(folder.join("data.bin"), "local\n").unwrap();
    let before = state(&clone);
    done(&clone, &discard(&["data.bin"]));
    let after = state(&clone);
    // Git LFS deletes the files that no commit contains, but it can download the others.
    clone
        .call(["lfs", "prune"])
        .run(&Control::default())
        .unwrap();
    let error = undo(&clone).unwrap_err();
    let text = error.to_string();
    assert!(matches!(error, Error::NotPossible(_)), "{text}");
    assert!(text.contains("data.bin"), "{text}");
    pretty_assert(&state(&clone), &after);
    fs::write(folder.join("data.bin"), "local\n").unwrap();
    // The same content is available again.
    unstaged_content(&clone);
    fs::write(folder.join("data.bin"), "two\n").unwrap();
    undo(&clone).unwrap();
    pretty_assert(&state(&clone), &before);
}

/// Creates a repository in which only the branch `feature` uses Git LFS. The file
/// `folder/data.bin` is a usual file on `main`. Returns `None` if the Mac has no Git LFS.
fn with_large_file_on_feature(on_main: &str) -> Option<TestRepository> {
    let test = TestRepository::with_git(&git_with_lfs()?);
    test.git(&["lfs", "install", "--local"]);
    test.commit_file("folder/data.bin", on_main, "Start");
    test.git(&["switch", "--create", "feature"]);
    test.write("folder/.gitattributes", "*.bin filter=lfs -text\n");
    test.commit_file("folder/data.bin", "large\n", "Use Git LFS");
    Some(test)
}

#[test]
fn missing_content_blocks_an_undo_across_the_first_use_of_git_lfs() {
    let Some(test) = with_large_file_on_feature("plain\n") else {
        return;
    };
    let repository = test.repository();
    done(repository, &switch("main"));
    let after = state(repository);
    let folder = repository.git_folder().join("lfs/objects");
    let moved = test.beside("objects");
    fs::rename(&folder, &moved).unwrap();
    let error = undo(repository).unwrap_err();
    let text = error.to_string();
    assert!(matches!(error, Error::NotPossible(_)), "{text}");
    assert!(
        text.contains("Git LFS cannot read the content of folder/data.bin, so nothing changed"),
        "{text}"
    );
    pretty_assert(&state(repository), &after);

    // The program itself can be missing, too.
    fs::remove_dir_all(&folder).unwrap();
    fs::rename(&moved, &folder).unwrap();
    let programs = test.beside("programs");
    fs::create_dir(&programs).unwrap();
    symlink(git().program(), programs.join("git")).unwrap();
    let search_path = format!("{}:/usr/bin:/bin", programs.display());
    let other = Repository::open(&git_from(search_path.into()), repository.root()).unwrap();
    let error = undo(&other).unwrap_err().to_string();
    assert!(error.contains("folder/data.bin"), "{error}");
    pretty_assert(&state(repository), &after);

    undo(repository).unwrap();
    assert_eq!(test.read("folder/data.bin").as_deref(), Some("large\n"));
}

/// The current branch uses Git LFS, but the destination does not. The text of a pointer is
/// then the content of a usual file.
#[test]
fn a_usual_file_with_a_pointer_needs_no_content() {
    let pointer = format!(
        "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 10\n",
        "1".repeat(64)
    );
    let Some(test) = with_large_file_on_feature(&pointer) else {
        return;
    };
    let repository = test.repository();
    test.git(&["switch", "main"]);
    let before = state(repository);
    done(repository, &switch("feature"));
    undo(repository).unwrap();
    pretty_assert(&state(repository), &before);
    assert_eq!(test.read("folder/data.bin"), Some(pointer));
}

/// Reads the difference of the large file. Git LFS then stores the content.
fn unstaged_content(repository: &Repository) {
    let path = "data.bin".into();
    let target = DiffTarget::Unstaged { path };
    repository.diff(&target, DiffOptions::default()).unwrap();
}

#[test]
fn a_missing_program_blocks_an_operation_before_its_first_change() {
    // The other programs of the system stay available.
    let folder = tempfile::tempdir().unwrap();
    symlink(git().program(), folder.path().join("git")).unwrap();
    let search_path = format!("{}:/usr/bin:/bin", folder.path().display());
    let test = TestRepository::with_git(&git_from(search_path.into()));
    let pointer = |digit: &str| {
        let hash = digit.repeat(64);
        format!("version https://git-lfs.github.com/spec/v1\noid sha256:{hash}\nsize 10\n")
    };
    test.write(".gitattributes", "*.bin filter=lfs -text\n");
    test.write("data.bin", pointer("1"));
    test.commit("Start");
    test.git(&["switch", "--create", "feature"]);
    test.commit_file("data.bin", &pointer("2"), "Change the file");
    test.git(&["switch", "main"]);
    let repository = test.repository();
    // Without the filter, the working tree contains the pointers.
    round_trip(repository, &switch("feature"));
    assert_eq!(test.read("data.bin"), Some(pointer("1")));

    for (name, value) in [
        ("process", "git-lfs filter-process"),
        ("clean", "git-lfs clean -- %f"),
        ("smudge", "git-lfs smudge -- %f"),
        ("required", "true"),
    ] {
        test.git(&["config", &format!("filter.lfs.{name}"), value]);
    }
    test.write("data.bin", "changed\n");
    let before = state(repository);
    let paths = vec!["data.bin".into()];
    for operation in [
        switch("feature"),
        reset(repository, "feature", ResetMode::Hard),
        discard(&["data.bin"]),
        Operation::Stage { paths },
    ] {
        let result = repository.perform(&operation, &Control::default()).result;
        let error = result.unwrap_err().to_string();
        assert!(error.contains("brew install git-lfs"), "{error}");
        pretty_assert(&state(repository), &before);
    }
}
