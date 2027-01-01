# Use Nenrin

The guide is for people who installed Nenrin and know the basic terms of Git, such as commit and branch.
For the installation, read the [README](../README.md#install).

- [Find your way in the window](#find-your-way-in-the-window)
- [Open a repository](#open-a-repository)
- [Undo an operation](#undo-an-operation)
- [See the Git commands](#see-the-git-commands)
- [Commit your changes](#commit-your-changes)
- [Get and send commits](#get-and-send-commits)
- [Read the history](#read-the-history)
- [Work with branches and tags](#work-with-branches-and-tags)
- [Resolve conflicts](#resolve-conflicts)
- [Use worktrees](#use-worktrees)
- [Save changes in a stash](#save-changes-in-a-stash)
- [Sign in to a server](#sign-in-to-a-server)
- [Change the settings](#change-the-settings)
- [What Nenrin stores](#what-nenrin-stores)
- [Solve a problem](#solve-a-problem)
- [Keyboard shortcuts](#keyboard-shortcuts)

## Find your way in the window

| Part of the window | Content |
| --- | --- |
| Bar at the top | The repository, the branch, the buttons for undo and redo, **Fetch**, **Pull**, **Push**, and **Commands** |
| Sidebar, upper part | The five pages: **Changes**, **History**, **Worktrees**, **Stashes**, and **Undo history** |
| Sidebar, lower part | The worktrees, branches, remotes, and tags of the repository |
| Bar at the bottom | The [Git command](#see-the-git-commands) of the latest operation |

- **All commands:** To find a command, press <kbd>⌘K</kbd> and enter a part of its name.
- **Commands for a row:** To open the menu of a row, right-click the row.
- **Long text:** If a text does not fit in a row, hold the pointer over the text to read the complete text.
- **Narrow window:** With a large text or in a narrow window, the button **Commands** shows only its icon.

### Start the app

- **One app:** Nenrin runs only once for each user. If you start Nenrin again, the window of the running app comes to the front.
- **Start with a folder:** If you start Nenrin again with a folder, the window of the running app opens the folder.
- **Folder without effect:** If you open a second copy of the app with a folder, or use `open -n`, the window comes to the front without the folder. Drop the folder on the window instead.
- **Position and size:** The window opens with the position and the size of the last use.
- **Position outside the displays:** If no display shows the title bar at the last position, the window opens in the middle of the main display.
- **Full-screen mode:** Nenrin keeps the position and the size that the window had before the full-screen mode.

### Quit the app

Nenrin has one window. If you close the window, the app quits.

If an operation runs when you quit, Nenrin does the following steps:

1. Nenrin stops the transfers.
2. Nenrin waits for the end of the other operations.
3. Nenrin quits.

The steps apply to every way to quit:

- **Logout:** A logout of macOS also stops. Log out again after Nenrin quits.
- **Failed operation:** If an operation fails while Nenrin waits, the window stays open and shows the reason.
- **Second quit:** If you quit again, the app does not wait. At the next start, you can [restore the state before the operation](#restore-the-state-after-a-forced-quit).
- **Unsaved text:** Nenrin does not quit if the app cannot save the message of the next commit or the edited result of a conflict. A message shows the reason. Copy the text, or quit again to discard the text.

## Open a repository

At the first start, the window shows the page **Open a repository**.

| Goal | Action |
| --- | --- |
| Open a repository on your Mac | Click **Open…** and select its folder, or drop the folder on the window. |
| Copy a repository from a server | Click **Clone…**, enter the address and the folder, and click **Clone**. |
| Create a repository | Click **Create…**, and select a folder. |
| Open a repository that you used before | Click its name below **Recent**. |
| Open a folder from a terminal | Run `open -a Nenrin <folder>`. |
| Switch to another repository or worktree | Press <kbd>⌘O</kbd>, or click the name of the repository at the top. |

- **Address in the clipboard:** If the clipboard contains the address of a repository, the dialog for a clone shows the address.
- **Existing repository:** If the selected folder is already a repository, **Create…** opens the repository.
- **Next start:** Nenrin opens the latest repository.

### Open the repository in another app

Use the commands of the menu **File**:

| Command | Result |
| --- | --- |
| **Open in Terminal** | Opens the folder in the terminal from the [settings](#change-the-settings) |
| **Open in Editor** | Opens the folder in the editor from the settings |
| **Show in Finder** | Shows the folder in the Finder |
| **Open Website of the Repository** | Opens the page on GitHub, GitLab, or Bitbucket |

### See the changes of other apps

- **Automatic refresh:** Nenrin notices changes that other apps make to the files and the repository. To read the changes immediately, press <kbd>⌘R</kbd>.
- **No automatic refresh:** If macOS does not report the changes of a folder, the bar at the bottom shows **No automatic refresh**. Press <kbd>⌘R</kbd> after each change.
- **Protection:** An operation changes only what the window shows. For example, another app can switch the branch a moment before you click **Commit** or **Merge**.
- **Refused operation:** If the repository differs from the window, the operation changes nothing, and Nenrin reads the repository again. Check the window, and repeat the operation.

## Undo an operation

| Goal | Action |
| --- | --- |
| Reverse the newest operation | Press <kbd>⌘Z</kbd>. |
| Repeat the operation that you reversed last | Press <kbd>⇧⌘Z</kbd>. |
| See all operations | Press <kbd>⌘5</kbd>. |

- **Text fields:** In a text field, both shortcuts change the text instead of the repository. The menu **Edit** works like the shortcuts.
- **Message field after a commit:** The commit empties the message field. Both shortcuts apply to the operations until you write again.
- **Always the operations:** **Undo Operation** in the menu **Repository** and the button in the bar at the top always apply to the operations.
- **No question:** An operation that you can undo starts without a question.
- **Button Undo:** After the operation, a message with the button **Undo** appears for 8 seconds. The message disappears if the window shows another repository or worktree, but the operation stays in the list of its repository.

### Use the list of operations

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/undo-dark.png">
  <img src="images/undo-light.png" alt="The page Undo history with four operations and their Git commands. The first operation has the label “Undone” and the button “Redo”. The second operation has the button “Undo”.">
</picture>

The page **Undo history** lists the operations with their Git commands. The newest operation is at the top.

| Button of a row | Result |
| --- | --- |
| **Undo** | Reverses the newest operation |
| **Undo until here** | Reverses the operation of the row and all newer operations. The command stops if another operation starts before the end. |
| **Redo** | Repeats the operation that you undid last |
| **Restore…** | Shows what changes, and returns to the state before an operation that [the app did not finish](#restore-the-state-after-a-forced-quit) |

> [!NOTE]
> If you start another operation, you cannot repeat the undone operations any more.

### What Nenrin can undo

| You can undo | You cannot undo |
| --- | --- |
| A discarded file, hunk, or line | **Fetch** and **Push** |
| A commit and an amended commit | A deleted or replaced branch on a server |
| A switch to a branch or a commit | A pushed tag |
| A created, renamed, or deleted branch | A changed upstream |
| A merge, a rebase, a cherry-pick, and a revert | An added, changed, or removed remote |
| A reset, also with **Hard** | A created or removed worktree |
| A pull | The steps **Continue**, **Skip**, and **Abort** |
| Edited commits | A selected version in a conflict |
| A saved, applied, or dropped stash | A clone, and a created repository |
| A created or deleted tag | Operations of other apps |
| [Patches from emails](#apply-patches-from-emails) that you completed in Nenrin | An [update of the submodules](#update-the-submodules) |

- **Stage and Unstage:** To reverse **Stage**, use **Unstage**. To reverse **Unstage**, use **Stage**. The list does not contain the two commands.
- **Interrupted merge or rebase:** If a merge or a rebase stops, Nenrin adds the merge or the rebase to the list when you complete it with **Continue**. You can then undo the whole merge or rebase as one operation.
- **Merge or rebase of another app:** The list does not contain a merge or a rebase that another app started, also if you complete the operation in Nenrin.

### How an undo works

- **Record:** Nenrin records the state of the branches and the files before and after each operation.
- **Undo:** An undo restores only the parts that the operation changed. Your later work in other files and branches stays.
- **Untracked files:** An undo keeps the files that Git did not track before the operation, also if you stage or commit the files later. The files in a folder that was a submodule with content before the operation also stay.
- **Stashes:** The undo of **Stash changes** deletes the stash only if exactly one stash contains the recorded changes. Otherwise, the changes return to the files, and the stash stays in the list. A new stash also stays if you or another app saved a file during the operation, because only the stash contains the earlier version.
- **Earlier versions:** An operation of an earlier version of Nenrin has no list of the untracked files. The undo keeps the files that the operation added, and Git does not track the files afterwards.

Nenrin does not undo an operation in the following situations:

| Message | Solution |
| --- | --- |
| **… changed after the operation, so this step would remove later work** | You or another app changed the same branch or file. Commit or save the later work. Older operations also stay blocked. |
| **… is the newest operation now. Nothing changed …** | Another operation started after the window read the list. The window shows the current list. Repeat the command if you want to reverse the newest operation. |
| **The branch … changed after Nenrin read it. Nothing changed …** | Another app created or removed a commit. Check the commits, and repeat the command. |
| **The merge is not complete. Continue or abort it first** | Complete or abort the operation on the page **Changes**. The message also exists for the other kinds of operations. |
| **… is checked out in …** | Another worktree uses the branch, also during a rebase or a bisect. Switch to another branch in the other worktree, or complete the rebase or the bisect. |
| **The branch … is checked out. Switch to another branch first** | The step would create, move, or delete the current branch without a change of the files. Switch to another branch, and repeat the command. |
| **The current commit is not the result of the operation, and Nenrin recorded no files. …** | The app stopped during a commit or a reset, and you then [checked out or created another commit](#restore-the-state-after-a-forced-quit). Find the previous commit with `git reflog`. |
| **Another app changes the stashes at the same time. No stash is lost. …** | Another app added stashes while Nenrin deleted a stash. Check the page **Stashes**, and repeat the command. |
| **… is a repository of its own. This step would change … in it** | The folder contains a submodule or another repository, and Nenrin changes no files in other repositories. Move the folder out of the repository, and repeat the command. |
| **The operation is more than 14 days old** | Restore the state with Git commands. `git reflog` lists the previous commits. |
| **Nenrin cannot read the result. Solve the following problem, and try again: …** | Git or the disk reported a problem. Solve the problem in the last sentence of the message, and repeat the command. |
| **Git has deleted a part of the previous state** | A cleanup of Git, such as `git gc`, removed the data. You cannot undo the operation. |
| **Git LFS cannot read the content of …, so nothing changed …** | Install `git-lfs` if the program is missing. Check your connection to the server, and try again. If `git lfs prune` deleted content that no commit contains, you cannot undo the operation. |
| **there is nothing to undo** | The list contains no operation to undo or to repeat. |

An undo does not restore the following parts:

- The content of submodules
- The reflog
- The extended attributes, modification times, and permissions of files, except the permission to run a file
- The mark of `git add --intent-to-add`
- Mixed line endings in a file if Git converts line endings
- Changes that you discard or reset during an interrupted merge, rebase, cherry-pick, or revert. Nenrin asks first.
- Changes that you save in an editor while Nenrin still changes the same file
- Changes that you save in an editor while Nenrin applies a stash, if the stash or a later commit renames a file

### Restore the state after a forced quit

If you force the app to quit during an operation, the operation can be half done.
When you open the repository again, a message with the button **Restore…** appears, and the page **Undo history** shows the operation with the label **Unfinished**.

1. If Git waits for you, complete the operation with **Continue**, **Skip**, or **Abort** on the page **Changes**.
2. Click **Restore…** in the message or on the page **Undo history**.
3. Read the list of the changes.
4. Click **Restore**.

The dialog lists everything that the restore changes:

- **Branches and tags:** The current commit and the previous commit of each name. If commits leave a branch, the dialog also shows their number and the descriptions of the latest five commits.
- **Deleted files:** The files that the restore deletes from the disk.
- **Changed files:** The files that get their previous content, and the files that return.
- **Staged versions:** The files that stay the same on the disk, but whose staged version changes.
- **Stashes:** The number of the stashes that return. The restore deletes no stash.

For each of the three groups of files, the dialog shows the number and the first ten paths.

> [!CAUTION]
> The list can contain commits and changes that you made after the forced quit, because Nenrin records the state at the next start. Press <kbd>⇧⌘Z</kbd> before the next operation to get them back.

- **Return:** To return to the state before the restore, press <kbd>⇧⌘Z</kbd>. The command works until you start the next operation, because each operation removes the undone ones from the list.
- **Kept state:** If you keep the state, the operation stays in the list.
- **Commit or reset:** Nenrin records no files for a commit and for a reset without **Hard**. If you check out or create another commit after the forced quit, no restore is possible, and the page **Undo history** shows the reason.
- **Hook of a commit:** If a hook of Git changed the staged files during the commit, no restore of the commit is possible.
- **Kept work:** The restore keeps the branches, tags, and stashes that you created after the forced quit, and all files that the list does not contain.
- **Work after the start:** If you change the same branch or the same file after you opened the repository again, the restore changes nothing. The dialog [shows the reason](#how-an-undo-works).
- **Question:** Every undo of the operation shows the dialog. **Undo until here** does not include the operation.
- **Git continues:** Git can still run after the forced quit. Nenrin starts no operation in the repository until Git ends.

## See the Git commands

The bar at the bottom of the window shows the Git command of the latest operation:

| Goal | Action |
| --- | --- |
| Copy the command | Click **Copy the command**. |
| See all operations with their commands | Click the command. |
| Cancel a running operation | Click **[Stop the operation](#stop-an-operation)**. |

- **Several commands:** If the operation ran several commands, the bar shows the number of the other commands, such as **(+2 more)**.
- **Many files:** A command with many files shows at most 20 paths, followed by `…`.
- **No command:** Some operations change files without a Git command. The page **Undo history** then shows **Nenrin changed the repository without a command**.
- **Commands before the start:** A dialog shows the commands before you confirm. The rule applies to dialogs with options and to operations without undo.
- **Confirmation:** Press <kbd>Return</kbd> to confirm. If the operation can remove data for ever, you must click the button instead.

### Stop an operation

Git can finish a part of an operation before you stop the operation. A message then shows where your uncommitted changes are:

- In the working tree.
- In the stash **autostash**. Git puts the changes aside during a rebase. The page **Stashes** shows the stash.

| Goal | Action |
| --- | --- |
| Return to the state before a stopped operation | Click **Undo** in the message. The undo also puts the uncommitted changes back. |
| Reverse the finished part of a failed operation | Press <kbd>⌘Z</kbd>. |

An operation can fail halfway, for example because the filter of Git LFS is missing.

> [!CAUTION]
> The undo of a finished part also reverses the changes that you saved in an editor during the operation. Press <kbd>⇧⌘Z</kbd> to get the changes back.

If you stop **Continue**, **Skip**, or **Abort**, the result depends on the step:

| Effect of the stopped step | Result |
| --- | --- |
| The step changed nothing. | The merge or the rebase stays in progress. |
| The step changed a part of the repository. | Nenrin ends the whole merge or rebase, and you can undo the merge or the rebase as one operation. |

## Commit your changes

The page **Changes** (<kbd>⌘1</kbd>) lists the changed files in the following sections:

| Section | Content |
| --- | --- |
| **Conflicts** | Files that two branches changed at the same place. [Resolve the conflicts](#resolve-conflicts) first. |
| **Staged** | Changes for the next commit |
| **Changes** | All other changes |

To find a file, press <kbd>⌘F</kbd> and enter a part of its path.

A letter shows how each file changed:

| Letter | Meaning |
| --- | --- |
| `A` | Added |
| `M` | Modified |
| `D` | Deleted |
| `R` | Renamed |
| `C` | Copied |
| `T` | Type changed, such as from a file to a link |
| `U` | Untracked: Git does not know the file yet |
| `!` | The file has conflicts |

### Select the changes

| Goal | Action |
| --- | --- |
| Stage or unstage a file | Select the file, and press <kbd>Space</kbd>. |
| Stage or unstage all files | Click **Stage all** or **Unstage all**. With a filter, the buttons are **Stage shown** and **Unstage shown**. |
| Stage a block of changes | Click **Stage hunk** above the block. |
| Stage single lines | Select the lines in the difference, and click **Stage lines**. |
| Discard the changes of a file | Select the file, and press <kbd>Delete</kbd>, or click **Discard**. |
| Discard a block or single lines | Click **Discard hunk**, or select the lines and click **Discard lines**. |
| Open the menu of a file | Right-click the file. The menu contains **Open**, **Show in Finder**, **Copy path**, **Show file history**, and **Blame**. |

- **No question:** **Discard** starts without a question, because you can undo the command.
- **Interrupted merge or rebase:** You cannot undo **Discard** during an interrupted merge or rebase, so Nenrin asks first.
- **Staged changes:** Unstage a staged change before you discard the change.
- **Next file:** After you stage or unstage a file, Nenrin selects the next file of the same section.

### Read the difference

| Button above the difference | Result |
| --- | --- |
| **Previous change**, **Next change** | Moves to another change in the file |
| **Show both versions side by side** | Switches between one column and two columns |
| **Wrap long lines** | Breaks lines that are wider than the window |
| **Hide changes of spaces** | Hides changes that contain only spaces. You then cannot stage or discard single lines. |

Nenrin does not show the lines of some files:

| Message | Meaning |
| --- | --- |
| **This is not a text file** | The file is an image or another binary file. You can stage the whole file. |
| **The change is very large** | The change has more than 20,000 lines or 8 MiB. Open the file in an editor. |
| **The submodule has another commit** | Nenrin shows the previous and the current commit of the submodule. |
| **The file is in Git LFS** | Git contains only a pointer to the content, so Nenrin shows the sizes of both versions. You can stage or discard the whole file. |
| **The content is the same** | Only the path changed. |
| **The text is the same** | Only the permissions or the spaces changed. |
| **The file is empty** | The added file has no content. |

### Write the commit

1. Enter the message in the field **Describe the change**.
2. Press <kbd>⌘↩</kbd>, or click the button below the field.

The button names the branch, such as **Commit to main**. Other labels show another effect of the button:

| Button | Meaning |
| --- | --- |
| **Stage all and commit** | Nothing is staged, so the commit contains all changes. |
| **Amend the latest commit** | You selected **Amend**. The commit replaces the latest commit. |
| **Commit without a branch** | No branch contains the commit. Create a branch to keep the commit. |

A note appears in the following situations:

- **Replaced commit:** With **Amend**, the note tells you if the server already has the latest commit. The next push must then replace the commit on the server.
- **Long first line:** The first line of the message has more than 72 characters.

Nenrin keeps your messages:

- **Refused commit:** If a hook refuses the commit, the message stays in the field. To read the reason, click **Show details**.
- **Incomplete message:** Nenrin keeps an incomplete message for each worktree, also after you quit the app.
- **Scope of Amend:** **Amend** changes only the commit that was the latest commit when you selected the option. If another commit becomes the latest commit, Nenrin clears **Amend** and shows your previous text again.
- **Changed message:** Nenrin keeps a changed message together with its commit. The message returns if you select **Amend** for the same commit again.

If you have no changes, the page shows the next step, such as **Publish the branch** or **Push 2 commits**.

## Get and send commits

| Button at the top | Result |
| --- | --- |
| **Fetch** | Reads the new commits of all remotes, and removes the names of deleted remote branches |
| **Pull** | Adds the new commits of the remote branch to your branch. The number shows how many commits wait. |
| **Push** | Sends your commits to the remote branch. The number shows how many commits wait. |

- **No automatic fetch:** Nenrin does not fetch by itself. Click **Fetch** to update the numbers.
- **First push:** The first push of a branch creates the branch on the remote.
- **Several remotes:** If the repository has several remotes, a dialog asks for the remote and the name of the branch.

### Combine your commits with other commits

If both branches have new commits, **Pull** and **Push** cannot continue.
A dialog then lists the commits that only the remote branch has, and offers the following choices:

| Choice | Result |
| --- | --- |
| **Pull with rebase** | Moves your commits after the new commits of the remote |
| **Pull with merge** | Combines both branches with a merge commit |
| **Replace the remote branch** | Removes the listed commits from the server for everyone. The choice is available only after a push. |

After a rebase or a merge, click **Push** again.

> [!CAUTION]
> Nenrin cannot undo **Replace the remote branch**. Use the choice only if you rewrote your own commits, for example with **Amend**.

- **Protection of other commits:** The option `--force-with-lease` of the command names the newest commit in the dialog. If the remote branch has another commit by then, the command changes nothing, and the dialog opens again with the new commits.
- **Another behavior:** You can select another behavior for **Pull** in the [settings](#change-the-settings).

### Update the submodules

A pull or a switch to another branch can change the commits that your submodules need.
To check out the commits, press <kbd>⌘K</kbd> and select **Update submodules**.

- **Condition:** The list contains the command only if the repository has the file `.gitmodules`.
- **No undo:** You cannot undo the command.

The setting `submodule.recurse=true` of Git has the following effects:

- **Files of submodules:** The setting has no effect on the files. A switch, a reset, and an abort keep the files, because an undo could not restore them.
- **Fetch and Push:** Git includes the submodules. A push sends the commits of a submodule that the server does not have.

### Change the remotes

1. Click **Manage remotes** next to **Remotes** in the sidebar.
2. Click **Add remote…**, **Change the address**, or **Remove**.
3. Click **Done**.

- **Branches of an added remote:** Nenrin does not fetch after you add a remote. Click **Fetch** to see the branches.
- **No undo:** You cannot undo the changes of remotes.

## Read the history

The page **History** (<kbd>⌘2</kbd>) shows the commits as a graph. The newest commit is at the top.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/history-dark.png">
  <img src="images/history-light.png" alt="The page History with the graph of all branches. The right side shows the author, the ID, the parent, and the changed file of the selected commit, and the difference of the file.">
</picture>

| Goal | Action |
| --- | --- |
| See the message, the author, the parents, and the changed files of a commit | Select the commit. |
| See the difference between two commits | Select the two commits. |
| See a file in the full width | Press <kbd>Return</kbd>. |
| Go back from the full width | Press <kbd>Esc</kbd>. |
| Select which commits the graph shows | Click the button at the top left, and select **All branches**, **Current branch**, or **Select a branch or a tag…**. |
| See the other lines of a wide graph | Swipe to the left or to the right, or drag the scroll bar below the graph. |

- **Labels:** Labels show the branches and the tags at a commit.
- **Your changes:** If you have changes, the first row shows **Uncommitted changes**.
- **Width of the graph:** The graph takes up to 30% of the width of the list. The graph moves by itself to the circle of the commit that you select.

### Search the commits

1. Press <kbd>⌘F</kbd>.
2. Click the magnifying glass to select what the search compares:

   | Selection | The search finds |
   | --- | --- |
   | **Message and author** | Commits with the text in the message or the author, or with the text at the start of the ID |
   | **File path** | Commits that changed the file. Enter the complete path from the folder of the repository. |
   | **Changed text** | Commits that added or removed the text. The search distinguishes upper case and lower case. |

3. Enter the text. The search starts after a short pause, or immediately with <kbd>Return</kbd>.

To stop a long search, click **Stop**. To see all commits again, press <kbd>Esc</kbd> in the search field.

### See who changed a line

1. Right-click a file, and select **Blame**.
2. Click a line to see the commit that changed the line last.
3. Click **Blame before this commit** to see the file before the commit.

To go back to the previous version, press <kbd>Esc</kbd>.
The menu item **Show file history** lists all commits that changed the file, also under its earlier names.

### Work with a commit

Right-click a commit to see the following commands:

| Command | Result |
| --- | --- |
| **Copy ID**, **Copy message** | Copies the text to the clipboard |
| **Open on GitHub** | Opens the commit in the browser. The name of the service depends on the remote. |
| **New branch here…**, **New tag here…**, **New worktree here…** | Creates a branch, a tag, or a worktree at the commit |
| **Switch to this commit** | Checks out the commit without a branch |
| **Cherry-pick** | Applies the changes of the commit to the current branch |
| **Revert** | Creates a commit that reverses the changes |
| **Reset main to here…** | Moves the current branch to the commit. The command contains the name of your branch. |
| **Edit the commits after this one…** | Changes, combines, reorders, or removes the newer commits |
| **Edit all commits of main…** | Changes the commits of the current branch, including the first commit. Only the first commit of a repository has the command. |

With several selected commits, the menu contains **Copy IDs** and the commands to cherry-pick or revert all selected commits.

### Reset a branch

1. Right-click a commit, and select **Reset main to here…**.
2. Select a mode:

   | Mode | Files | Changes of the removed commits |
   | --- | --- | --- |
   | **Soft** | Stay | Staged |
   | **Mixed** | Stay | Not staged |
   | **Hard** | Change to the state of the commit | Removed, together with your uncommitted changes of tracked files |

3. Click **Reset**.

> [!CAUTION]
> You can undo a reset, except during an interrupted merge or rebase. The dialog then tells you that no undo is possible.

### Edit several commits

1. Open the dialog, which shows the oldest commit at the top:

   | Goal | Action |
   | --- | --- |
   | Change some commits | Right-click the commit before the first commit that you want to change, and select **Edit the commits after this one…**. |
   | Change all commits, including the first commit of the repository | Right-click the first commit, and select **Edit all commits of main…**. |

2. Select what happens with each commit:

   | Choice | Key | Result |
   | --- | --- | --- |
   | **Keep** | <kbd>P</kbd> | The commit stays as it is. |
   | **Edit message** | <kbd>R</kbd> | The commit gets another message. |
   | **Squash** | <kbd>S</kbd> | The commit above receives the changes and both messages. |
   | **Fixup** | <kbd>F</kbd> | The commit above receives the changes and keeps its message. |
   | **Drop** | <kbd>D</kbd> or <kbd>Delete</kbd> | The commit and its changes disappear. |
   | **Stop here** | <kbd>E</kbd> | The rebase stops after the commit, so you can change the commit. |

3. To change the order, drag a commit, or press <kbd>⌥↑</kbd> or <kbd>⌥↓</kbd>.
4. Click **Rebase**.

If you used **Stop here**, complete the rebase:

1. Change the files.
2. Commit the files with **Amend**.
3. Click **Continue** on the page **Changes**.

The following rules apply:

- **Changed branch:** If the branch changes while the dialog is open, **Rebase** changes nothing. An example is a commit in a terminal. The dialog then opens again with your selections and with the new commits.
- **Early failure:** The dialog also opens again if the rebase fails before the rebase changes something, for example because another Git command runs.
- **Another repository:** If the window shows another repository by then, the dialog opens after you return.
- **Merge commits:** The command removes merge commits, so all commits are then in one line. The dialog tells you the number of the removed merge commits.
- **Hook:** Git does not run the hook `commit-msg` for a message that you change in the dialog.

## Work with branches and tags

The sidebar lists the branches, the remote branches, and the tags.

| Goal | Action |
| --- | --- |
| See the commit of a branch or a tag in the history | Click the name. |
| Switch to a branch or a tag | Double-click the name. |
| Switch to a branch by its name | Press <kbd>⌘B</kbd>, enter a part of the name, and press <kbd>Return</kbd>. |
| Create a branch | Press <kbd>⇧⌘N</kbd>, enter the name and the start of the branch, and click **Create branch**. |

If another worktree uses the branch, Nenrin opens the other worktree.

| Mark in the sidebar | Meaning |
| --- | --- |
| `↑2` | Your branch has 2 commits that the remote branch does not have. |
| `↓3` | The remote branch has 3 commits that your branch does not have. |
| `gone` | The remote branch does not exist any more. |

### Use the menu of a branch

Right-click a branch to see the following commands:

| Command | Result |
| --- | --- |
| **Switch to this branch** | Checks out the branch |
| **New worktree…** | Creates a [worktree](#use-worktrees) for the branch |
| **Show only its commits** | Shows the history of the branch |
| **New branch here…** | Creates a branch at the same commit |
| **Merge into main…** | Merges the branch into the current branch |
| **Rebase main onto this…** | Moves the commits of the current branch after the selected branch |
| **Rename…** | Changes the local name. The branch on the remote keeps its name. |
| **Set upstream…** | Selects the remote branch for **Pull** and **Push** |
| **Push** | Sends the commits of the branch |
| **Compare on GitHub**, **Create a pull request** | Opens the page in the browser |
| **Copy name** | Copies the name |
| **Delete** | Deletes the branch without a question, because you can undo the command |

> [!CAUTION]
> **Delete…** on a remote branch deletes the branch on the server. Nenrin asks first, because Nenrin cannot undo the command.

### Merge a branch

1. Press <kbd>⇧⌘M</kbd>, or select **Merge into main…** in the menu of a branch.
2. Select the branch.
3. Select a result:

   | Result | Meaning |
   | --- | --- |
   | **Automatic** | Creates a merge commit only if both branches have new commits |
   | **Always create a merge commit** | Keeps the branch visible in the history |
   | **Fast-forward only** | Moves the branch forward, and never creates a commit |
   | **Squash** | Stages all changes together. You write one commit for the changes. |

4. Click **Merge**.

### Rebase the current branch

1. Press <kbd>⌘K</kbd>, and select **Rebase…**. Nenrin proposes the default branch.
2. Click **Rebase**.

Uncommitted changes stay, because Nenrin uses the option `--autostash`.

### Create a tag

1. Press <kbd>⌘K</kbd>, and select **New Tag…**.
2. Enter the name. With a message, the tag also records its author and its date.
3. Click **Create tag**.

A push does not send tags. To send a tag, right-click the tag in the sidebar, and select **Push to origin**.

## Resolve conflicts

If both sides changed the same lines, a merge, a rebase, a cherry-pick, a revert, or a stash can stop.
Nenrin then shows the page **Changes**.

A bar at the top describes the operation, such as **Merging feat/login into main**.

1. Select a file below **Conflicts**.
2. Select a version for each conflict in the file.
3. Click **Mark as resolved**. Nenrin writes the file and stages the file.
4. Repeat the steps for each file.
5. Click **Continue**.

Other ways to resolve a file:

| Goal | Action |
| --- | --- |
| Use one version for the whole file | Click **Use the version of …** with the name of the branch or commit. |
| Write another text in Nenrin | [Edit the result](#edit-the-result-of-a-conflict). |
| Write another text in another app | Click **Open in editor**, save the file in the other app, and click **Mark as resolved**. |
| Resolve a file in Git LFS | Compare the sizes of both versions, and select one version for the whole file. |

> [!CAUTION]
> **Use the version of …** replaces your changes in the file, and you cannot undo the command. Nenrin asks first.

- **Your selections:** Your selections stay while the page shows another file. Select the versions again after another app changed the file, or after the window showed another repository or worktree.
- **Long lines:** Long lines wrap in the view of a conflict, so that the buttons stay visible.
- **Large text:** In a narrow window with a large text, scroll the conflicts to the side to reach all buttons.
- **Long names:** Nenrin shortens long names of branches. The tooltip of **Use the version of …** shows the full name.

### Edit the result of a conflict

1. Click **Edit result**. The editor contains your selected versions. The other conflicts keep their conflict markers.
2. Change the text, and remove the conflict markers. The line below the editor names the lines with markers.
3. Press <kbd>⌘S</kbd>, or click **Save**. If the text still has conflict markers, Nenrin asks first.
4. Click **Mark as resolved**.

Nenrin protects your text and the file:

- **File format:** Nenrin keeps the line endings, the byte order mark, and the end of the file.
- **Unsaved text:** Your text stays while the window shows another file, page, or repository, and after you quit.
- **Abort:** **Abort** asks first, and then discards your text.
- **Conflicts that end without your text:** **Skip**, **Use the version of …**, or another app can end the conflict before you save. Nenrin then keeps your text and shows a bar at the top. Click **Copy the text** to use the text, or **Discard** to remove the text.
- **Changes of other apps:** If another app changed the file after you started to edit, Nenrin asks before a save replaces the file.
- **Full disk:** If Nenrin cannot write the whole file, Nenrin restores the old content and shows the reason.
- **Failed restore:** If Nenrin also cannot restore the old content, a message tells you, and Nenrin still has your text. Free some space, and save again.

**Edit result** is not available for the following files:

- Files that are not UTF-8 text
- Files in Git LFS
- Files that one side deleted
- Links and submodules
- Files over 1 MiB
- Files with more than one carriage return at the end of a line

### Continue or end the operation

| Button in the bar at the top | Result |
| --- | --- |
| **Continue** | Completes the operation, or goes to the next commit |
| **Skip** | Leaves out the current commit of a rebase or a cherry-pick, or the current patch |
| **Abort** | Returns to the state before the operation |
| **End the search** | Ends a search with `git bisect`. To continue the search, use `git bisect` in a terminal. |

> [!CAUTION]
> Nenrin asks before both commands:
>
> - **Skip** discards the conflicts that you resolved for the commit or the patch.
> - **Abort** discards all resolved conflicts and your unsaved texts.

### Continue after a stop without a conflict

Git can also refuse a commit, for example because the commit adds a file that you have as an untracked file.

The bar then shows the reason. After a restart of Nenrin, the bar shows only that Git did not apply the commit.

| Operation | Next step |
| --- | --- |
| Rebase | Remove the cause, and click **Continue**. Git tries the commit again. **Skip** also tries the commit again. |
| Cherry-pick of several commits | **Continue** and **Skip** leave the commit out. To include the commit, click **Abort**, remove the cause, and start again. |
| Revert of several commits | **Continue** leaves the commit out. To include the commit, click **Abort**, remove the cause, and start again. |

A commit can also have no changes, for example after you selected the current version of each file.
Stage other changes, or click the button that the bar names:

| Operation | Button | Result |
| --- | --- | --- |
| Rebase | **Continue** | Leaves the commit out |
| Cherry-pick | **Skip** | Leaves the commit out |
| Revert | **Abort** | Ends the whole operation |

### Apply patches from emails

Another app can start `git am` to apply patches from emails. If Git stops, the bar shows the current patch, such as **patch 1 of 3**.

- **Skip:** Nenrin leaves out the current patch.
- **Refused patch:** Git can refuse a patch without a conflict. Change the files, stage the files, and click **Continue**.
- **Undo:** After you complete the operation with **Continue** or **Skip**, the list of operations contains the operation as **Apply patches**. An undo removes all patches.

> [!CAUTION]
> Another command, such as `git reset`, can change the start that Git recorded. The bar then shows a message, and the change has two effects:
>
> - Nenrin adds no entry to the list, so you cannot undo the patches.
> - **Abort** can keep the applied patches.

## Use worktrees

A worktree is a second folder with the files of another branch. You can work on several branches at the same time.

The page **Worktrees** (<kbd>⌘3</kbd>) shows the state of each worktree:

| Text | Meaning |
| --- | --- |
| **In this window** | The other pages show the worktree. |
| **2 changed files** | The worktree has changes without a commit. |
| **1 conflict** | An operation waits for your decision. |
| **Rebase at step 2 of 5**, **Patch 1 of 3**, **Merge in progress** | An operation is not complete. |
| `↑2`, `↓3` | The branch and its remote branch have different commits. |
| **The remote branch is gone** | Somebody deleted the remote branch, for example after a merge. |
| **All changes are in origin/main** | The default branch contains the work of the worktree. |
| **No commits of its own** | The branch is new. |
| **Locked** | Git protects the worktree against removal. |
| **The folder is missing** | Another app deleted or moved the folder. |

| Goal | Action |
| --- | --- |
| Show a worktree in the window | Select the worktree and press <kbd>Return</kbd>, or double-click the worktree. |
| Open the folder in another app | Click a button of the row for the terminal, the editor, or the Finder. |
| Read the files of the other worktrees immediately | Press <kbd>⌘R</kbd>. Nenrin also reads the files when you return to the page or to the app. |

### Create a worktree

1. Click **New worktree…**.
2. Select **New branch** and enter a name, or select **Existing branch** and choose a branch.
3. Check the folder. Nenrin proposes a folder beside your repository.
4. Click **Create worktree**.

### Remove a worktree

Select the worktree, and press <kbd>Delete</kbd>.

- **Branch:** The branch and its commits stay.
- **Ignored files:** Files that Git ignores disappear together with the folder.
- **Question:** If you can lose changes, commits, or ignored files, a dialog lists the losses first.

> [!CAUTION]
> You cannot undo the removal of a worktree or of its entry.

Nenrin does not remove the following worktrees:

| Message | Solution |
| --- | --- |
| **The main worktree contains the repository.** | Keep the folder. The folder contains the data of all worktrees. |
| **The window shows this worktree. Open another one first.** | Open another worktree, and try again. |
| **The worktree is locked. Run `git worktree unlock` in a terminal first.** | Run the command with the path of the worktree. |

### Remove the entry of a missing folder

If the folder of a worktree is missing, Git still keeps an entry for the worktree.

| Goal | Action |
| --- | --- |
| Remove one entry | Select the worktree, and press <kbd>Delete</kbd>. |
| Remove the entries of all missing folders | Click **Prune all…**. A dialog lists the folders first. |
| Remove the entry of a folder in which only the file `.git` is missing | Click **Prune all…**, because Git refuses to remove the single entry. |

> [!IMPORTANT]
> If the folder is on a disk that is not connected, keep the entry. Without the entry, Git does not work in the folder.
>
> Connect the disk, and open the worktree again.

### Remove the finished worktrees

Click **Remove 2 finished worktrees…**. The button appears if at least two worktrees are finished.

A worktree is finished if both conditions are true:

- The worktree has no changes and no interrupted operation.
- The default branch contains the own commits of the worktree.

After a fast-forward, the latest entry in the reflog of the branch decides:

| State | Latest entry in the reflog |
| --- | --- |
| Finished | A commit, a cherry-pick, a revert, a patch, or a rebase of commits |
| New | Another movement, such as a reset or a fast-forward to the default branch. A branch without a reflog also counts as new. |

## Save changes in a stash

A stash keeps your changes for later and gives you a clean folder.

1. Press <kbd>⇧⌘S</kbd>.
2. Enter a message, and select whether the stash contains the untracked files.
3. Click **Stash changes**.

The page **Stashes** (<kbd>⌘4</kbd>) lists the stashes with their files.

| Button | Result |
| --- | --- |
| **Apply** | Restores the changes and keeps the stash |
| **Apply and drop** | Restores the changes and deletes the stash |
| **Drop** | Deletes the stash. You can undo the command. |

The buttons always use the stash that you selected, also if another app adds a stash at the same time.

## Sign in to a server

Nenrin runs the Git of your Mac, so your existing configuration applies:

- **HTTPS:** Git uses your credential helper, such as the keychain of macOS or the GitHub CLI.
- **SSH:** Git uses your SSH configuration and your SSH agent.

If Git or SSH needs more information, Nenrin shows a dialog:

| Dialog | Action |
| --- | --- |
| **Git needs your user name** | Enter your name on the server, and click **Continue**. |
| **Git needs your password** | Enter the password, the access token, or the passphrase of the key, and click **Continue**. |
| **Do you trust this server?** | Compare the fingerprint with the fingerprint that the operator publishes. Click **Trust** only if both are the same. |

- **GitHub:** GitHub accepts an access token instead of your account password.
- **Storage:** Nenrin does not store your answer. A credential helper can store the answer.
- **Repeated questions:** Without a credential helper, Git asks again for each connection.
- **Questions of other programs:** Nenrin has no terminal for the questions of other programs, such as a signature that needs a passphrase. Use an SSH agent, or an app that shows the question in its own window.

## Change the settings

Press <kbd>⌘,</kbd> to open the settings. Each change applies immediately.

| Page | Setting | Default | Meaning |
| --- | --- | --- | --- |
| **General** | **Text size** | 16 | The size of all texts, from 12 to 22 |
| **General** | **Terminal** | The first app that Nenrin finds | The app for **Open in Terminal** |
| **General** | **Editor** | The first app that Nenrin finds | The app for **Open in Editor** |
| **Git** | **Pull** | **Fast-forward only** | The behavior of **Pull** if both branches have new commits |
| **Differences** | **Layout** | **Unified** | **Unified** shows one column. **Split** shows both versions side by side. |
| **Differences** | **Wrap lines** | Off | Breaks lines that are wider than the window |
| **Differences** | **Ignore changes of spaces** | Off | Hides changes that contain only spaces |

- **Search:** To find a setting, enter a part of its name. <kbd>Esc</kbd> clears the search.
- **End:** To close the settings, click the **×** button, or press <kbd>Esc</kbd> with an empty search.

The lists **Terminal** and **Editor** contain the supported apps that are on your Mac:

- **Terminal:** Ghostty, iTerm, Warp, WezTerm, kitty, Alacritty, and Terminal
- **Editor:** Zed, Visual Studio Code, Cursor, IntelliJ IDEA, RustRover, WebStorm, GoLand, PyCharm, Sublime Text, Nova, and Xcode

The setting **Pull** has three values:

| Value | Result if both branches have new commits |
| --- | --- |
| **Fast-forward only** | [A dialog](#combine-your-commits-with-other-commits) offers a rebase or a merge. |
| **Rebase** | Nenrin moves your commits after the new commits of the remote. |
| **Merge** | Nenrin creates a merge commit. |

The window uses the light or the dark appearance of macOS.

## What Nenrin stores

| Content | Location |
| --- | --- |
| The settings, the list of your last 100 repositories, and the position of the window | `~/Library/Preferences/io.github.seijikohara.nenrin.plist` |
| The messages that no commit contains yet | `~/Library/Application Support/Nenrin/drafts.json` |
| The results of conflicts that you did not save yet, and the texts that Nenrin kept after a conflict | `~/Library/Application Support/Nenrin/drafts.json` |
| The process ID of the running app. Nenrin locks the file, and therefore runs only once. | `~/Library/Application Support/Nenrin/lock` |
| The undo records of a repository | `.git/nenrin/journal.json` in the repository |
| The undo records of another worktree | `.git/worktrees/<name>/nenrin/journal.json` in the repository |
| The number of the Git process that runs an operation | The file `git-process` beside `journal.json` |
| The previous content of changed files, for the undo | The object database of Git in the folder `.git` |

Nenrin contains no telemetry. Nenrin connects to servers only through Git, when you clone, fetch, pull, or push.

### Find the content of an unreadable file

Nenrin keeps the content of a file that Nenrin cannot read:

| Unreadable content | Result |
| --- | --- |
| Settings | Nenrin starts with the default settings. The previous text stays in the same file under the key `settings.damaged`. |
| `drafts.json` | Nenrin starts without your texts, and renames the file to `drafts.damaged.json`. Later unreadable files get a number, such as `drafts.damaged-2.json`. |

### Delete the undo records

- **Limits:** Each worktree has its own list of operations. A list contains at most 100 operations, and you can undo each operation for 14 days.
- **Previous content:** Git deletes the previous content later, during its usual cleanup.

To delete the undo records:

1. Quit Nenrin.
2. Delete the folder `nenrin` that contains `journal.json`.

> [!WARNING]
> The object database can also contain files that Git ignores, if an operation replaced the files.
> If a replaced file contained a password, the password stays in the folder `.git` until the cleanup.
>
> A push does not send the objects.

## Solve a problem

If an operation fails, a message appears at the bottom right. Click **Show details** to see the command and the complete text of Git.

If the solution in the tables does not help, [report the problem](https://github.com/seijikohara/nenrin/issues) with the text of the message.

### Open and create repositories

| Problem or message | Solution |
| --- | --- |
| **Nenrin needs Git** | Run `xcode-select --install` in a terminal, or install Git with Homebrew. Then click **Search again**. The message contains the reason if your Git does not start or is older than version 2.38. |
| **Nenrin cannot open …** with the text **… is not in a Git repository** | Select a folder inside a repository. To create a repository in the folder, click **Create…**. |
| **Nenrin cannot open …** with another text | Git explains the reason, for example that the folder belongs to another user. Correct the problem in a terminal, and open the folder again. |
| **… is a bare repository** | A bare repository has no files to show. Create a worktree with `git worktree add`, and open the folder of the worktree. |
| macOS asks for access to a folder | Select **Allow**. To change your answer, open **System Settings** > **Privacy & Security** > **Files and Folders**. |
| **Nenrin cannot create a repository in …** | Read the reason below the message, and select another folder. |
| **Nenrin found no terminal**, **Nenrin found no editor** | Select another app in the [settings](#change-the-settings). |
| **This repository has no website** | The remote has no address of GitHub, GitLab, or Bitbucket. |

### Commit, pull, and push

| Problem or message | Solution |
| --- | --- |
| **Git needs your name for commits. Run these commands in a terminal.** | Copy the commands, replace the name and the email address, and run the commands. |
| **The remote branch has other commits** | [Select a rebase or a merge](#combine-your-commits-with-other-commits). |
| **Nenrin cannot read the remote branch. Try to push again later** | Check your connection to the server, and try again. A pull shows the same message with the word **pull**. |
| **There is no branch to push** | Switch to a branch, or create a branch. A branch without commits also has nothing to push. |
| **There are no new commits** | Your repository already has all commits of the remote. |
| **… The fetch is complete, but Nenrin added no commits to a branch …** | The branch or its upstream changed while the server sent the commits. Check the branch, and pull again. |
| **The repository needs Git LFS …** | Run `brew install git-lfs` in a terminal, and press <kbd>⌘R</kbd>. |

### Edit the history

| Problem or message | Solution |
| --- | --- |
| **There are no commits to edit** | Select an older commit. The command changes the commits after the selected commit. |
| **The commit is not in the current branch** | Switch to a branch that contains the commit. |
| **The branch needs at least one commit** | Keep one or more commits in the list. |
| **The repository contains only a part of the history** | Run `git fetch --unshallow` in a terminal. The first commit is then in the repository. |
| **The first commit has no previous commit to combine with** | Select **Keep** for the first commit in the list, or move the commit down. |

### Resolve, stash, and discard changes

| Problem or message | Solution |
| --- | --- |
| **Merge … needs a decision** | [Resolve the conflicts](#resolve-conflicts). The first word names the operation. |
| **The file has conflicts**, **… has a conflict. Resolve it first** | Select the versions, and click **Mark as resolved**. |
| **The file changed on the disk** | Another app changed the file. Select the versions again. |
| **Replace the changed file?** | Another app changed or deleted the file while you edited the result of its conflict. To keep the file on the disk, click **Cancel**, and then **Discard edits**. |
| **Nenrin cannot save your text** | Check the permissions of the folder `~/Library/Application Support/Nenrin` and the free space of the disk. Nenrin tries again after each change of the text. |
| **Resolve the conflicts first. Git cannot stash them** | [Resolve the conflicts](#resolve-conflicts), or click **Abort**. |
| **All changed files are untracked. Include them in the stash** | Select **Include untracked files**. |
| **The change is staged** | Unstage the change before you discard the change. |
| **… is a submodule. Discard the changes in the submodule itself** | Open the folder of the submodule as a repository. |
| **… is a repository of its own, so the undo could not restore it** | Delete the folder in the Finder if you do not need the folder. |
| **… is in the place of …. Move or delete it first** | Move the named file, and discard the change again. |

### Continue after a failed or interrupted operation

| Problem or message | Solution |
| --- | --- |
| An undo does not start | [See the reasons](#how-an-undo-works). |
| Nenrin does not open, and a dialog asks for a password | The app stopped during an operation, but Git still waits for the password. Answer or cancel the dialog, and open Nenrin again. |
| **… Nothing changed. Check …, and try again** | Another app or a second window changed the repository. The window shows the current state. Repeat the operation if you still need the operation. |
| **Nenrin cannot write …** | Check the permissions of the file and the free space of the disk. |
| **Git cannot …** | Read the reason below the message, and press <kbd>⌘R</kbd>. If the message stays, run `git status` in a terminal. |
| **Git still runs the operation. Wait until the process … ends** | The app stopped during the operation, but Git continues. Wait, and press <kbd>⌘R</kbd>. If the process does not end, stop the process in the app **Activity Monitor**. |
| **No operation can start after …. Nenrin cannot read the result. …** | The app stopped during an operation, and Nenrin cannot read a file or the repository. Solve the problem in the last sentence of the message, and repeat your command. |
| **Untracked working tree file … would be overwritten by merge**, or **The following untracked working tree files would be overwritten by reset** | The app and Git stopped while Git wrote the files. Move the files that the message names out of the repository, and click **Abort** again. |

## Keyboard shortcuts

### Commands

| Action | Shortcut |
| --- | --- |
| Show **Changes**, **History**, **Worktrees**, **Stashes**, or **Undo history** | <kbd>⌘1</kbd> to <kbd>⌘5</kbd> |
| Find a command | <kbd>⌘K</kbd> |
| Undo or repeat an operation | <kbd>⌘Z</kbd>, <kbd>⇧⌘Z</kbd> |
| Search on the pages **Changes** and **History** | <kbd>⌘F</kbd> |
| Read the repository again | <kbd>⌘R</kbd> |
| Switch to another repository, or open a repository | <kbd>⌘O</kbd>, <kbd>⇧⌘O</kbd> |
| Open the repository in the terminal, the editor, or the Finder | <kbd>⌥⌘T</kbd>, <kbd>⌥⌘E</kbd>, <kbd>⌥⌘R</kbd> |
| Commit | <kbd>⌘↩</kbd> |
| Stage or unstage all files | <kbd>⇧⌘A</kbd>, <kbd>⇧⌘U</kbd> |
| Stash the changes | <kbd>⇧⌘S</kbd> |
| Save the result of a conflict | <kbd>⌘S</kbd> |
| Fetch, pull, or push | <kbd>⇧⌘F</kbd>, <kbd>⇧⌘L</kbd>, <kbd>⇧⌘P</kbd> |
| Switch to another branch | <kbd>⌘B</kbd> |
| Create or merge a branch | <kbd>⇧⌘N</kbd>, <kbd>⇧⌘M</kbd> |
| Show one or two columns in the differences | <kbd>⌥⌘D</kbd> |
| Wrap long lines | <kbd>⌥⌘W</kbd> |
| Show or hide the sidebar | <kbd>⌥⌘S</kbd> |
| Use a larger text, a smaller text, or the original size | <kbd>⌘+</kbd>, <kbd>⌘−</kbd>, <kbd>⌘0</kbd> |
| Open the settings | <kbd>⌘,</kbd> |
| Close the window and quit | <kbd>⌘W</kbd> or <kbd>⌘Q</kbd> |
| Minimize the window | <kbd>⌘M</kbd> |
| Hide Nenrin, or hide the other apps | <kbd>⌘H</kbd>, <kbd>⌥⌘H</kbd> |

### Lists and dialogs

| Action | Shortcut |
| --- | --- |
| Select the next or the previous row | <kbd>↓</kbd> or <kbd>J</kbd>, <kbd>↑</kbd> or <kbd>K</kbd> |
| Select the first or the last row | <kbd>Home</kbd> or <kbd>⌘↑</kbd>, <kbd>End</kbd> or <kbd>⌘↓</kbd> |
| Select more files or commits | <kbd>⇧↓</kbd>, <kbd>⇧↑</kbd> |
| Select all files or commits | <kbd>⌘A</kbd> |
| Copy the path, the ID, the message, the name, or the command | <kbd>⌘C</kbd> |
| Stage or unstage the selected files on the page **Changes** | <kbd>Space</kbd> |
| Reach a control without the pointer | <kbd>Tab</kbd> |
| Select a page in the sidebar, or a page of the settings | <kbd>↑</kbd> or <kbd>↓</kbd>, and then <kbd>Return</kbd> |
| Close a dialog | <kbd>Esc</kbd> |

- **Held key:** A held key starts an operation only once. Press the key again to start the next operation.
- **Open menu:** While a menu is open, all keys apply to the menu.
- **Missing row:** If the selected row disappears, Nenrin selects no other row. Press <kbd>↓</kbd> or <kbd>↑</kbd> to continue at the same place.
- **New conflict:** If the page **Changes** has no selected file, Nenrin selects a new conflict. The keys of the list do not change a file with conflicts.
- **Missing button:** If a button disappears after you press the button, press <kbd>↓</kbd> or <kbd>↑</kbd> to return to the list.

### Keys of each page

| Page | <kbd>Return</kbd> | <kbd>Delete</kbd> |
| --- | --- | --- |
| **Changes** | Moves to the difference. <kbd>Esc</kbd> returns to the list. | Discards the changes |
| **History** | Moves to the details of the commit | No action |
| **Worktrees** | Opens the worktree | Removes the worktree |
| **Stashes** | Applies the stash | Deletes the stash |
| **Undo history** | Does the action of the button in the row | No action |
