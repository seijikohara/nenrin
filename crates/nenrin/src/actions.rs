//! Commands, key bindings, and menus.

use gpui_kit::{
    Action, App, ClickEvent, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType, Window, actions,
    component::input,
};

use crate::ui::held_keys;

/// The key context of the main window.
pub const WINDOW_CONTEXT: &str = "Nenrin";
/// The key context of a list with rows that the user can select.
pub const LIST_CONTEXT: &str = "NenrinList";
/// The key context of the editor for the result of a conflict.
pub const EDITOR_CONTEXT: &str = "NenrinEditor";

/// The website of the project.
pub const WEBSITE: &str = env!("CARGO_PKG_REPOSITORY");

actions!(
    nenrin,
    [
        /// Shows the version of the app.
        About,
        /// Shows the settings.
        ShowSettings,
        /// Closes the app.
        Quit,
        /// Hides the window.
        Hide,
        /// Hides the windows of all other apps.
        HideOthers,
        /// Shows the windows of all apps.
        ShowAll,
        /// Opens the website of the project.
        OpenWebsite,
        /// Selects a repository from the list.
        SwitchRepository,
        /// Opens a folder.
        OpenRepository,
        /// Copies a repository from a server.
        CloneRepository,
        /// Creates a repository in a folder.
        CreateRepository,
        /// Opens the folder of the repository in the terminal.
        OpenInTerminal,
        /// Opens the folder of the repository in the editor.
        OpenInEditor,
        /// Shows the folder of the repository in the Finder.
        ShowInFinder,
        /// Opens the page of the repository on its server.
        OpenOnServer,
        /// Closes the window.
        CloseWindow,
        /// Moves the window to the Dock.
        Minimize,
        /// Resizes the window to fit the screen.
        Zoom,
        /// Moves the keyboard focus to the search field of the page.
        Find,
        /// Shows the page with the changed files.
        ShowChanges,
        /// Shows the page with the commits.
        ShowHistory,
        /// Shows the page with the worktrees.
        ShowWorktrees,
        /// Shows the page with the stashes.
        ShowStashes,
        /// Shows the page with the operations.
        ShowUndoHistory,
        /// Shows or hides the sidebar.
        ToggleSidebar,
        /// Shows the versions of a file in one column or side by side.
        ToggleDiffLayout,
        /// Continues long lines in the next row, or not.
        ToggleLineWrap,
        /// Leaves out changes of spaces, or not.
        ToggleSpaces,
        /// Makes the text larger.
        LargerText,
        /// Makes the text smaller.
        SmallerText,
        /// Selects the original size of the text.
        ResetTextSize,
        /// Reads the repository again.
        Refresh,
        /// Shows all commands.
        ShowCommands,
        /// Shows the branches to switch to.
        SwitchBranch,
        /// Reverses the last operation.
        UndoOperation,
        /// Repeats the last reversed operation.
        RedoOperation,
        /// Creates a commit from the staged changes.
        Commit,
        /// Adds all changes to the next commit.
        StageAll,
        /// Removes all changes from the next commit.
        UnstageAll,
        /// Reads the new commits from the remotes.
        Fetch,
        /// Reads the new commits, and adds them to the branch.
        Pull,
        /// Sends the commits of the branch to its remote.
        Push,
        /// Shows the remotes.
        ManageRemotes,
        /// Creates a branch.
        CreateBranch,
        /// Combines another branch with the current branch.
        Merge,
        /// Moves the commits of the branch on top of another branch.
        Rebase,
        /// Saves the changes for later.
        SaveStash,
        /// Creates a tag.
        CreateTag,
        /// Creates a worktree.
        AddWorktree,
        /// Moves the selection to the next row.
        SelectNext,
        /// Moves the selection to the previous row.
        SelectPrevious,
        /// Extends the selection to the next row.
        ExtendNext,
        /// Extends the selection to the previous row.
        ExtendPrevious,
        /// Moves the selection to the first row.
        SelectFirst,
        /// Moves the selection to the last row.
        SelectLast,
        /// Selects all rows.
        SelectAllRows,
        /// Performs the main command of the selected row.
        Confirm,
        /// Performs the second command of the selected row.
        Toggle,
        /// Removes the selected row.
        Remove,
        /// Copies the main value of the selected row.
        CopyRow,
        /// Writes the result of a conflict to its file.
        SaveResult,
    ]
);

