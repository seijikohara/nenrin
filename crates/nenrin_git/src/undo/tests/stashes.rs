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
    /// The folder with the program that runs instead of Git.
    _folder: tempfile::TempDir,
}

impl SharedList {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let queue = folder.path().join("queue");
        fs::write(&queue, "").unwrap();
        let change = folder.path().join("change");
        let program = folder.path().join("git");
        let script = format!(
            "#!/bin/sh\n\
             case \" $* \" in *' stash push '* | *' stash apply '* | *' stash pop '* | \
             *' stash drop '*)\n\
             if read -r id < '{queue}'; then\n\
             /usr/bin/sed -i '' 1d '{queue}'\n\
             '{git}' stash store --message 'On main: Other' \"$id\"\n\
             fi\n\
             test ! -e '{change}' || /bin/mv '{change}' kept.txt;;\n\
             esac\n\
             exec '{git}' \"$@\"\n",
            queue = queue.display(),
            change = change.display(),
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
