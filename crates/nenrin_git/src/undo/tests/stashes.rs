//! Tests of the stashes that other apps change while an operation runs. All working trees
//! of a repository share the list, and the numbers in it change with each new stash.

use super::*;
use crate::testing::{git, git_from};

/// The first part of the description of a stash from another app.
const OTHER: &str = "On main: Other";

/// A repository whose Git first adds the next stash of another app. Only the commands that
/// change the list or the files of a stash have the effect.
struct SharedList {
    test: TestRepository,
    /// The file with the commits of the next stashes.
    queue: PathBuf,
    /// The file that replaces `kept.txt` before the next command.
    change: PathBuf,
    /// The file that replaces `kept.txt` after the next command.
    later_change: PathBuf,
    /// The folder with the program that runs instead of Git.
    _folder: tempfile::TempDir,
}

impl SharedList {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let queue = folder.path().join("queue");
        fs::write(&queue, "").unwrap();
        let change = folder.path().join("change");
        let later_change = folder.path().join("later-change");
        let program = folder.path().join("git");
        let script = format!(
            "#!/bin/sh\n\
             case \" $* \" in *' stash push '* | *' stash apply '* | *' stash pop '* | \
             *' stash drop '* | *' merge '*)\n\
             if read -r id < '{queue}'; then\n\
             /usr/bin/sed -i '' 1d '{queue}'\n\
             '{git}' stash store --message 'On main: Other' \"$id\"\n\
             fi\n\
             test ! -e '{change}' || /bin/mv '{change}' kept.txt\n\
             if test -e '{later_change}'; then\n\
             '{git}' \"$@\"\n\
             code=$?\n\
             /bin/mv '{later_change}' kept.txt\n\
             exit $code\n\
             fi;;\n\
             esac\n\
             exec '{git}' \"$@\"\n",
            queue = queue.display(),
            change = change.display(),
            later_change = later_change.display(),
            git = git().program().display(),
        );
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let test = TestRepository::with_git(&git_from(folder.path().into()));
        test.write("kept.txt", "kept\n");
        test.commit_file("shared.txt", "start\n", "Start");
        Self {
            test,
            queue,
            change,
            later_change,
            _folder: folder,
        }
    }

    /// Lets another app add stashes, one before each of the next commands.
    fn queue(&self, number: usize) -> Vec<Oid> {
        let test = &self.test;
        let commit = |parents: &[&str], message: &str| {
            let arguments = [&["commit-tree", "HEAD^{tree}", "-m", message], parents];
            test.git(&arguments.concat())
        };
        let index = commit(&["-p", "HEAD"], "index");
        let ids: Vec<_> = (1..=number)
            .map(|number| {
                let message = format!("{OTHER} {number}");
                let id = commit(&["-p", "HEAD", "-p", &index], &message);
                id.parse().unwrap()
            })
            .collect();
        let lines: String = ids.iter().map(|id: &Oid| format!("{id}\n")).collect();
        fs::write(&self.queue, lines).unwrap();
        ids
    }

    /// Adds a stash with the content of `shared.txt`.
    fn save(&self, content: &str) -> Oid {
        self.test.write("shared.txt", content);
        self.test
            .git(&["stash", "push", "--message", content.trim()]);
        self.test.tip("stash@{0}")
    }

    /// Returns the commits in the list. The newest is the first.
    fn list(&self) -> Vec<Oid> {
        let stashes = self.test.repository().stashes().unwrap().into_iter();
        stashes.map(|stash| stash.id).collect()
    }
}

fn save_stash(includes_untracked: bool) -> Operation {
    Operation::SaveStash {
        message: "Mine".to_owned(),
        includes_untracked,
    }
}