/// Registers the commands that work without a window, the keys, and the menus.
pub fn init(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &OpenWebsite, cx| cx.open_url(WEBSITE));

    let window = Some(WINDOW_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-,", ShowSettings, window),
        KeyBinding::new("cmd-o", SwitchRepository, window),
        KeyBinding::new("shift-cmd-o", OpenRepository, window),
        KeyBinding::new("alt-cmd-t", OpenInTerminal, window),
        KeyBinding::new("alt-cmd-e", OpenInEditor, window),
        KeyBinding::new("alt-cmd-r", ShowInFinder, window),
        KeyBinding::new("cmd-w", CloseWindow, window),
        KeyBinding::new("cmd-m", Minimize, window),
        KeyBinding::new("cmd-f", Find, window),
        KeyBinding::new("cmd-1", ShowChanges, window),
        KeyBinding::new("cmd-2", ShowHistory, window),
        KeyBinding::new("cmd-3", ShowWorktrees, window),
        KeyBinding::new("cmd-4", ShowStashes, window),
        KeyBinding::new("cmd-5", ShowUndoHistory, window),
        KeyBinding::new("alt-cmd-s", ToggleSidebar, window),
        KeyBinding::new("alt-cmd-d", ToggleDiffLayout, window),
        KeyBinding::new("alt-cmd-w", ToggleLineWrap, window),
        KeyBinding::new("cmd-=", LargerText, window),
        // The key that types a plus sign needs Shift on most keyboards.
        KeyBinding::new("cmd-+", LargerText, window),
        KeyBinding::new("cmd--", SmallerText, window),
        KeyBinding::new("cmd-0", ResetTextSize, window),
        KeyBinding::new("cmd-r", Refresh, window),
        KeyBinding::new("cmd-k", ShowCommands, window),
        KeyBinding::new("cmd-b", SwitchBranch, window),
        KeyBinding::new("cmd-z", UndoOperation, window),
        KeyBinding::new("shift-cmd-z", RedoOperation, window),
        KeyBinding::new("cmd-enter", Commit, window),
        KeyBinding::new("shift-cmd-a", StageAll, window),
        KeyBinding::new("shift-cmd-u", UnstageAll, window),
        KeyBinding::new("shift-cmd-f", Fetch, window),
        KeyBinding::new("shift-cmd-l", Pull, window),
        KeyBinding::new("shift-cmd-p", Push, window),
        KeyBinding::new("shift-cmd-n", CreateBranch, window),
        KeyBinding::new("shift-cmd-m", Merge, window),
        KeyBinding::new("shift-cmd-s", SaveStash, window),
    ]);

    // A menu is an element of its row. The letters and the Space key belong to the menu.
    let list = format!("{LIST_CONTEXT} && !PopupMenu");
    let list = Some(list.as_str());
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, list),
        KeyBinding::new("up", SelectPrevious, list),
        KeyBinding::new("j", SelectNext, list),
        KeyBinding::new("k", SelectPrevious, list),
        KeyBinding::new("shift-down", ExtendNext, list),
        KeyBinding::new("shift-up", ExtendPrevious, list),
        KeyBinding::new("home", SelectFirst, list),
        KeyBinding::new("end", SelectLast, list),
        KeyBinding::new("cmd-up", SelectFirst, list),
        KeyBinding::new("cmd-down", SelectLast, list),
        KeyBinding::new("cmd-a", SelectAllRows, list),
        KeyBinding::new("enter", Confirm, list),
        KeyBinding::new("space", Toggle, list),
        KeyBinding::new("backspace", Remove, list),
        KeyBinding::new("delete", Remove, list),
        KeyBinding::new("cmd-c", CopyRow, list),
        KeyBinding::new("cmd-s", SaveResult, Some(EDITOR_CONTEXT)),
    ]);
    held_keys::init(cx);
    cx.set_menus(menus());
}

/// Returns a click handler that runs `action`. Buttons, menus, and keys
/// therefore share one implementation.
pub fn dispatch(
    action: impl Action + Clone,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx)
}

