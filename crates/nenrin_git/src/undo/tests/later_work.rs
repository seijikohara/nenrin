//! Tests of the work that the user does after the app ended during an operation, and before
//! its next start. An undo keeps the later work, or it changes nothing.

use super::{
    patches::{apply, with_patches},
    recovery::{newest, refusal},
    *,
};

type Step = fn(&Repository) -> Operation;

/// The steps of an interrupted operation.
const STEPS: [(&str, Step); 3] = [("continue", proceed), ("skip", skip), ("abort", abort)];

/// Calls a hook when Git writes a file. Git itself calls no hook when it changes lines, but
/// [`TestRepository::perform_unrecorded`] needs one.
fn call_hook_for(test: &TestRepository, path: &str) {
    let attributes = test.repository().git_folder().join("info/attributes");
    fs::create_dir_all(attributes.parent().unwrap()).unwrap();
    fs::write(attributes, format!("{path} filter=hook\n")).unwrap();
    test.git(&["config", "filter.hook.clean", "cat"]);
    let command = ".git/hooks/post-index-change || true; cat";
    test.git(&["config", "filter.hook.smudge", command]);
}

/// Starts an operation with two commits on the branch `main`. The first commit has a
/// conflict in `file.txt`.
fn stop_at_conflict(name: &str) -> (TestRepository, String) {
    let test = conflicting_branches();
    test.commit_file("second.txt", "second\n", "Continue on main");
    let repository = test.repository();
    let before = state(repository);
    let ids = |names: [&str; 2]| names.map(|name| test.tip(name));
    let operation = match name {
        "merge" => merge(repository, "feature", MergeMode::Automatic),
        "rebase" => rebase_onto(repository, "feature"),
        "cherry-pick" => cherry_pick(repository, &ids(["feature~1", "feature"])),
        "revert" => revert(repository, &ids(["main~2", "main"])),
        _ => {
            test.start_patches("main..feature");
            return (test, before);
        }
    };
    interrupted(repository, &operation);
    (test, before)
}

#[test]
fn a_step_does_not_contain_later_commits() {
    for name in ["merge", "rebase", "cherry-pick", "revert", "am"] {
        for (step_name, step) in STEPS {
            if (name, step_name) == ("merge", "skip") {
                continue;
            }
            for has_later_commit in [false, true] {
                println!("{name}, {step_name}, {has_later_commit}");
                let (test, before) = stop_at_conflict(name);
                let repository = test.repository();
                if step_name == "continue" {
                    resolve(&test, "resolved\n");
                }
                test.perform_unrecorded(&step(repository));
                if has_later_commit {
                    test.commit_file("later.txt", "later\n", "Later work");
                }
                let after = state(repository);
                if step_name == "abort" {
                    assert_eq!(repository.journal().unwrap(), []);
                    pretty_assert(&state(repository), &after);
                    assert!(has_later_commit || after == before);
                } else if has_later_commit {
                    let text = refusal(repository);
                    assert!(
                        text.starts_with("The branch main changed after the operation"),
                        "{text}"
                    );
                } else {
                    check_steps(repository, &before);
                }
            }
        }
    }
}

#[test]
fn a_later_operation_of_the_same_kind_is_separate() {
    for (name, later) in [
        ("commit", &["commit", "--allow-empty", "--message=Work"][..]),
        ("amend", &["commit", "--amend", "--message=Work"]),
        ("merge", &["merge", "--no-ff", "--no-edit", "other"]),
        ("rebase", &["rebase", "--no-ff", "main~1"]),
        ("copy", &["cherry-pick", "other"]),
        ("reverse", &["revert", "--no-edit", "HEAD"]),
        ("reset", &["reset", "--hard", "other"]),
    ] {
        println!("{name}");
        let test = two_branches();
        test.git(&["switch", "--create", "other", "main~1"]);
        test.commit_file("other.txt", "other\n", "Work on another branch");
        test.git(&["switch", "main"]);
        test.write("staged.txt", "staged\n");
        let repository = test.repository();
        let operation = match name {
            "commit" => {
                test.git(&["add", "staged.txt"]);
                commit(repository, "Work")
            }
            "amend" => amend(repository, "Work"),
            "merge" => merge(repository, "feature", MergeMode::Automatic),
            "rebase" => rebase_onto(repository, "feature"),
            "copy" => cherry_pick(repository, &[test.tip("feature")]),
            "reverse" => revert(repository, &[test.tip("main")]),
            _ => reset(repository, "feature", ResetMode::Hard),
        };
        test.perform_unrecorded(&operation);
        test.git(later);
        let text = refusal(repository);
        assert!(text.starts_with("The branch main changed"), "{text}");
    }
}

