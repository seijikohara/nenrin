//! The commands for worktrees.

mod add;

use std::path::{Path, PathBuf};

use gpui_kit::{
    App, AppContext as _, Entity, Task, Window,
    component::menu::{PopupMenu, PopupMenuItem},
};
use nenrin_git::{Error, Head, Operation, Repository, Status, Worktree};

pub use add::add;

use super::{Style, confirm, confirm_all, perform_in};
use crate::{
    assets::IconName,
    format,
    model::{Destination, RepositoryModel, Snapshot},
    settings::{Settings, Values},
    ui::{elements::copy, notices, sidebar::worktree_name},
};

/// The number of changed files, and the number of ignored files, that the question
/// before a removal lists.
const LISTED_FILES: usize = 8;

/// Adds the commands for a worktree.
pub fn worktree_menu(
    menu: PopupMenu,
    model: &Entity<RepositoryModel>,
    worktree: &Worktree,
) -> PopupMenu {
    let is_missing = worktree.is_missing;
    let folder = |label: &'static str, icon: IconName| {
        PopupMenuItem::new(label).icon(icon).disabled(is_missing)
    };
    let menu = menu
        .item(folder("Open", IconName::FolderOpen).on_click({
            let (model, path) = (model.clone(), worktree.path.clone());
            move |_, _, cx| {
                let destination = Destination::Repository(path.clone());
                model.update(cx, |model, cx| model.show(destination, cx));
            }
        }))
        .item(
            folder("Open in the terminal", IconName::SquareTerminal).on_click({
                let path = worktree.path.clone();
                move |_, window, cx| open_in_terminal(&path, window, cx)
            }),
        )
        .item(folder("Open in the editor", IconName::Code).on_click({
            let path = worktree.path.clone();
            move |_, window, cx| open_in_editor(&path, window, cx)
        }))
        .item(folder("Show in Finder", IconName::FolderSearch).on_click({
            let path = worktree.path.clone();
            move |_, _, _| nenrin_macos::reveal_in_finder(&path)
        }))
        .separator()
        .item(
            PopupMenuItem::new("Copy path")
                .icon(IconName::Copy)
                .on_click({
                    let path = worktree.path.display().to_string();
                    move |_, window, cx| copy(path.clone(), "the path", window, cx)
                }),
        )
        .separator();
    let (model, worktree) = (model.clone(), worktree.clone());
    if can_prune(&worktree) {
        menu.item(
            PopupMenuItem::new("Prune…")
                .icon(IconName::Trash)
                .danger()
                .on_click(move |_, window, cx| prune(&model, &worktree, window, cx)),
        )
    } else {
        menu.item(
            PopupMenuItem::new("Remove")
                .icon(IconName::Trash)
                .danger()
                .disabled(worktree.is_main || worktree.lock.is_some())
                .on_click(move |_, window, cx| remove(&model, &worktree, false, window, cx)),
        )
    }
}

/// Opens a folder in the terminal of the settings.
pub fn open_in_terminal(folder: &Path, window: &mut Window, cx: &mut App) {
    open_in(folder, "terminal", Values::terminal, window, cx);
}

/// Opens a folder in the editor of the settings.
pub fn open_in_editor(folder: &Path, window: &mut Window, cx: &mut App) {
    open_in(folder, "editor", Values::editor, window, cx);
}

/// Opens a folder in another app. `kind` is the noun for the message about a
/// missing app.
pub fn open_in(
    folder: &Path,
    kind: &str,
    select: impl FnOnce(&Values) -> Option<nenrin_macos::App>,
    window: &mut Window,
    cx: &mut App,
) {
    let app = select(Settings::get(cx));
    if !app.is_some_and(|app| nenrin_macos::open_folder(folder, &app)) {
        notices::inform(
            format!("Nenrin found no {kind}"),
            "Select another app in the settings.",
            window,
            cx,
        );
    }
}

/// Returns whether Git keeps information about a folder that is gone. Git never
/// prunes a locked worktree, because its folder can be on another disk.
pub fn can_prune(worktree: &Worktree) -> bool {
    worktree.is_missing && worktree.lock.is_none()
}