#[test]
fn an_undo_keeps_a_stash_that_another_app_adds_during_the_operation() {
    for name in ["save", "save all", "apply", "pop", "drop"] {
        println!("{name}");
        let shared = SharedList::new();
        let (test, repository) = (&shared.test, shared.test.repository());
        shared.save("oldest\n");
        let id = shared.save("mine\n");
        let operation = match name {
            "apply" | "pop" => Operation::ApplyStash {
                id,
                drops: name == "pop",
            },
            "drop" => Operation::DropStash { id },
            _ => {
                add_mixed_changes(test);
                save_stash(name == "save all")
            }
        };
        let (before, stashes) = (state_without_stashes(repository), stash_ids(repository));
        let others: BTreeSet<_> = shared.queue(1).into_iter().collect();
        done(repository, &operation);
        let after = (state_without_stashes(repository), stash_ids(repository));
        assert!(after.1.is_superset(&others));
        assert_eq!(after.1.contains(&id), !matches!(name, "pop" | "drop"));
        for _ in 0..2 {
            undo(repository).unwrap();
            pretty_assert(&state_without_stashes(repository), &before);
            assert_eq!(stash_ids(repository), &stashes | &others);
            redo(repository).unwrap();
            pretty_assert(&state_without_stashes(repository), &after.0);
            assert_eq!(stash_ids(repository), after.1);
        }
    }
}

#[test]
fn a_stash_that_another_app_adds_does_not_replace_the_selected_one() {
    for drops in [false, true] {
        let shared = SharedList::new();
        let repository = shared.test.repository();
        shared.save("oldest\n");
        let id = shared.save("mine\n");
        shared.queue(1);
        done(repository, &Operation::ApplyStash { id, drops });
        assert_eq!(shared.test.read("shared.txt").as_deref(), Some("mine\n"));
        assert_eq!(shared.list().contains(&id), !drops);
        let commands = &repository.journal().unwrap()[0].commands;
        assert_eq!(commands[0], format!("git stash apply {id}"));
    }
}

#[test]
fn a_stash_that_git_deletes_by_mistake_returns_to_its_place() {
    let shared = SharedList::new();
    let repository = shared.test.repository();
    let stashes = ["1\n", "2\n", "3\n", "4\n"].map(|content| shared.save(content));
    let descriptions = |name: &str| {
        let format = format!("--format={name}");
        let list = shared.test.git(&["stash", "list", "--date=unix", &format]);
        list.lines().map(str::to_owned).collect::<Vec<_>>()
    };
    let before = descriptions("%H %gs");
    // Git deletes the other new stash first, and then the one above the selected one.
    for (index, id) in [(3, stashes[3]), (1, stashes[1])] {
        let other = shared.queue(1)[0];
        let position = shared.list().iter().position(|stash| *stash == id).unwrap();
        done(repository, &Operation::DropStash { id });
        let mut expected = before.clone();
        expected.remove(3 - index);
        expected.insert(0, format!("{other} {OTHER}"));
        // Git keeps the description from the list, and otherwise the one from the commit.
        let found: Vec<_> = descriptions("%H %gs")
            .iter()
            .map(|line| line.replace("Other 1", "Other"))
            .collect();
        assert_eq!(found, expected);
        let commands = &repository.journal().unwrap()[0].commands;
        assert_eq!(commands[0], format!("git stash drop stash@{{{position}}}"));
        assert!(commands[1].starts_with("git stash store "), "{commands:?}");
        let last = format!("git stash drop stash@{{{}}}", position + 1);
        assert_eq!(commands.last(), Some(&last));
        undo(repository).unwrap();
        assert!(shared.list().contains(&id));
        let position = shared.list().iter().position(|stash| *stash == other);
        let name = format!("stash@{{{}}}", position.unwrap());
        shared.test.git(&["stash", "drop", &name]);
        assert_eq!(descriptions("%H %gs"), before);
    }
}

#[test]
fn a_deletion_ends_if_another_app_adds_stashes_without_a_pause() {
    for name in ["drop", "undo"] {
        let shared = SharedList::new();
        let repository = shared.test.repository();
        for content in ["1\n", "2\n"] {
            shared.save(content);
        }
        let mut stashes = stash_ids(repository);
        let id = shared.list()[0];
        let result = if name == "drop" {
            stashes.extend(shared.queue(20));
            let operation = Operation::DropStash { id };
            let execution = repository.perform(&operation, &Control::default());
            execution.result.map(drop)
        } else {
            shared.test.write("shared.txt", "mine\n");
            done(repository, &save_stash(false));
            stashes = stash_ids(repository);
            stashes.extend(shared.queue(20));
            undo(repository).map(drop)
        };
        let Err(Error::NotPossible(text)) = result else {
            panic!("{result:?}");
        };
        assert!(
            text.starts_with("Another app changes the stashes"),
            "{text}"
        );
        let left = fs::read_to_string(&shared.queue).unwrap();
        for id in left.lines() {
            stashes.remove(&id.parse().unwrap());
        }
        assert_eq!(stash_ids(repository), stashes, "{name}");
    }
}