#[test]
fn a_later_rebase_that_waits_is_separate() {
    let test = two_branches();
    let repository = test.repository();
    test.perform_unrecorded(&rebase_onto(repository, "feature"));
    test.commit_file("later.txt", "later\n", "Later work");
    let editor = "sequence.editor=sed -i '' 's/^pick/edit/'";
    test.git(&[
        "-c",
        editor,
        "rebase",
        "--interactive",
        "--no-ff",
        "feature",
    ]);
    while repository.interruption().unwrap().is_some() {
        perform(repository, &proceed(repository));
    }
    let result = undo(repository);
    assert!(matches!(result, Err(Error::ChangedSince(_))), "{result:?}");
    assert_eq!(test.read("later.txt").as_deref(), Some("later\n"));
}

#[test]
fn a_commit_of_the_user_during_a_rebase_is_later_work() {
    const CONTINUE: &[&str] = &["-c", "core.editor=true", "rebase", "--continue"];
    const COMMIT: &[&str] = &["commit", "--message", "By hand"];
    for (backend, commands) in [
        ("merge", &[CONTINUE][..]),
        ("merge", &[COMMIT, CONTINUE]),
        ("apply", &[CONTINUE]),
        ("apply", &[COMMIT, &["rebase", "--skip"]]),
    ] {
        for has_step in [false, true] {
            println!("{backend}, {commands:?}, {has_step}");
            let test = conflicting_branches();
            let repository = test.repository();
            if has_step {
                test.commit_file("more.txt", "main\n", "Add a file");
            }
            test.commit_file("second.txt", "second\n", "Continue on main");
            test.git(&["config", "rebase.backend", backend]);
            let rebase = rebase_onto(repository, "feature");
            let path = if has_step {
                interrupted(repository, &rebase);
                resolve(&test, "resolved\n");
                // Git stops again at the second commit.
                test.perform_unrecorded(&proceed(repository));
                "more.txt"
            } else {
                test.perform_unrecorded(&rebase);
                "file.txt"
            };
            test.write(path, "by hand\n");
            test.git(&["add", path]);
            for command in commands {
                test.git(command);
            }
            let text = refusal(repository);
            assert!(text.starts_with("The branch main"), "{text}");
            assert_eq!(test.read(path).as_deref(), Some("by hand\n"));
        }
    }
}

#[test]
fn the_commits_of_a_rebase_with_patches_belong_to_it() {
    for has_step in [false, true] {
        println!("{has_step}");
        let test = conflicting_branches();
        let repository = test.repository();
        test.git(&["config", "rebase.backend", "apply"]);
        if !has_step {
            test.git(&["reset", "--hard", "main~1"]);
        }
        test.commit_file("second.txt", "second\n", "Continue on main");
        test.commit_file("third.txt", "third\n", "Complete the work");
        test.write("other.txt", "work\n");
        let before = state(repository);
        let rebase = rebase_onto(repository, "feature");
        if has_step {
            interrupted(repository, &rebase);
            resolve(&test, "resolved\n");
            test.perform_unrecorded(&proceed(repository));
        } else {
            test.perform_unrecorded(&rebase);
        }
        assert!(newest(repository).is_unfinished);
        check_steps(repository, &before);
    }
}

/// Git writes the same entry for its own commits and for the ones of the user.
#[test]
fn a_patch_that_the_user_resolved_is_later_work() {
    for is_by_hand in [false, true] {
        println!("{is_by_hand}");
        let (test, folder) = with_patches();
        let repository = test.repository();
        if is_by_hand {
            // The second patch adds the same file.
            test.commit_file("extra.txt", "main\n", "Add the same file");
        }
        let before = state(repository);
        apply(repository, &folder);
        test.write("shared.txt", "resolved\n");
        done(
            repository,
            &resolution(repository, &["shared.txt"], Side::Edited),
        );
        test.perform_unrecorded(&proceed(repository));
        if is_by_hand {
            for content in ["by hand\n", "again\n"] {
                test.write("extra.txt", content);
                test.git(&["add", "extra.txt"]);
                let call = repository.call(["am", "--continue"]);
                let _ = call.output();
            }
            assert_eq!(repository.interruption().unwrap(), None);
            let text = refusal(repository);
            assert!(text.starts_with("The branch main"), "{text}");
        } else {
            assert!(newest(repository).is_unfinished);
            check_steps(repository, &before);
        }
    }
}

#[test]
fn an_operation_that_the_user_aborted_disappears() {
    for name in ["merge", "rebase", "cherry-pick", "revert"] {
        println!("{name}");
        let test = conflicting_branches();
        let repository = test.repository();
        let ids = [test.tip("feature~1")];
        test.perform_unrecorded(&match name {
            "merge" => merge(repository, "feature", MergeMode::Automatic),
            "rebase" => rebase_onto(repository, "feature"),
            "cherry-pick" => cherry_pick(repository, &ids),
            _ => revert(repository, &[test.tip("main~1")]),
        });
        test.git(&[name, "--abort"]);
        test.commit_file("later.txt", "later\n", "Later work");
        assert_eq!(repository.journal().unwrap(), []);
    }
}