fn menus() -> Vec<Menu> {
    let menu = |name: &'static str, items: Vec<MenuItem>| Menu::new(name).items(items);
    vec![
        menu(
            "Nenrin",
            vec![
                MenuItem::action("About Nenrin", About),
                MenuItem::separator(),
                MenuItem::action("Settings…", ShowSettings),
                MenuItem::separator(),
                MenuItem::os_submenu("Services", SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action("Hide Nenrin", Hide),
                MenuItem::action("Hide Others", HideOthers),
                MenuItem::action("Show All", ShowAll),
                MenuItem::separator(),
                MenuItem::action("Quit Nenrin", Quit),
            ],
        ),
        menu(
            "File",
            vec![
                MenuItem::action("Switch Repository…", SwitchRepository),
                MenuItem::action("Open Repository…", OpenRepository),
                MenuItem::action("Clone Repository…", CloneRepository),
                MenuItem::action("Create Repository…", CreateRepository),
                MenuItem::separator(),
                MenuItem::action("Open in Terminal", OpenInTerminal),
                MenuItem::action("Open in Editor", OpenInEditor),
                MenuItem::action("Show in Finder", ShowInFinder),
                MenuItem::action("Open Website of the Repository", OpenOnServer),
                MenuItem::separator(),
                MenuItem::action("Close Window", CloseWindow),
            ],
        ),
        menu(
            "Edit",
            vec![
                MenuItem::os_action("Undo", input::Undo, OsAction::Undo),
                MenuItem::os_action("Redo", input::Redo, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action("Cut", input::Cut, OsAction::Cut),
                MenuItem::os_action("Copy", input::Copy, OsAction::Copy),
                MenuItem::os_action("Paste", input::Paste, OsAction::Paste),
                MenuItem::os_action("Select All", input::SelectAll, OsAction::SelectAll),
                MenuItem::separator(),
                MenuItem::action("Find", Find),
            ],
        ),
        menu(
            "View",
            vec![
                MenuItem::action("Changes", ShowChanges),
                MenuItem::action("History", ShowHistory),
                MenuItem::action("Worktrees", ShowWorktrees),
                MenuItem::action("Stashes", ShowStashes),
                MenuItem::action("Undo History", ShowUndoHistory),
                MenuItem::separator(),
                MenuItem::action("Show or Hide Sidebar", ToggleSidebar),
                MenuItem::action("Unified or Split Differences", ToggleDiffLayout),
                MenuItem::action("Wrap Lines", ToggleLineWrap),
                MenuItem::action("Ignore Spaces", ToggleSpaces),
                MenuItem::separator(),
                MenuItem::action("Larger Text", LargerText),
                MenuItem::action("Smaller Text", SmallerText),
                MenuItem::action("Original Text Size", ResetTextSize),
                MenuItem::separator(),
                MenuItem::action("Refresh", Refresh),
                MenuItem::action("All Commands…", ShowCommands),
            ],
        ),
        menu(
            "Repository",
            vec![
                MenuItem::action("Undo Operation", UndoOperation),
                MenuItem::action("Redo Operation", RedoOperation),
                MenuItem::separator(),
                MenuItem::action("Commit", Commit),
                MenuItem::action("Stage All", StageAll),
                MenuItem::action("Unstage All", UnstageAll),
                MenuItem::action("Stash Changes…", SaveStash),
                MenuItem::separator(),
                MenuItem::action("Fetch", Fetch),
                MenuItem::action("Pull", Pull),
                MenuItem::action("Push", Push),
                MenuItem::action("Remotes…", ManageRemotes),
            ],
        ),
        menu(
            "Branch",
            vec![
                MenuItem::action("Switch Branch…", SwitchBranch),
                MenuItem::action("New Branch…", CreateBranch),
                MenuItem::action("New Tag…", CreateTag),
                MenuItem::action("New Worktree…", AddWorktree),
                MenuItem::separator(),
                MenuItem::action("Merge…", Merge),
                MenuItem::action("Rebase…", Rebase),
            ],
        ),
        menu(
            "Window",
            vec![
                MenuItem::action("Minimize", Minimize),
                MenuItem::action("Zoom", Zoom),
            ],
        ),
        menu(
            "Help",
            vec![MenuItem::action("Nenrin on GitHub", OpenWebsite)],
        ),
    ]
}
