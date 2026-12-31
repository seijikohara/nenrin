//! The lists that a user can search: commands, repositories, and branches.

use std::{path::PathBuf, sync::Arc};

use gpui_kit::{App, AppContext as _, Context, Entity, Window};
use nenrin_git::{Operation, Repository, Worktree};

use super::{
    Shell,
    palette::{self, Entry},
    shell::GitState,
    sidebar::worktree_name,
};
use crate::{
    actions::{
        About, AddWorktree, CloneRepository, Commit, CreateBranch, CreateRepository, CreateTag,
        Fetch, Find, LargerText, ManageRemotes, Merge, OpenInEditor, OpenInTerminal, OpenOnServer,
        OpenRepository, Pull, Push, Rebase, RedoOperation, Refresh, ResetTextSize, SaveStash,
        ShowChanges, ShowHistory, ShowInFinder, ShowSettings, ShowStashes, ShowUndoHistory,
        ShowWorktrees, SmallerText, StageAll, SwitchBranch, SwitchRepository, ToggleDiffLayout,
        ToggleLineWrap, ToggleSidebar, ToggleSpaces, UndoOperation, UnstageAll,
    },
    assets::IconName,
    format,
    model::{Destination, RepositoryModel, Snapshot},
    settings::Settings,
};

/// The number of repositories whose worktrees the list contains. The app reads
/// them each time when the list opens.
const WORKTREE_LIMIT: usize = 20;

impl Shell {
    /// Shows all commands that work now.
    pub(super) fn show_commands(&self, window: &mut Window, cx: &mut Context<Self>) {
        palette::open(
            "Search the commands",
            commands(self.model(), cx),
            window,
            cx,
        );
    }

    /// Shows the branches to switch to.
    pub(super) fn show_branches(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(model) = self.model() {
            palette::open("Switch to a branch", branches(model, cx), window, cx);
        }
    }

    /// Shows the known repositories, and their worktrees.
    pub(super) fn show_repositories(&self, window: &mut Window, cx: &mut Context<Self>) {
        let GitState::Found(git) = &self.git else {
            return;
        };
        let known = Settings::get(cx).repositories.clone();
        let current = self
            .model()
            .map(|model| model.read(cx).repository().root().to_owned());
        let shell = cx.entity();
        let entries = repositories(&shell, &known, &[], current.as_ref());
        let palette = palette::open("Switch to a repository", entries, window, cx);

        // The folders can be on a slow volume, so the list appears first.
        let git = git.clone();
        let reading = cx.background_spawn(async move {
            let existing: Vec<PathBuf> = known.into_iter().filter(|path| path.is_dir()).collect();
            let worktrees: Vec<Vec<Worktree>> = existing
                .iter()
                .take(WORKTREE_LIMIT)
                .filter_map(|path| Repository::open(&git, path).ok()?.worktrees().ok())
                .filter(|worktrees| worktrees.len() > 1)
                .collect();
            (existing, worktrees)
        });
        cx.spawn(async move |_, cx| {
            let (existing, worktrees) = reading.await;
            let entries = repositories(&shell, &existing, &worktrees, current.as_ref());
            palette.update(cx, |palette, cx| palette.set_entries(entries, cx));
        })
        .detach();
    }
}

fn repositories(
    shell: &Entity<Shell>,
    known: &[PathBuf],
    worktrees: &[Vec<Worktree>],
    current: Option<&PathBuf>,
) -> Vec<Entry> {
    let open = |path: &PathBuf| {
        let (shell, path) = (shell.downgrade(), path.clone());
        move |window: &mut Window, cx: &mut App| {
            // The window can be closed.
            let _ = shell.update(cx, |shell, cx| shell.open(path.clone(), window, cx));
        }
    };
    let repositories = known.iter().map(|path| {
        let (name, location) = format::name_and_location(path);
        Entry::call("Repositories", IconName::FolderGit2, name, open(path))
            .detail(location)
            .checked(Some(path) == current)
    });
    let mut seen: Vec<&PathBuf> = known.iter().collect();
    let mut entries: Vec<Entry> = repositories.collect();
    for group in worktrees {
        let Some(main) = group.iter().find(|worktree| worktree.is_main) else {
            continue;
        };
        for worktree in group.iter().filter(|worktree| !worktree.is_missing) {
            // The list of repositories can contain a worktree already.
            if seen.contains(&&worktree.path) {
                continue;
            }
            seen.push(&worktree.path);
            entries.push(
                Entry::call(
                    "Worktrees",
                    IconName::GitBranch,
                    worktree_name(worktree),
                    open(&worktree.path),
                )
                .detail(format!(
                    "{} on {}",
                    worktree_name(main),
                    worktree.head.label()
                ))
                .checked(Some(&worktree.path) == current),
            );
        }
    }
    const GROUP: &str = "Add a repository";
    entries.extend([
        Entry::action(GROUP, IconName::FolderOpen, "Open…", OpenRepository),
        Entry::action(GROUP, IconName::Download, "Clone…", CloneRepository),
        Entry::action(GROUP, IconName::FolderPlus, "Create…", CreateRepository),
    ]);
    entries
}