/// Starts an operation that writes `shared.txt`, but not `kept.txt`. The second file has
/// uncommitted changes.
fn perform_beside_changes(name: &str) -> (TestRepository, String) {
    perform_beside_changes_of(name, "kept.txt", "kept\nwork\n")
}

/// Starts an operation that writes `shared.txt` while the file `path` has uncommitted
/// changes.
fn perform_beside_changes_of(name: &str, path: &str, content: &str) -> (TestRepository, String) {
    let test = two_branches();
    let repository = test.repository();
    test.git(&["config", "merge.autoStash", "true"]);
    if name.contains("pull") {
        test.add_origin();
        test.git(&["push", "origin", "feature:main"]);
        test.git(&["branch", "--set-upstream-to=origin/main", "main"]);
        test.git(&["fetch", "origin"]);
    }
    if name.contains("stash") {
        test.write("shared.txt", "one\n2\n3\n4\n5\n");
        test.write("untracked.txt", "untracked\n");
        test.git(&["stash", "push", "--include-untracked"]);
    }
    if name == "revert" {
        test.git(&["switch", "feature"]);
    }
    test.write(path, content);
    let before = state(repository);
    let stash = |drops| Operation::ApplyStash {
        id: test.tip("stash@{0}"),
        drops,
    };
    test.perform_unrecorded(&match name {
        "switch" => switch("feature"),
        "merge" => merge(repository, "feature", MergeMode::Automatic),
        "squash" => merge(repository, "feature", MergeMode::Squash),
        "rebase" => rebase_onto(repository, "feature"),
        "cherry-pick" => cherry_pick(repository, &[test.tip("feature")]),
        "revert" => revert(repository, &[test.tip("feature")]),
        "pull" => pull(repository, PullMode::Merge),
        "pull with a rebase" => pull(repository, PullMode::Rebase),
        "stash" => stash(false),
        _ => stash(true),
    });
    (test, before)
}

const OPERATIONS_BESIDE_CHANGES: [&str; 10] = [
    "switch",
    "merge",
    "squash",
    "rebase",
    "cherry-pick",
    "revert",
    "pull",
    "pull with a rebase",
    "stash",
    "pop the stash",
];

#[test]
fn an_undo_keeps_later_changes_of_other_files() {
    for name in OPERATIONS_BESIDE_CHANGES {
        println!("{name}");
        let (test, before) = perform_beside_changes(name);
        let repository = test.repository();
        test.write("kept.txt", "kept\nwork\nlater\n");
        test.write("new.txt", "later\n");
        assert!(newest(repository).is_unfinished);
        undo(repository).unwrap();
        for (path, content) in [("kept.txt", "kept\nwork\nlater\n"), ("new.txt", "later\n")] {
            assert_eq!(test.read(path).as_deref(), Some(content), "{path}");
        }
        test.write("kept.txt", "kept\nwork\n");
        fs::remove_file(repository.root().join("new.txt")).unwrap();
        pretty_assert(&state(repository), &before);
    }
}

#[test]
fn an_undo_refuses_to_replace_later_changes_of_the_same_files() {
    for name in OPERATIONS_BESIDE_CHANGES {
        println!("{name}");
        let (test, _) = perform_beside_changes(name);
        test.write("shared.txt", "later\n");
        let text = refusal(test.repository());
        assert!(text.starts_with("shared.txt changed"), "{text}");
    }
}

/// Leaves a conflict in a file, as `git stash pop` with a stash from another branch does.
/// Returns the entries of the file in the index.
fn leave_conflict(repository: &Repository, path: &str) -> String {
    let git = |arguments: &[&str], input: String| {
        let call = repository.call(arguments).input(input);
        String::from_utf8(call.output().unwrap()).unwrap()
    };
    let blob = |text: &str| git(&["hash-object", "-w", "--stdin"], text.to_owned());
    let (base, theirs) = (blob("base\n"), blob("theirs\n"));
    let (base, theirs) = (base.trim(), theirs.trim());
    let ours = git(&["ls-files", "--stage", path], String::new());
    let ours = ours.split(' ').nth(1).unwrap();
    let entries = format!(
        "0 {ours}\t{path}\n\
         100644 {base} 1\t{path}\n\
         100644 {ours} 2\t{path}\n\
         100644 {theirs} 3\t{path}\n"
    );
    git(&["update-index", "--index-info"], entries);
    let content = "<<<<<<< ours\nours\n=======\ntheirs\n>>>>>>> theirs\n";
    fs::write(repository.root().join(path), content).unwrap();
    unmerged(repository)
}