#[test]
fn an_undo_deletes_only_the_stash_with_the_changes_of_the_user() {
    // The stash of the other working tree has the same commit and the same index.
    let shared = SharedList::new();
    let (test, repository) = (&shared.test, shared.test.repository());
    let other = test.beside("other");
    test.git(&["worktree", "add", "--detach", &other.to_string_lossy()]);
    fs::write(other.join("a.txt"), "other\n").unwrap();
    test.git_in(&other, &["stash", "push", "--include-untracked"]);
    let id = test.tip("stash@{0}");
    test.git(&["stash", "drop"]);
    test.write("a.txt", "mine\n");
    test.write("b.txt", "mine\n");
    let before = state(repository);
    fs::write(&shared.queue, format!("{id}\n")).unwrap();
    done(repository, &save_stash(true));
    assert_eq!(shared.list().len(), 2);
    undo(repository).unwrap();
    assert_eq!(shared.list(), [id]);
    test.git(&["stash", "drop"]);
    pretty_assert(&state(repository), &before);
}

/// Nothing shows whether the operation created a stash with other changes.
#[test]
fn a_stash_with_other_changes_stays_after_the_undo() {
    let shared = SharedList::new();
    let (test, repository) = (&shared.test, shared.test.repository());
    test.write("shared.txt", "mine\n");
    fs::write(&shared.change, "later\n").unwrap();
    done(repository, &save_stash(false));
    let stashes = shared.list();
    assert_eq!(stashes.len(), 1);
    undo(repository).unwrap();
    assert_eq!(test.read("shared.txt").as_deref(), Some("mine\n"));
    assert_eq!(shared.list(), stashes);
}

#[test]
fn an_undo_keeps_a_file_that_the_user_saves_while_git_applies_a_stash() {
    for (drops, has_conflict) in [(false, false), (true, false), (false, true)] {
        let shared = SharedList::new();
        let (test, repository) = (&shared.test, shared.test.repository());
        let id = shared.save("mine\n");
        if has_conflict {
            test.commit_file("shared.txt", "other\n", "Change the same file");
        }
        let before = test.read("shared.txt");
        fs::write(&shared.change, "later\n").unwrap();
        let operation = Operation::ApplyStash { id, drops };
        let result = repository.perform(&operation, &Control::default()).result;
        assert_eq!(matches!(result, Ok(Outcome::Done(_))), !has_conflict);
        assert_eq!(test.read("kept.txt").as_deref(), Some("later\n"));
        let applied = test.read("shared.txt");
        assert_ne!(applied, before);
        undo(repository).unwrap();
        assert_eq!(test.read("shared.txt"), before);
        assert_eq!(test.read("kept.txt").as_deref(), Some("later\n"));
        redo(repository).unwrap();
        assert_eq!(test.read("shared.txt"), applied);
        assert_eq!(test.read("kept.txt").as_deref(), Some("later\n"));
    }
}