/// Asks before Git forgets a worktree whose folder is missing. The folder can be on a
/// disk that is not connected.
pub fn prune(
    model: &Entity<RepositoryModel>,
    worktree: &Worktree,
    window: &mut Window,
    cx: &mut App,
) {
    let worktrees = std::slice::from_ref(worktree);
    let explanation = explanation_of_prune(worktrees, keeps_commits(model, worktrees, cx));
    let operation = Operation::RemoveWorktree {
        path: worktree.path.clone(),
        discards_changes: false,
    };
    let name = worktree_name(worktree);
    let style = Style::new(format!("Prune {name}?"), "Prune").dangerous();
    let start = {
        let (model, path) = (model.clone(), worktree.path.clone());
        let (perform, window) = (perform_in(&model), window.window_handle());
        move |operations: Vec<Operation>, cx: &mut App| {
            if !path.join(".git").exists() {
                perform(operations, cx);
                return;
            }
            // The user connected the disk while the dialog was open. The operation would
            // delete the folder now.
            model.update(cx, |model, cx| model.refresh(cx));
            let title = format!("Nenrin did not prune {name}");
            cx.defer(move |cx| {
                // The window can be closed.
                let _ = window.update(cx, |_, window, cx| {
                    notices::inform(title, "The folder exists again.", window, cx);
                });
            });
        }
    };
    confirm_all(style, explanation, vec![operation], start, window, cx);
}

/// Asks before Git forgets all worktrees whose folders are missing.
pub fn prune_all(
    model: &Entity<RepositoryModel>,
    missing: &[Worktree],
    window: &mut Window,
    cx: &mut App,
) {
    let count = format::count(missing.len(), "missing worktree");
    let style = Style::new(format!("Prune {count}?"), "Prune").dangerous();
    let explanation = explanation_of_prune(missing, keeps_commits(model, missing, cx));
    confirm(
        style,
        explanation,
        Operation::PruneWorktrees,
        model,
        window,
        cx,
    );
}

/// Explains why a worktree has to stay. `open` is the folder in the window.
pub fn removal_obstacle(worktree: &Worktree, open: &Path) -> Option<&'static str> {
    if worktree.is_main {
        Some("The main worktree contains the repository.")
    } else if worktree.path == open {
        Some("The window shows this worktree. Open another one first.")
    } else if worktree.lock.is_some() {
        Some("The worktree is locked. Run `git worktree unlock` in a terminal first.")
    } else {
        None
    }
}

/// Removes a worktree. A dialog asks first if changes, commits, or ignored files
/// would be lost, because no undo can restore the folder.
///
/// `is_merged` tells that the default branch contains the commits of the
/// worktree.
pub fn remove(
    model: &Entity<RepositoryModel>,
    worktree: &Worktree,
    is_merged: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let repository = model.read(cx).repository();
    let title = format!("Nenrin cannot remove {}", worktree_name(worktree));
    if let Some(obstacle) = removal_obstacle(worktree, repository.root()) {
        notices::inform(title, obstacle, window, cx);
        return;
    }
    // The files can have changed since the window showed their number.
    let reading = cx.background_spawn({
        let (git, path) = (repository.git().clone(), worktree.path.clone());
        async move {
            let repository = Repository::open(&git, &path)?;
            Ok::<_, Error>((repository.status()?, repository.ignored_files()?))
        }
    });
    let (model, worktree) = (model.clone(), worktree.clone());
    window
        .spawn(cx, async move |cx| {
            let files = reading.await;
            // The window can be closed.
            let _ = cx.update(|window, cx| match files {
                Ok((status, ignored)) => {
                    let keeps_commits =
                        is_merged || keeps_commits(&model, std::slice::from_ref(&worktree), cx);
                    let losses = losses(&status, &ignored, keeps_commits);
                    let operation = Operation::RemoveWorktree {
                        path: worktree.path.clone(),
                        discards_changes: !status.changes.is_empty(),
                    };
                    if losses.is_empty() {
                        model.update(cx, |model, cx| model.perform(operation, cx));
                    } else {
                        let name = worktree_name(&worktree);
                        let style = Style::new(format!("Remove {name}?"), "Remove").dangerous();
                        let explanation = explanation(&losses, &worktree.head);
                        confirm(style, explanation, operation, &model, window, cx);
                    }
                }
                Err(error) => notices::show_error(title, &error, window, cx),
            });
        })
        .detach();
}