fn unmerged(repository: &Repository) -> String {
    let call = repository.call(["ls-files", "--unmerged"]);
    call.text().unwrap()
}

#[test]
fn an_undo_keeps_later_conflicts_of_other_files() {
    for name in OPERATIONS_BESIDE_CHANGES {
        for is_recorded in [false, true] {
            println!("{name}, {is_recorded}");
            let (test, before) = perform_beside_changes_of(name, "untracked.md", "work\n");
            let repository = test.repository();
            if is_recorded {
                // The next operation completes the record.
                done(repository, &create_branch("other"));
                undo(repository).unwrap();
            }
            let conflict = leave_conflict(repository, "kept.txt");
            let content = test.read("kept.txt");
            undo(repository).unwrap();
            assert_eq!(unmerged(repository), conflict);
            assert_eq!(test.read("kept.txt"), content);
            test.git(&["checkout", "--ours", "kept.txt"]);
            test.git(&["add", "kept.txt"]);
            pretty_assert(&state(repository), &before);
        }
    }
}

#[test]
fn an_undo_refuses_to_replace_later_conflicts_of_the_same_files() {
    for name in OPERATIONS_BESIDE_CHANGES {
        println!("{name}");
        let (test, _) = perform_beside_changes(name);
        leave_conflict(test.repository(), "shared.txt");
        let text = refusal(test.repository());
        assert!(text.contains("shared.txt changed"), "{text}");
    }
}

/// Git does not wait for the user after these operations, but the conflict belongs to them.
#[test]
fn an_undo_separates_the_conflicts_of_an_operation_from_later_ones() {
    for name in ["squash", "stash"] {
        println!("{name}");
        let test = conflicting_branches();
        test.commit_file("kept.txt", "kept\n", "Add another file");
        let repository = test.repository();
        if name == "stash" {
            test.write("file.txt", "stash\n");
            test.git(&["stash", "push"]);
            test.commit_file("file.txt", "again\n", "Change the same line");
        }
        let before = state(repository);
        test.perform_unrecorded(&if name == "stash" {
            let id = test.tip("stash@{0}");
            Operation::ApplyStash { id, drops: true }
        } else {
            merge(repository, "feature", MergeMode::Squash)
        });
        assert!(unmerged(repository).contains("file.txt"));
        leave_conflict(repository, "kept.txt");
        let content = test.read("kept.txt");
        undo(repository).unwrap();
        let conflict = unmerged(repository);
        assert!(!conflict.contains("file.txt"), "{conflict}");
        assert!(conflict.contains("kept.txt"), "{conflict}");
        assert_eq!(test.read("kept.txt"), content);
        test.git(&["checkout", "--ours", "kept.txt"]);
        test.git(&["add", "kept.txt"]);
        pretty_assert(&state(repository), &before);
    }
}

/// Git puts the uncommitted changes aside, and combines them with the result.
#[test]
fn an_undo_refuses_to_replace_later_changes_of_combined_files() {
    for name in ["merge", "squash", "rebase", "pull", "pull with a rebase"] {
        println!("{name}");
        let (test, before) = perform_beside_changes_of(name, "shared.txt", "one\n2\n3\n4\n5\n");
        let repository = test.repository();
        // Git keeps the changes in a file of its own until the commit of a squash.
        let first = if name == "squash" { "1" } else { "one" };
        let combined = format!("{first}\n2\n3\n4\nfive\n");
        assert_eq!(test.read("shared.txt").as_ref(), Some(&combined));
        test.write("shared.txt", format!("{combined}later\n"));
        let text = refusal(repository);
        assert!(text.starts_with("shared.txt changed"), "{text}");
        test.write("shared.txt", combined);
        check_steps(repository, &before);
    }
}

/// The branch `main` changed the file after both branches separated, so the versions differ
/// without a change of the operation.
#[test]
fn a_file_of_only_one_branch_is_not_a_part_of_a_merge() {
    for mode in [MergeMode::Automatic, MergeMode::Squash] {
        let test = two_branches();
        let repository = test.repository();
        test.perform_unrecorded(&merge(repository, "feature", mode));
        test.write("main.txt", "later\n");
        undo(repository).unwrap();
        assert_eq!(test.read("main.txt").as_deref(), Some("later\n"));
        assert_eq!(test.read("shared.txt").as_deref(), Some("1\n2\n3\n4\n5\n"));
    }
}