/// Git can change files that the stash does not contain.
#[test]
fn an_undo_returns_the_other_files_that_an_applied_stash_changes() {
    for name in ["renamed file", "renamed folder", "file", "ignored folder"] {
        println!("{name}");
        let test = two_branches();
        let repository = test.repository();
        test.write("folder/a.txt", "1\n2\n3\n4\n5\n");
        test.git(&["add", "--all"]);
        test.commit("Add a folder");
        match name {
            "renamed file" => test.write("shared.txt", "1\n2\n3\n4\nmine\n"),
            "renamed folder" => {
                test.git(&["mv", "folder", "moved"]);
                test.write("moved/a.txt", "1\n2\n3\n4\nmine\n");
            }
            "file" => test.write("place/new.txt", "mine\n"),
            _ => test.write("build", "mine\n"),
        }
        test.git(&["add", "--all"]);
        test.git(&["stash", "push"]);
        let id = test.tip("stash@{0}");
        match name {
            "renamed file" => {
                test.git(&["mv", "shared.txt", "renamed.txt"]);
                test.commit("Rename the file");
            }
            "renamed folder" => {
                test.commit_file("folder/b.txt", "later\n", "Add a file");
            }
            "file" => {
                test.commit_file("place", "file\n", "Add a file");
            }
            _ => {
                test.commit_file(".gitignore", "build/\n", "Ignore a folder");
                test.write("build/a.o", "result\n");
            }
        }
        let before = state(repository);
        let files = test.read("build/a.o");
        let operation = Operation::ApplyStash { id, drops: false };
        let result = repository.perform(&operation, &Control::default()).result;
        println!("{result:?}\n{}", test.git(&["status", "--short"]));
        if state(repository) != before {
            check_steps(repository, &before);
        }
        assert_eq!(test.read("build/a.o"), files);
    }
}

/// The earlier version of the saved file exists only in the stash.
#[test]
fn a_new_stash_stays_if_the_user_saves_a_file_during_the_operation() {
    let cases = [
        ("save", "later\n", 0o644),
        ("save all", "later\n", 0o644),
        ("save", "kept\n", 0o755),
        ("merge", "later\n", 0o644),
    ];
    for (name, content, mode) in cases {
        println!("{name}, {mode:o}");
        let shared = SharedList::new();
        let (test, repository) = (&shared.test, shared.test.repository());
        test.git(&["switch", "--create", "feature"]);
        test.commit_file("shared.txt", "feature\n", "Change on feature");
        test.git(&["switch", "main"]);
        test.git(&["config", "merge.autoStash", "true"]);
        test.write("shared.txt", "mine\n");
        if name != "merge" {
            test.write("kept.txt", "mine\n");
        }
        fs::write(&shared.later_change, content).unwrap();
        fs::set_permissions(&shared.later_change, fs::Permissions::from_mode(mode)).unwrap();
        let operation = match name {
            "merge" => merge(repository, "feature", MergeMode::Automatic),
            _ => save_stash(name == "save all"),
        };
        perform(repository, &operation);
        let after = state(repository);
        let stashes = shared.list();
        assert_eq!(stashes.len(), 1);
        for _ in 0..2 {
            undo(repository).unwrap();
            assert_eq!(test.read("shared.txt").as_deref(), Some("mine\n"));
            assert_eq!(test.read("kept.txt").as_deref(), Some(content));
            assert_eq!(shared.list(), stashes);
            redo(repository).unwrap();
            pretty_assert(&state(repository), &after);
        }
    }
}

/// Lets Git compare the content of all new files. Otherwise, Git reports a file whose
/// commit has another form only if it wrote the index in the same second.
pub(super) fn keep_index_old(test: &TestRepository) {
    let command = "touch -A -0100 .git/index";
    add_hook(test, "post-index-change", command);
}

/// Commits only the given files.
fn commit_paths(test: &TestRepository, paths: &[&str]) {
    test.git(&[&["add"], paths].concat());
    test.git(&["commit", "--message", "Change files"]);
}

/// Creates a repository in which `doc.txt` and `plain.txt` have another form than the one
/// that Git would add. Git therefore reports both files as changed directly after a
/// checkout. `main` and `feature` changed the same line of `shared.txt`.
fn with_other_forms() -> TestRepository {
    let test = TestRepository::new();
    keep_index_old(&test);
    test.write("shared.txt", "start\n");
    test.write("plain.txt", "one\r\ntwo\r\n");
    test.commit_file("doc.txt", "one\ntwo\n", "Start");
    test.git(&["config", "filter.quote.clean", "sed 's/^/> /'"]);
    test.git(&["config", "filter.quote.smudge", "sed 's/^> //'"]);
    test.git(&["config", "filter.quote.required", "true"]);
    test.write(".gitattributes", "doc.txt filter=quote\nplain.txt text\n");
    commit_paths(&test, &[".gitattributes"]);
    test.git(&["switch", "--create", "feature"]);
    test.write("shared.txt", "feature\n");
    commit_paths(&test, &["shared.txt"]);
    test.git(&["switch", "main"]);
    test.write("main.txt", "main\n");
    commit_paths(&test, &["main.txt"]);
    test.git(&["branch", "--set-upstream-to", "feature"]);
    test.git(&["config", "merge.autoStash", "true"]);
    test
}