fn branches(model: &Entity<RepositoryModel>, cx: &App) -> Vec<Entry> {
    let state = model.read(cx);
    let Some(snapshot) = state.snapshot() else {
        return Vec::new();
    };
    let root = state.repository().root();
    let now = format::now();
    let refs = &snapshot.refs;
    let switch = |name: String| {
        let model = model.clone();
        move |_: &mut Window, cx: &mut App| {
            let operation = Operation::SwitchBranch { name: name.clone() };
            model.update(cx, |model, cx| model.perform(operation, cx));
        }
    };
    let mut local: Vec<_> = refs.branches.iter().collect();
    local.sort_by_key(|branch| std::cmp::Reverse(branch.committed_at));
    let local = local.into_iter().map(|branch| {
        let age = format::age(branch.committed_at, now);
        // Git refuses to check out a branch in two worktrees.
        match branch.worktree.as_ref().filter(|path| *path != root) {
            Some(path) => {
                let (model, path) = (model.clone(), path.clone());
                let detail = format!("Open its worktree {}", format::folder_and_name(&path).1);
                Entry::call(
                    "Branches",
                    IconName::FolderGit2,
                    branch.name.clone(),
                    move |_, cx| {
                        let destination = Destination::Repository(path.clone());
                        model.update(cx, |model, cx| model.show(destination, cx));
                    },
                )
                .detail(detail)
            }
            None => Entry::call(
                "Branches",
                IconName::GitBranch,
                branch.name.clone(),
                switch(branch.full_name()),
            )
            .detail(format!("{age}: {}", branch.subject))
            .checked(snapshot.status.head.branch() == Some(&branch.name)),
        }
    });
    let mut remote: Vec<_> = refs
        .remote_branches
        .iter()
        .filter(|branch| refs.branches.iter().all(|local| local.name != branch.name))
        .collect();
    remote.sort_by_key(|branch| std::cmp::Reverse(branch.committed_at));
    let remote = remote.into_iter().map(|branch| {
        let name = format!("{}/{}", branch.remote, branch.name);
        Entry::call(
            "Remote branches",
            IconName::Cloud,
            name,
            switch(branch.full_name()),
        )
        .detail(format::age(branch.committed_at, now))
    });
    let create = Entry::action("New", IconName::GitBranchPlus, "New branch…", CreateBranch);
    local.chain(remote).chain([create]).collect()
}