/// A shallow clone does not contain the common commit of both branches.
#[test]
fn a_shallow_clone_keeps_later_changes_of_other_files() {
    let test = two_branches();
    let folder = test.beside("shallow");
    let url = format!("file://{}", test.repository().root().display());
    let options = ["clone", "--depth=1", "--no-single-branch", &url];
    test.git(&[&options[..], &[&folder.to_string_lossy()]].concat());
    let git = test.repository().git();
    let clone = Repository::open(git, &folder).unwrap();
    let write = |path: &str, content: &str| fs::write(folder.join(path), content).unwrap();
    write("run.sh", "stash\n");
    test.git_in(&folder, &["add", "run.sh"]);
    test.git_in(&folder, &["stash", "push"]);
    test.git_in(&folder, &["switch", "feature"]);
    test.git_in(&folder, &["rm", "--quiet", "run.sh"]);
    test.git_in(&folder, &["commit", "--message", "Remove the file"]);
    write("kept.txt", "work\n");
    let before = state(&clone);

    // The test needs the hooks and the list of the clone.
    let id = clone.stashes().unwrap()[0].id;
    let operation = Operation::ApplyStash { id, drops: true };
    test.perform_unrecorded_in(&clone, &operation);
    write("kept.txt", "later\n");
    undo(&clone).unwrap();
    assert_eq!(
        fs::read_to_string(folder.join("kept.txt")).unwrap(),
        "later\n"
    );
    write("kept.txt", "work\n");
    pretty_assert(&state(&clone), &before);
}

#[test]
fn a_change_between_two_steps_does_not_block_the_operation() {
    for name in ["resolve", "stage", "unstage", "discard", "discard lines"] {
        for (step_name, step) in [STEPS[0], STEPS[2]] {
            println!("{name}, {step_name}");
            let test = conflicting_branches();
            test.commit_file("main.txt", "main\n", "Work on main");
            let repository = test.repository();
            interrupted(
                repository,
                &merge(repository, "feature", MergeMode::Automatic),
            );
            if name != "resolve" {
                resolve(&test, "resolved\n");
            }
            test.write("other.txt", "work during the merge\n");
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
                "discard lines" => {
                    test.write("main.txt", "main\ndiscarded\n");
                    call_hook_for(&test, "main.txt");
                    discard_lines(repository, "main.txt", &[(0, 1)], true)
                }
                _ => {
                    test.write("more.txt", "discarded\n");
                    Operation::Discard {
                        paths: vec!["more.txt".into()],
                        without_undo: true,
                    }
                }
            });
            // The user works before the next start of the app.
            test.write("other.txt", "later work\n");
            let entry = newest(repository);
            assert!(!entry.is_unfinished, "{entry:?}");
            done(repository, &step(repository));
            assert_eq!(test.read("other.txt").as_deref(), Some("later work\n"));
            let subject = messages(&test, "-1").remove(0);
            let is_complete = subject.starts_with("Merge branch 'feature'");
            assert_eq!(is_complete, step_name == "continue", "{subject}");
        }
    }
}

#[test]
fn a_later_change_does_not_block_an_operation_with_a_conflict() {
    let test = conflicting_branches();
    let repository = test.repository();
    test.perform_unrecorded(&merge(repository, "feature", MergeMode::Automatic));
    // The user continues in a terminal before the next start of the app.
    test.write("other.txt", "later\n");
    test.write("file.txt", "resolved\n");
    test.git(&["add", "file.txt"]);
    test.write("file.txt", "resolved\nlater\n");
    let entry = newest(repository);
    assert!(!entry.is_unfinished, "{entry:?}");
    done(repository, &proceed(repository));
    assert_eq!(test.git(&["show", "HEAD:file.txt"]), "resolved");
    assert_eq!(test.read("other.txt").as_deref(), Some("later\n"));
}

fn create_tag(message: &str) -> Operation {
    Operation::CreateTag {
        name: "v1".to_owned(),
        target: "feature".to_owned(),
        message: message.to_owned(),
    }
}

#[test]
fn an_undo_does_not_replace_later_branches_and_tags() {
    let rename = || Operation::RenameBranch {
        from: "feature".to_owned(),
        to: "other".to_owned(),
    };
    let names = vec!["feature".to_owned()];
    for (operation, later, label) in [
        (
            Operation::DeleteTag {
                name: "old".to_owned(),
            },
            &["tag", "--annotate", "--message=later", "old", "main"][..],
            "The tag old",
        ),
        (
            create_tag(""),
            &["tag", "--force", "v1", "main"],
            "The tag v1",
        ),
        (
            create_tag(""),
            &["tag", "--force", "--message=later", "v1", "feature"],
            "The tag v1",
        ),
        (
            create_tag("The first version"),
            &["tag", "--force", "--message=later", "v1", "feature"],
            "The tag v1",
        ),
        (
            create_tag("The first version"),
            &[
                "tag",
                "--force",
                "--message=The first version",
                "v1",
                "main",
            ],
            "The tag v1",
        ),
        (
            Operation::DeleteBranches { names },
            &["branch", "feature", "main"],
            "The branch feature",
        ),
        (
            create_branch("new"),
            &["branch", "--force", "new", "feature"],
            "The branch new",
        ),
        (
            rename(),
            &["branch", "--force", "other", "main"],
            "The branch other",
        ),
        (rename(), &["branch", "feature", "main"], "The branch other"),
        (
            switch("feature"),
            &["branch", "--force", "main", "main~1"],
            "The branch main",
        ),
    ] {
        println!("{operation:?}, {later:?}");
        let test = two_branches();
        test.git(&["tag", "old", "main~1"]);
        test.perform_unrecorded(&operation);
        test.git(later);
        let text = refusal(test.repository());
        assert!(text.starts_with(&format!("{label} changed")), "{text}");
    }
}