/// Operations that write the files of the current commit again. A pull is another one.
const REWRITES: [&str; 5] = ["save", "save all", "reset", "reset to parent", "merge"];

/// Changes files of [`with_other_forms`], and returns the operation with the name.
fn rewrite(test: &TestRepository, name: &str) -> Operation {
    for path in ["doc.txt", "plain.txt", "shared.txt"] {
        test.write(path, "mine\n");
    }
    test.write("untracked.txt", "untracked\n");
    let repository = test.repository();
    match name {
        "save" => save_stash(false),
        "save all" => save_stash(true),
        "reset" => reset(repository, "HEAD", ResetMode::Hard),
        "reset to parent" => reset(repository, "HEAD~1", ResetMode::Hard),
        "merge" => merge(repository, "feature", MergeMode::Automatic),
        _ => pull(repository, PullMode::Rebase),
    }
}

#[test]
fn an_undo_returns_the_changes_of_a_file_whose_commit_has_another_form() {
    for name in REWRITES.into_iter().chain(["pull"]) {
        println!("{name}");
        let test = with_other_forms();
        let repository = test.repository();
        let operation = rewrite(&test, name);
        let before = state(repository);
        let result = repository.perform(&operation, &Control::default()).result;
        // Git does not start a rebase with files that it reports as changed.
        assert_eq!(result.is_err(), name == "pull", "{result:?}");
        assert_eq!(test.read("doc.txt").as_deref(), Some("one\ntwo\n"));
        assert_eq!(test.read("plain.txt").as_deref(), Some("one\r\ntwo\r\n"));
        assert_eq!(
            stash_ids(repository).len(),
            usize::from(!name.starts_with("reset"))
        );
        // The redo writes the file with the line breaks of its attributes.
        let after = state(repository).replace("\\r\\n", "\\n");
        undo(repository).unwrap();
        pretty_assert(&state(repository), &before);
        redo(repository).unwrap();
        pretty_assert(&state(repository), &after);
        undo(repository).unwrap();
        pretty_assert(&state(repository), &before);
    }
}

/// Git trusts the times of the files that are older than the index. It then does not report
/// the other form of a file.
#[test]
fn an_undo_does_not_take_the_other_form_of_a_commit_for_later_work() {
    for name in REWRITES {
        println!("{name}");
        let test = with_other_forms();
        let repository = test.repository();
        add_hook(&test, "post-index-change", "touch -A 0100 .git/index");
        let operation = rewrite(&test, name);
        let before = state(repository);
        // The changes of `shared.txt` conflict with the ones on `feature`.
        perform(repository, &operation);
        // The redo writes the file with the line breaks of its attributes.
        let after = state(repository).replace("\\r\\n", "\\n");
        for _ in 0..2 {
            undo(repository).unwrap();
            pretty_assert(&state(repository), &before);
            redo(repository).unwrap();
            pretty_assert(&state(repository).replace("\\r\\n", "\\n"), &after);
        }
        if name.starts_with("reset") {
            test.write("doc.txt", "later\n");
            assert_refused(repository, "doc.txt");
        }
    }
}

/// Nothing shows whether Git or the user wrote a file if its filter fails.
#[test]
fn a_failed_filter_keeps_only_its_own_file_and_the_stash() {
    let test = with_other_forms();
    let repository = test.repository();
    // Only the operation itself can write the file.
    let command = "test ! -e .git/used && touch .git/used && sed 's/^> //'";
    test.git(&["config", "filter.quote.smudge", command]);
    test.write("doc.txt", "mine\n");
    test.write("plain.txt", "mine\n");
    done(repository, &save_stash(false));
    let stashes = stash_ids(repository);
    undo(repository).unwrap();
    assert_eq!(test.read("plain.txt").as_deref(), Some("mine\n"));
    assert_eq!(test.read("doc.txt").as_deref(), Some("one\ntwo\n"));
    assert_eq!(stash_ids(repository), stashes);
    assert_eq!(test.git(&["show", "stash@{0}:doc.txt"]), "> mine");
}