/// Returns the rows for the commands. Most commands need a repository.
fn commands(model: Option<&Entity<RepositoryModel>>, cx: &App) -> Vec<Entry> {
    let app = [
        Entry::action(
            "App",
            IconName::FolderGit2,
            "Switch repository…",
            SwitchRepository,
        ),
        Entry::action(
            "App",
            IconName::FolderOpen,
            "Open repository…",
            OpenRepository,
        ),
        Entry::action(
            "App",
            IconName::Download,
            "Clone repository…",
            CloneRepository,
        ),
        Entry::action(
            "App",
            IconName::FolderPlus,
            "Create repository…",
            CreateRepository,
        ),
        Entry::action("App", IconName::Settings, "Settings…", ShowSettings),
        Entry::action("App", IconName::Plus, "Larger text", LargerText),
        Entry::action("App", IconName::Minus, "Smaller text", SmallerText),
        Entry::action("App", IconName::Undo2, "Original text size", ResetTextSize),
        Entry::action("App", IconName::CircleAlert, "About Nenrin", About),
    ];
    let Some(model) = model else {
        return app.into();
    };
    const REPOSITORY: &str = "Repository";
    const BRANCH: &str = "Branch";
    const VIEW: &str = "View";
    const OPEN: &str = "Open";
    let commands = [
        Entry::action(REPOSITORY, IconName::Undo2, "Undo operation", UndoOperation),
        Entry::action(REPOSITORY, IconName::Redo2, "Redo operation", RedoOperation),
        Entry::action(REPOSITORY, IconName::GitCommitHorizontal, "Commit", Commit),
        Entry::action(REPOSITORY, IconName::Plus, "Stage all", StageAll),
        Entry::action(REPOSITORY, IconName::Minus, "Unstage all", UnstageAll),
        Entry::action(REPOSITORY, IconName::Archive, "Stash changes…", SaveStash),
        Entry::action(REPOSITORY, IconName::RefreshCw, "Fetch", Fetch),
        Entry::action(REPOSITORY, IconName::ArrowDownToLine, "Pull", Pull),
        Entry::action(REPOSITORY, IconName::ArrowUpFromLine, "Push", Push),
        Entry::action(REPOSITORY, IconName::Cloud, "Remotes…", ManageRemotes),
        Entry::action(BRANCH, IconName::GitBranch, "Switch branch…", SwitchBranch),
        Entry::action(BRANCH, IconName::GitBranchPlus, "New branch…", CreateBranch),
        Entry::action(BRANCH, IconName::GitMerge, "Merge…", Merge),
        Entry::action(BRANCH, IconName::GitPullRequestArrow, "Rebase…", Rebase),
        Entry::action(BRANCH, IconName::Tag, "New tag…", CreateTag),
        Entry::action(BRANCH, IconName::FolderPlus, "New worktree…", AddWorktree),
        Entry::action(VIEW, IconName::FileDiff, "Show changes", ShowChanges),
        Entry::action(VIEW, IconName::GitGraph, "Show history", ShowHistory),
        Entry::action(VIEW, IconName::FolderGit2, "Show worktrees", ShowWorktrees),
        Entry::action(VIEW, IconName::Archive, "Show stashes", ShowStashes),
        Entry::action(
            VIEW,
            IconName::RotateCcwClock,
            "Show undo history",
            ShowUndoHistory,
        ),
        Entry::action(VIEW, IconName::Search, "Find in the page", Find),
        Entry::action(
            VIEW,
            IconName::PanelLeft,
            "Show or hide the sidebar",
            ToggleSidebar,
        ),
        Entry::action(
            VIEW,
            IconName::Columns2,
            "Unified or split differences",
            ToggleDiffLayout,
        ),
        Entry::action(VIEW, IconName::TextWrap, "Wrap lines", ToggleLineWrap),
        Entry::action(
            VIEW,
            IconName::Pilcrow,
            "Ignore changes of spaces",
            ToggleSpaces,
        ),
        Entry::action(VIEW, IconName::RefreshCw, "Refresh", Refresh),
        Entry::action(
            OPEN,
            IconName::SquareTerminal,
            "Open in the terminal",
            OpenInTerminal,
        ),
        Entry::action(OPEN, IconName::Code, "Open in the editor", OpenInEditor),
        Entry::action(OPEN, IconName::FolderSearch, "Show in Finder", ShowInFinder),
        Entry::action(
            OPEN,
            IconName::ExternalLink,
            "Open the website of the repository",
            OpenOnServer,
        ),
    ];
    let has_submodules = |snapshot: &Arc<Snapshot>| snapshot.has_submodules;
    let submodules = model.read(cx).snapshot().is_some_and(has_submodules);
    let submodules = submodules.then(|| {
        let model = model.clone();
        let update = move |_: &mut Window, cx: &mut App| {
            model.update(cx, |model, cx| {
                model.perform(Operation::UpdateSubmodules, cx);
            });
        };
        Entry::call(
            REPOSITORY,
            IconName::FolderGit2,
            "Update submodules",
            update,
        )
    });
    commands.into_iter().chain(submodules).chain(app).collect()
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use nenrin_git::testing::TestRepository;

    use super::commands;
    use crate::ui::dialogs::testing::TestWindow;

    #[gpui_kit::test]
    fn a_repository_with_submodules_can_update_them(cx: &mut TestAppContext) {
        const COMMAND: &str = "Update submodules";
        let test = TestRepository::new();
        test.commit("Start");
        let mut window = TestWindow::new(test.repository(), cx);
        let has_command = |window: &mut TestWindow| {
            let model = window.model();
            let entries = window.update(|_, cx| commands(Some(&model), cx));
            entries.iter().any(|entry| entry.label == COMMAND)
        };
        assert!(!has_command(&mut window));

        let library = test.beside("library");
        let name = library.to_string_lossy().into_owned();
        test.git(&["init", "--quiet", &name]);
        let commit = ["commit", "--quiet", "--allow-empty", "--message", "One"];
        test.git_in(&library, &commit);
        test.git(&["submodule", "--quiet", "add", &name, "library"]);
        test.commit("Add the library");
        test.git(&["submodule", "--quiet", "deinit", "--force", "library"]);
        let has_library = || test.repository().root().join("library/.git").exists();
        assert!(!has_library());
        window.press("cmd-r");
        assert!(has_command(&mut window));
        window.press("cmd-k");
        window.insert(COMMAND);
        window.press("enter");
        assert!(has_library());
    }

    #[gpui_kit::test]
    fn a_held_key_selects_no_row(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        test.git(&["branch", "topic"]);
        let mut window = TestWindow::new(test.repository(), cx);
        window.press("cmd-b");
        window.insert("topic");
        window.repeat("enter");
        assert_eq!(test.git(&["branch", "--show-current"]).trim(), "main");
        window.press("enter");
        assert_eq!(test.git(&["branch", "--show-current"]).trim(), "topic");
    }
}