#[test]
fn a_later_stash_with_the_message_of_git_stays() {
    let test = two_branches();
    let repository = test.repository();
    test.write("main.txt", "work\n");
    test.git(&["config", "merge.autoStash", "true"]);
    test.perform_unrecorded(&merge(repository, "feature", MergeMode::Automatic));
    test.write("kept.txt", "later\n");
    let later = test.git(&["stash", "create"]);
    test.git(&["stash", "store", "--message=autostash", &later]);
    test.git(&["restore", "kept.txt"]);
    undo(repository).unwrap();
    assert_eq!(test.git(&["stash", "list", "--format=%H"]), later);
}

/// The files of the branch `other` are equal to the files before the operation. So they do
/// not show what the operation changed.
#[test]
fn an_undo_is_complete_after_a_checkout_of_another_branch() {
    const NAMES: [&str; 10] = [
        "commit",
        "switch",
        "merge",
        "rebase",
        "cherry-pick",
        "revert",
        "pull",
        "pull with a rebase",
        "hard reset",
        "stash",
    ];
    for name in NAMES {
        for has_changes in [false, true] {
            if has_changes && matches!(name, "commit" | "hard reset" | "stash") {
                // These operations need or remove the changes.
                continue;
            }
            println!("{name}, {has_changes}");
            let test = two_branches();
            let repository = test.repository();
            test.git(&["branch", "other"]);
            test.git(&["config", "merge.autoStash", "true"]);
            if name.contains("pull") {
                test.add_origin();
                test.git(&["push", "origin", "feature:main"]);
                test.git(&["branch", "--set-upstream-to=origin/main", "main"]);
                test.git(&["fetch", "origin"]);
            }
            if has_changes {
                test.write("untracked.txt", "untracked\n");
                test.write("kept.txt", "work\n");
            }
            match name {
                "commit" => {
                    test.write("shared.txt", "work\n");
                    test.git(&["add", "shared.txt"]);
                }
                "hard reset" | "stash" => add_mixed_changes(&test),
                _ => {}
            }
            let before = state(repository);
            test.perform_unrecorded(&match name {
                "commit" => commit(repository, "Work"),
                "switch" => switch("feature"),
                "merge" => merge(repository, "feature", MergeMode::Automatic),
                "rebase" => rebase_onto(repository, "feature"),
                "cherry-pick" => cherry_pick(repository, &[test.tip("feature")]),
                "revert" => revert(repository, &[test.tip("main")]),
                "pull" => pull(repository, PullMode::Merge),
                "pull with a rebase" => pull(repository, PullMode::Rebase),
                "hard reset" => reset(repository, "feature", ResetMode::Hard),
                _ => save_stash(true),
            });
            let after = state(repository);
            test.git(&["switch", "other"]);
            // The first reading after the start of the app.
            assert!(newest(repository).is_unfinished);
            let text = refusal(repository);
            assert!(text.starts_with("The branch other changed"), "{text}");
            test.git(&["switch", "-"]);
            pretty_assert(&state(repository), &after);
            check_steps(repository, &before);
        }
    }
}

#[test]
fn an_undo_of_a_reset_is_complete_after_a_checkout_of_another_branch() {
    let test = two_branches();
    let repository = test.repository();
    test.git(&["branch", "other"]);
    let staged = || test.git(&["ls-files", "--stage"]);
    let (tip, before) = (test.tip("main"), staged());
    test.perform_unrecorded(&reset(repository, "feature", ResetMode::Mixed));
    let after = staged();
    test.git(&["switch", "--force", "other"]);
    assert!(newest(repository).is_unfinished);
    test.git(&["switch", "main"]);
    assert_eq!(staged(), after);
    undo(repository).unwrap();
    assert_eq!((test.tip("main"), staged()), (tip, before));
}