/// An operation that Git interrupts in the middle leaves files that differ from the index.
/// A file with another form also differs, but Git wrote it completely.
#[test]
fn a_refused_merge_can_continue_with_a_file_whose_commit_has_another_form() {
    let test = TestRepository::new();
    keep_index_old(&test);
    test.commit_file(".gitattributes", "new.txt text\n", "Start");
    test.git(&["switch", "--create", "feature"]);
    test.write("new.txt", "one\r\ntwo\r\n");
    let id = test.git(&["hash-object", "-w", "--no-filters", "new.txt"]);
    let entry = format!("100644,{id},new.txt");
    test.git(&["update-index", "--add", "--cacheinfo", &entry]);
    test.git(&["commit", "--message", "Add a file"]);
    fs::remove_file(test.repository().root().join("new.txt")).unwrap();
    test.git(&["switch", "--force", "main"]);
    test.commit_file("main.txt", "main\n", "Work on main");
    add_hook(&test, "pre-merge-commit", "exit 1");
    let repository = test.repository();
    let before = state(repository);
    let operation = merge(repository, "feature", MergeMode::Automatic);
    interrupted(repository, &operation);
    assert_eq!(test.git(&["status", "--short"]), "AM new.txt");
    add_hook(&test, "pre-merge-commit", "exit 0");
    done(repository, &proceed(repository));
    undo(repository).unwrap();
    pretty_assert(&state(repository), &before);
}

/// Git follows a renamed file, also if the user created another file at the earlier place.
#[test]
fn an_undo_returns_a_renamed_file_although_a_new_file_has_the_earlier_name() {
    for drops in [false, true] {
        let test = two_branches();
        let repository = test.repository();
        test.write("shared.txt", "1\n2\n3\n4\nmine\n");
        test.git(&["stash", "push"]);
        let id = test.tip("stash@{0}");
        test.git(&["mv", "shared.txt", "renamed.txt"]);
        test.commit("Rename the file");
        test.write("shared.txt", "untracked\n");
        round_trip(repository, &Operation::ApplyStash { id, drops });
        redo(repository).unwrap();
        let content = test.read("renamed.txt");
        assert_eq!(content.as_deref(), Some("1\n2\n3\n4\nmine\n"));
        assert_eq!(test.read("shared.txt").as_deref(), Some("untracked\n"));
    }
}

/// On most Macs, both names mean the same file.
#[test]
fn an_undo_returns_a_file_whose_name_gets_another_case_in_a_stash() {
    for drops in [false, true] {
        for content in ["kept\n", "mine\n"] {
            println!("{drops}, {content:?}");
            let test = two_branches();
            let repository = test.repository();
            test.commit_file("Folder/a.txt", "a\n", "Add a folder");
            test.git(&["mv", "kept.txt", "KEPT.txt"]);
            test.git(&["mv", "Folder", "other"]);
            test.git(&["mv", "other", "folder"]);
            test.write("KEPT.txt", content);
            test.git(&["stash", "push"]);
            let id = test.tip("stash@{0}");
            let before = state(repository);
            let operation = Operation::ApplyStash { id, drops };
            done(repository, &operation);
            assert_eq!(test.read("KEPT.txt").as_deref(), Some(content));
            if content == "kept\n" {
                check_steps(repository, &before);
                continue;
            }
            undo(repository).unwrap();
            pretty_assert(&state(repository), &before);
            // The file with the earlier name is in the way. The stash still has the changes.
            let refusal = redo(repository).unwrap_err();
            assert!(matches!(refusal, Error::ChangedSince(_)), "{refusal:?}");
            pretty_assert(&state(repository), &before);
        }
    }
}