/// Asks before the removal of several worktrees whose work is in the default
/// branch. `perform` starts the removals.
///
/// The task reads the ignored files before the question. Without the task, no
/// question appears.
pub fn remove_finished(
    model: &Entity<RepositoryModel>,
    worktrees: Vec<Worktree>,
    perform: impl Fn(Vec<Operation>, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Task<()> {
    let git = model.read(cx).repository().git().clone();
    let reading = cx.background_spawn({
        let worktrees = worktrees.clone();
        async move {
            let mut ignored = Vec::new();
            for worktree in &worktrees {
                let name = PathBuf::from(worktree_name(worktree).as_ref());
                let files = Repository::open(&git, &worktree.path)?.ignored_files()?;
                ignored.extend(files.iter().map(|file| name.join(file)));
            }
            Ok::<_, Error>(ignored)
        }
    });
    window.spawn(cx, async move |cx| {
        let ignored = reading.await;
        // The window can be closed.
        let _ = cx.update(|window, cx| match ignored {
            Ok(ignored) => {
                let operations = worktrees.iter().map(|worktree| Operation::RemoveWorktree {
                    path: worktree.path.clone(),
                    discards_changes: false,
                });
                let count = format::count(worktrees.len(), "finished worktree");
                let style = Style::new(format!("Remove {count}?"), "Remove").dangerous();
                confirm_all(
                    style,
                    explanation_of_all(&worktrees, &ignored),
                    operations.collect(),
                    perform,
                    window,
                    cx,
                );
            }
            Err(error) => {
                let title = "Nenrin cannot remove the finished worktrees";
                notices::show_error(title, &error, window, cx);
            }
        });
    })
}

fn explanation_of_all(worktrees: &[Worktree], ignored: &[PathBuf]) -> String {
    let names: Vec<String> = worktrees
        .iter()
        .map(|worktree| format!("{} on {}", worktree_name(worktree), worktree.head.label()))
        .collect();
    let mut parts = vec![format!(
        "The default branch contains the work of these worktrees:\n{}",
        names.join("\n")
    )];
    parts.extend(ignored_loss(ignored));
    parts
        .push("Nenrin deletes the folders, and no undo is possible. The branches stay.".to_owned());
    parts.join("\n\n")
}

/// Explains what a prune does to worktrees whose folders are missing.
fn explanation_of_prune(worktrees: &[Worktree], keeps_commits: bool) -> String {
    let folders: Vec<String> = worktrees
        .iter()
        .map(|worktree| {
            let (name, location) = format::name_and_location(&worktree.path);
            format!("{name} in {location}")
        })
        .collect();
    let folders = folders.join("\n");
    let mut parts = vec![
        format!("Git forgets these worktrees, because their folders are missing:\n{folders}"),
        "If a folder is on a disk that is not connected, click Cancel. Connect the disk, and \
         open the worktree again. After a prune, Git does not work in the folder any more."
            .to_owned(),
    ];
    if !keeps_commits {
        parts.push("A worktree has no branch, so its commits can get lost.".to_owned());
    }
    parts.push("No undo is possible. The branches stay.".to_owned());
    parts.join("\n\n")
}

/// Returns whether branches or tags keep the commits of all these worktrees.
fn keeps_commits(model: &Entity<RepositoryModel>, worktrees: &[Worktree], cx: &App) -> bool {
    let snapshot = model.read(cx).snapshot();
    snapshot.is_some_and(|snapshot| {
        let mut heads = worktrees.iter().map(|worktree| &worktree.head);
        heads.all(|head| has_name(snapshot, head))
    })
}

/// Returns whether a branch or a tag keeps the commits of a worktree after its
/// removal.
fn has_name(snapshot: &Snapshot, head: &Head) -> bool {
    let Head::Detached(id) = head else {
        return true;
    };
    let refs = &snapshot.refs;
    let branches = refs.branches.iter().map(|branch| branch.tip);
    let remote_branches = refs.remote_branches.iter().map(|branch| branch.tip);
    let tags = refs.tags.iter().map(|tag| tag.target);
    let mut tips = branches.chain(remote_branches).chain(tags);
    tips.any(|tip| tip == *id)
}

/// Writes the first paths on separate lines, and then the number of the others.
fn first_paths<'a>(paths: impl ExactSizeIterator<Item = &'a PathBuf>, noun: &str) -> String {
    let count = paths.len();
    let mut lines: Vec<String> = paths
        .take(LISTED_FILES)
        .map(|path| path.display().to_string())
        .collect();
    let rest = count - lines.len();
    if rest > 0 {
        lines.push(format!(
            "and {}",
            format::count(rest, &format!("more {noun}"))
        ));
    }
    lines.join("\n")
}

/// Describes the files that only the folder contains, because Git ignores them.
fn ignored_loss(ignored: &[PathBuf]) -> Option<String> {
    let pronoun = match ignored.len() {
        0 => return None,
        1 => "it",
        _ => "them",
    };
    // An entry can be a folder.
    Some(format!(
        "Git ignores {}, so no commit contains {pronoun}:\n{}",
        format::count(ignored.len(), "item"),
        first_paths(ignored.iter(), "item")
    ))
}

/// Describes the work that disappears together with a worktree.
fn losses(status: &Status, ignored: &[PathBuf], keeps_commits: bool) -> Vec<String> {
    let mut losses = Vec::new();
    if !status.changes.is_empty() {
        let files = status.changes.iter().map(|change| &change.path);
        losses.push(format!(
            "The changes in {} are not in a commit:\n{}",
            format::count(status.changes.len(), "file"),
            first_paths(files, "file")
        ));
    }
    losses.extend(ignored_loss(ignored));
    if let Some(operation) = &status.in_progress {
        losses.push(format!("The {} is not complete.", operation.name()));
    }
    if !keeps_commits {
        losses.push("The worktree has no branch, so its commits can get lost.".to_owned());
    }
    losses
}

fn explanation(losses: &[String], head: &Head) -> String {
    let rest = match head {
        Head::Branch { name, .. } => format!("The branch {name} and its commits stay."),
        Head::Detached(_) => String::new(),
    };
    let end = format!("Nenrin deletes the folder, and no undo is possible. {rest}");
    format!("{}\n\n{}", losses.join("\n\n"), end.trim_end())
}

#[cfg(test)]
mod tests {
    use gpui_kit::{TestAppContext, test::TestWindowExt as _};
    use nenrin_git::testing::TestRepository;

    use super::*;
    use crate::ui::dialogs::testing::TestWindow;

    #[gpui_kit::test]
    fn the_fields_of_a_new_worktree_have_names_and_an_order(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        let mut window = TestWindow::new(test.repository(), cx);
        window.open(|model, window, cx| add(model, None, window, cx));
        assert_eq!(window.is_focused("Name"), Some(true));
        for label in ["Start at", "Folder", "Select location…"] {
            window.press("tab");
            assert_eq!(window.is_focused(label), Some(true), "{label}");
        }
    }

    #[gpui_kit::test]
    fn the_menu_forgets_only_the_selected_worktree_after_a_question(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        for name in ["project-one", "project-two"] {
            let path = test.beside(name).display().to_string();
            test.git(&["worktree", "add", "--quiet", "--detach", &path]);
            std::fs::remove_dir_all(path).unwrap();
        }
        let mut window = TestWindow::new(test.repository(), cx);
        window.press("cmd-3");
        // The first row is the main worktree.
        window.update(|window, cx| window.right_click(("worktree", 1_usize), cx));
        window.click("Prune…");
        assert_eq!(window.snapshot().worktrees.len(), 3);
        window.click("Prune");
        let worktrees = window.snapshot().worktrees;
        let names: Vec<_> = worktrees.iter().map(worktree_name).collect();
        assert_eq!(names, ["project", "project-two"]);
    }

    #[test]
    fn the_question_before_a_prune_names_the_folders() {
        let test = TestRepository::new();
        test.commit("Start");
        let worktrees = test.repository().worktrees().unwrap();
        let (name, location) = format::name_and_location(test.repository().root());
        let text = explanation_of_prune(&worktrees, true);
        assert!(
            text.contains(&format!("\n{name} in {location}\n")),
            "{text}"
        );
        assert!(!text.contains("get lost"), "{text}");
        assert!(explanation_of_prune(&worktrees, false).contains("get lost"));
    }

    #[test]
    fn the_question_lists_the_first_ignored_files() {
        let test = TestRepository::new();
        test.commit_file(".gitignore", "*.local\ntarget/\n", "Ignore files");
        let ignored = || test.repository().ignored_files().unwrap();
        let status = test.repository().status().unwrap();
        assert!(losses(&status, &ignored(), true).is_empty());

        test.write("a.local", "one\n");
        assert_eq!(
            losses(&status, &ignored(), true),
            ["Git ignores 1 item, so no commit contains it:\na.local"]
        );
        for name in ["b", "c", "d", "e", "f", "g", "h", "i"] {
            test.write(&format!("{name}.local"), "one\n");
        }
        test.write("target/debug/app", "one\n");
        assert_eq!(
            losses(&status, &ignored(), true),
            [
                "Git ignores 10 items, so no commit contains them:\na.local\nb.local\nc.local\n\
                 d.local\ne.local\nf.local\ng.local\nh.local\nand 2 more items"
            ]
        );
    }

    #[test]
    fn the_question_about_several_worktrees_lists_the_ignored_files() {
        let test = TestRepository::new();
        test.commit("Start");
        let worktrees = test.repository().worktrees().unwrap();
        let start = "The default branch contains the work of these worktrees:\nproject on main\n\n";
        let end = "Nenrin deletes the folders, and no undo is possible. The branches stay.";
        assert_eq!(explanation_of_all(&worktrees, &[]), format!("{start}{end}"));
        let ignored = ["project/a.local", "project/target/"].map(PathBuf::from);
        let list = "Git ignores 2 items, so no commit contains them:\nproject/a.local\n\
                    project/target/\n\n";
        assert_eq!(
            explanation_of_all(&worktrees, &ignored),
            format!("{start}{list}{end}")
        );
    }
}