/// A repeated operation would remove the changes, and no stash would contain them.
#[test]
fn a_stash_that_the_user_restored_is_not_in_the_list() {
    let test = two_branches();
    let repository = test.repository();
    add_mixed_changes(&test);
    let before = state(repository);
    test.perform_unrecorded(&save_stash(true));
    test.git(&["stash", "pop", "--index"]);
    pretty_assert(&state(repository), &before);
    assert_eq!(repository.journal().unwrap(), []);
}

fn save_stash(includes_untracked: bool) -> Operation {
    Operation::SaveStash {
        message: "Saved".to_owned(),
        includes_untracked,
    }
}

/// The commit, the index, and the tracked files are equal in both stashes. Only the parent
/// with the untracked files differs.
#[test]
fn a_later_stash_of_untracked_files_stays() {
    let changes = [
        ("another file", "later.txt", "later\n"),
        ("another version", "untracked.txt", "later\n"),
        ("the same content", "untracked.txt", "untracked\n"),
        ("a tracked file", "kept.txt", "later\n"),
    ];
    for (name, path, content) in changes {
        for has_tracked_changes in [false, true] {
            println!("{name}, {has_tracked_changes}");
            let test = two_branches();
            let repository = test.repository();
            test.write("untracked.txt", "untracked\n");
            if has_tracked_changes {
                test.write("main.txt", "work\n");
            }
            let before = state(repository);
            test.perform_unrecorded(&save_stash(true));
            if has_tracked_changes {
                test.write("main.txt", "work\n");
            }
            test.write(path, content);
            let message = "--message=Later";
            test.git(&["stash", "push", "--include-untracked", message]);
            let later = test.git(&["stash", "list", "--max-count=1", "--format=%H %gs"]);
            undo(repository).unwrap();
            assert_eq!(test.git(&["stash", "list", "--format=%H %gs"]), later);
            test.git(&["stash", "drop"]);
            pretty_assert(&state(repository), &before);
        }
    }
}

#[test]
fn a_later_stash_of_only_untracked_files_is_not_the_result() {
    let test = two_branches();
    let repository = test.repository();
    test.write("main.txt", "work\n");
    let before = state(repository);
    test.perform_unrecorded(&save_stash(false));
    test.write("main.txt", "work\n");
    test.write("later.txt", "later\n");
    test.git(&["stash", "push", "--include-untracked", "--message=Later"]);
    undo(repository).unwrap();
    let stashes = test.git(&["stash", "list", "--format=%gs"]);
    assert_eq!(stashes, "On main: Later");
    test.git(&["stash", "drop"]);
    pretty_assert(&state(repository), &before);
}

#[test]
fn an_undo_does_not_return_a_stash_that_the_user_deleted() {
    for (deleted, rest) in [
        ("stash@{0}", "On main: Stash 2\nOn main: Stash 1"),
        ("stash@{1}", "On main: Stash 3\nOn main: Stash 2"),
    ] {
        println!("{deleted}");
        let test = two_branches();
        let repository = test.repository();
        for number in 1..=3 {
            test.write("kept.txt", format!("{number}\n"));
            let message = format!("--message=Stash {number}");
            test.git(&["stash", "push", &message]);
        }
        let id = test.tip("stash@{1}");
        test.perform_unrecorded(&Operation::ApplyStash { id, drops: true });
        test.git(&["stash", "drop", deleted]);
        undo(repository).unwrap();
        assert_eq!(test.git(&["stash", "list", "--format=%gs"]), rest);
    }
}

#[test]
fn a_discard_stays_in_the_list_after_a_later_change() {
    let test = two_branches();
    let repository = test.repository();
    for path in ["kept.txt", "untracked.txt"] {
        test.write(path, "valuable\n");
    }
    let before = state(repository);
    test.perform_unrecorded(&discard(&["kept.txt", "untracked.txt"]));
    for path in ["kept.txt", "untracked.txt"] {
        let discarded = test.read(path);
        for is_staged in [false, true] {
            println!("{path}, {is_staged}");
            test.write(path, "later\n");
            if is_staged {
                test.git(&["add", path]);
            }
            let text = refusal(repository);
            assert!(
                text.starts_with(&format!("{path} changed after the operation")),
                "{text}"
            );
        }
        test.git(&["reset", "--quiet"]);
        match discarded {
            Some(content) => test.write(path, content),
            None => fs::remove_file(repository.root().join(path)).unwrap(),
        }
    }
    check_steps(repository, &before);
}

#[test]
fn an_undo_of_discarded_lines_does_not_replace_a_later_change() {
    let test = two_branches();
    let repository = test.repository();
    test.write("shared.txt", "one\n2\n3\n4\nfive\n");
    call_hook_for(&test, "shared.txt");
    let before = state(repository);
    let lines = [(0, 0), (0, 1)];
    test.perform_unrecorded(&discard_lines(repository, "shared.txt", &lines, false));
    let after = "1\n2\n3\n4\nfive\n";
    assert_eq!(test.read("shared.txt").as_deref(), Some(after));
    test.write("shared.txt", "1\n2\n3\n4\nfive\nlater\n");
    let text = refusal(repository);
    assert!(text.starts_with("shared.txt changed"), "{text}");
    test.write("shared.txt", after);
    check_steps(repository, &before);
}

/// The content of a commit shows that it belongs to the operation, but the message does not.
#[test]
fn a_hook_can_change_the_message_of_a_commit() {
    const PREFIX: &str = "sed -i '' '1s/^/ABC-1 /' \"$1\"";
    const CONTENT: &str = "echo hook > hook.txt && git add hook.txt";
    for (hooks, is_known) in [
        (&[("commit-msg", PREFIX)][..], true),
        (&[("pre-commit", CONTENT)], false),
        (&[("commit-msg", PREFIX), ("pre-commit", CONTENT)], false),
    ] {
        for amends in [false, true] {
            println!("{hooks:?}, {amends}");
            let test = two_branches();
            let repository = test.repository();
            test.write("kept.txt", "staged\n");
            test.git(&["add", "kept.txt"]);
            for (name, command) in hooks {
                add_hook(&test, name, command);
            }
            let before = state(repository);
            let tip = test.tip("main");
            test.perform_unrecorded(&if amends {
                amend(repository, "Better")
            } else {
                commit(repository, "Work")
            });
            let after = state(repository);
            assert_ne!(test.tip("main"), tip);
            assert_eq!(repository.journal().unwrap().len(), usize::from(is_known));
            if is_known {
                undo(repository).unwrap();
                pretty_assert(&state(repository), &before);
            } else {
                let result = undo(repository);
                assert!(matches!(result, Err(Error::NothingToUndo)), "{result:?}");
                pretty_assert(&state(repository), &after);
            }
        }
    }
}

#[test]
fn an_unreadable_result_blocks_new_operations() {
    let test = two_branches();
    let repository = test.repository();
    let before = state(repository);
    test.perform_unrecorded(&merge(repository, "feature", MergeMode::Automatic));
    let file = repository.root().join("shared.txt");
    let set_mode = |mode| fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
    set_mode(0o000);
    let result = repository.perform(&create_branch("other"), &Control::default());
    let Err(Error::NotPossible(text)) = result.result else {
        panic!("{result:?}");
    };
    assert!(
        text.starts_with(
            "Nenrin cannot read the result of “Merge feature into main”, so no other operation \
             can start. Solve the following problem, and try again: "
        ),
        "{text}"
    );
    assert!(text.contains("shared.txt"), "{text}");
    assert!(!test.git(&["branch"]).contains("other"));
    set_mode(0o644);
    assert!(newest(repository).is_unfinished);
    check_steps(repository, &before);
}

/// Git deletes the objects without a name, for example the commit of a popped stash.
#[test]
fn a_lost_result_does_not_block_new_operations() {
    for name in ["pop the stash", "squash", "rebase", "continue"] {
        println!("{name}");
        let test = two_branches();
        let repository = test.repository();
        match name {
            "pop the stash" => {
                test.write("shared.txt", "stash\n");
                test.git(&["stash", "push"]);
                let id = test.tip("stash@{0}");
                test.perform_unrecorded(&Operation::ApplyStash { id, drops: true });
            }
            "continue" => {
                test.commit_file("shared.txt", "main\n", "Change the same file");
                interrupted(repository, &rebase_onto(repository, "feature"));
                fs::write(repository.root().join("shared.txt"), "resolved\n").unwrap();
                let resolution = resolution(repository, &["shared.txt"], Side::Edited);
                done(repository, &resolution);
                test.perform_unrecorded(&proceed(repository));
            }
            "rebase" => test.perform_unrecorded(&rebase_onto(repository, "feature")),
            _ => {
                test.perform_unrecorded(&merge(repository, "feature", MergeMode::Squash));
                test.git(&["branch", "--delete", "--force", "feature"]);
            }
        }
        test.git(&["reflog", "expire", "--expire=now", "--all"]);
        test.git(&["gc", "--quiet", "--prune=now"]);
        let entry = newest(repository);
        assert!(entry.is_unfinished);
        assert_eq!(entry.obstacle.as_deref(), Some(OBJECTS_ARE_MISSING));
        let result = undo(repository);
        let Err(Error::NotPossible(text)) = result else {
            panic!("{result:?}");
        };
        assert_eq!(text, OBJECTS_ARE_MISSING);
        let content = test.read("shared.txt");
        done(repository, &create_branch("other"));
        assert_eq!(repository.journal().unwrap().len(), 1);
        assert_eq!(test.read("shared.txt"), content);
    }
}
