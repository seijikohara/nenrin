# Use Nenrin

This guide is for people who installed Nenrin and know the basic terms of Git, such as commit and branch.
For the installation, read the [README](../README.md#install).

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

The sidebar shows the five pages: **Changes**, **History**, **Worktrees**, **Stashes**, and **Undo history**.
Below the pages, it lists the worktrees, branches, remotes, and tags of the repository.
The bar at the top contains the repository, the branch, **Fetch**, **Pull**, **Push**, and **Commands**.

To find any command, press <kbd>⌘K</kbd> and enter a part of its name.
Many commands are also in the menu that opens with a right-click on a row.

Nenrin has one window. If you close the window, the app quits.
If an operation still runs, Nenrin stops the transfers, waits for the end of the other operations, and then quits.
This applies to every way to quit. A logout of macOS stops too, so log out again afterwards.
If an operation fails in the meantime, the window stays open and shows the reason.

If you quit again, the app does not wait. At the next start, you can [restore the state before the operation](#restore-the-state-after-a-forced-quit).

If Nenrin cannot save the message of the next commit or the edited result of a conflict, it does not quit, and shows the reason.
Copy the text, or quit again to discard it.

## Open a repository

At the first start, the window shows the page **Open a repository**. Use one of these ways:

| Goal | Action |
| --- | --- |
| Open a repository on your Mac | Click **Open…** and select its folder, or drop the folder on the window |
| Copy a repository from a server | Click **Clone…**, enter the address and the folder, and click **Clone** |
| Create a new repository | Click **Create…**, and select a folder |
| Open a repository that you used before | Click its name below **Recent** |

If the clipboard contains the address of a repository, the dialog for a clone already shows it.
If the selected folder is already a repository, **Create…** opens it.

At the next start, Nenrin opens the latest repository.
To open a folder from a terminal, enter `open -a Nenrin <folder>`.
To switch to another one, press <kbd>⌘O</kbd> or click the name of the repository at the top.
The list also contains the worktrees of your repositories.

To open the repository in another app, use these commands of the menu **File**:

| Command | Result |
| --- | --- |
| **Open in Terminal** | Opens the folder in the terminal from the settings |
| **Open in Editor** | Opens the folder in the editor from the settings |
| **Show in Finder** | Shows the folder in the Finder |
| **Open Website of the Repository** | Opens the page on GitHub, GitLab, or Bitbucket |

Nenrin notices changes that other apps make to the files and the repository. To read them immediately, press <kbd>⌘R</kbd>.
If macOS does not report the changes of a folder, the bar at the bottom shows **No automatic refresh**. Press <kbd>⌘R</kbd> after each change.

An operation changes only what the window shows. For example, another app can switch the branch a moment before you click **Commit** or **Merge**.
The operation then changes nothing, and Nenrin reads the repository again. Check the window, and repeat the operation.

## Undo an operation

Press <kbd>⌘Z</kbd> to reverse the newest operation. Press <kbd>⇧⌘Z</kbd> to repeat it.
In a text field, both shortcuts change the text instead. After a commit, the empty message field leaves both shortcuts to the operations until you write again.
The menu **Edit** works like the shortcuts. **Undo Operation** in the menu **Repository** and the button in the bar at the top always apply to the operations.

Operations that you can undo start without a question.
After such an operation, a message with the button **Undo** appears for 8 seconds.
The message disappears if the window shows another repository or worktree. The operation stays in the list of its repository.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/undo-dark.png">
  <img src="images/undo-light.png" alt="The page Undo history with one undone operation and three operations that Nenrin can undo">
</picture>

The page **Undo history** lists the operations with their Git commands. The newest one is at the top.
Each row has one of these buttons:

| Button | Result |
| --- | --- |
| **Undo** | Reverses the newest operation |
| **Undo until here** | Reverses this operation and all newer ones. The command stops if another operation starts in the meantime. |
| **Redo** | Repeats the operation that you undid last |
| **Restore…** | Returns to the state before an operation that [the app did not finish](#restore-the-state-after-a-forced-quit) |

If you start a new operation, you cannot repeat the undone ones any more.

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

To reverse **Stage**, use **Unstage**, and the other way round. These commands do not appear in the list.

If a merge or a rebase stops, Nenrin adds it to the list when you complete it with **Continue**.
You can then undo it as one operation. This does not apply to a merge or a rebase that another app started.

### How an undo works

Nenrin records the state of the branches and the files before and after each operation.
An undo restores only the parts that the operation changed. Your later work in other files and branches stays.

Nenrin does not undo an operation in these situations:

| Message | Solution |
| --- | --- |
| **… changed after the operation, so this step would remove later work** | You or another app changed the same branch or file. Commit or save this later work. Older operations also stay blocked. |
| **… is the newest operation now. Nothing changed …** | Another operation started after the window read the list. The window shows the new list. Repeat the command if you want to reverse the new operation. |
| **The branch … changed after Nenrin read it. Nothing changed …** | Another app created or removed a commit. Check the commits, and repeat the command. |
| **The merge is not complete. Continue or abort it first** | Complete or abort the operation on the page **Changes**. The message also exists for the other kinds of operations. |
| **… is checked out in …** | Another worktree uses the branch. Switch to another branch there. |
| **The operation is more than 14 days old** | Restore the state with Git commands. `git reflog` lists the previous commits. |
| **Git has deleted a part of the previous state** | A cleanup of Git, such as `git gc`, removed the data. You cannot undo the operation. |
| **Git LFS cannot read the content of …, so nothing changed …** | Check your connection to the server, and try again. If `git lfs prune` deleted content that no commit contains, you cannot undo the operation. |
| **there is nothing to undo** | The list contains no operation to undo or to repeat. |

An undo does not restore these parts:

- The content of submodules
- The reflog
- The extended attributes, modification times, and permissions of files, except the permission to run a file
- The mark of `git add --intent-to-add`
- Mixed line endings in a file if Git converts line endings
- Changes that you discard or reset during an interrupted merge, rebase, cherry-pick, or revert. Nenrin asks first.
- Changes that you save in an editor while Nenrin still changes the same file

### Restore the state after a forced quit

If you force the app to quit during an operation, the operation can be half done.
When you open the repository again, a message with the button **Restore…** appears.
The page **Undo history** shows the operation with the label **Unfinished**.

1. Click **Restore…** in the message or on the page.
2. Read the explanation, and click **Restore**.

To return to the state after the forced quit, press <kbd>⇧⌘Z</kbd>.
If you keep the state, the operation stays in the list.

- **Later work:** The restore refuses to remove later commits, branches, and stashes. The section [How an undo works](#how-an-undo-works) contains the messages.
- **Later changes of the same files:** A merge, a rebase, a cherry-pick, a revert, and discarded lines write combined content. Nenrin cannot tell your changes from the combined content, so the restore replaces both.
- **Git continues:** Git can still run after the forced quit. Nenrin starts no operation in the repository until Git ends.

## See the Git commands

The bar at the bottom of the window shows the Git command of the latest operation:

- To copy the command, click **Copy the command**.
- To see all operations with their commands, click the command.
- If the operation ran several commands, the bar shows their number, such as **(+2 more)**.
- To cancel a running operation, click **[Stop the operation](#stop-an-operation)**.

A command with many files shows at most 20 paths, followed by `…`.
Some operations change files without a Git command. The page **Undo history** tells you this.

A dialog shows the commands before you confirm. This applies to dialogs with options and to operations without undo.
Press <kbd>Return</kbd> to confirm. If the operation can remove data for ever, you must click the button instead.

### Stop an operation

Git can finish a part of an operation before you stop it. A message then shows where your uncommitted changes are:

- In the working tree.
- In the stash **autostash**. Git puts the changes aside during a rebase. The page **Stashes** shows them.

To return to the state before the operation, click **Undo** in the message. The undo also puts the changes back.
An operation can also fail halfway, for example because the filter of Git LFS is missing. Press <kbd>⌘Z</kbd> to reverse the finished part.
This undo also reverses the changes that you saved in an editor during the operation. Press <kbd>⇧⌘Z</kbd> to get them back.

If you stop **Continue**, **Skip**, or **Abort**, the merge or the rebase stays in progress if the step changed nothing.
Otherwise Nenrin ends the whole merge or rebase, and you can undo it as one operation.

## Commit your changes

The page **Changes** (<kbd>⌘1</kbd>) lists the changed files in these sections:

| Section | Content |
| --- | --- |
| **Conflicts** | Files that two branches changed at the same place. [Resolve the conflicts](#resolve-conflicts) first. |
| **Staged** | Changes for the next commit |
| **Changes** | All other changes |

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

To find a file, press <kbd>⌘F</kbd> and enter a part of its path.

### Select the changes

| Goal | Action |
| --- | --- |
| Stage or unstage a file | Select the file, and press <kbd>Space</kbd> |
| Stage or unstage all files | Click **Stage all** or **Unstage all**. With a filter, the buttons are **Stage shown** and **Unstage shown**. |
| Stage a block of changes | Click **Stage hunk** above the block |
| Stage single lines | Select the lines in the difference, and click **Stage lines** |
| Discard changes | Select the file, and press <kbd>Delete</kbd>, or click **Discard**, **Discard hunk**, or **Discard lines** |

**Discard** starts without a question, because you can undo it. During an interrupted merge or rebase, you cannot undo it, so Nenrin asks first.
You must unstage a staged change before you discard it.

The menu of a file also contains **Open**, **Show in Finder**, **Copy path**, **Show file history**, and **Blame**.

### Read the difference

The buttons above the difference have these functions:

| Button | Result |
| --- | --- |
| **Previous change**, **Next change** | Moves to another change in the file |
| **Show both versions side by side** | Switches between one column and two columns |
| **Wrap long lines** | Breaks lines that are wider than the window |
| **Hide changes of spaces** | Hides changes that contain only spaces. You then cannot stage or discard single lines. |

Nenrin does not show the lines of some files:

| Message | Meaning |
| --- | --- |
| **This is not a text file** | The file is an image or another binary file. You can stage it as a whole. |
| **The change is very large** | The change has more than 20,000 lines or 8 MiB. Open the file in an editor. |
| **The submodule has another commit** | Nenrin shows the previous and the new commit of the submodule. |
| **The file is in Git LFS** | Git contains only a pointer to the content. Nenrin shows the sizes of both versions. You can stage or discard the file as a whole. |
| **The content is the same** | Only the path changed. |
| **The text is the same** | Only the permissions or the spaces changed. |
| **The file is empty** | The new file has no content. |

### Write the commit

1. Enter the message in the field **Describe the change**.
2. Press <kbd>⌘↩</kbd>, or click the button below the field.

The button names the branch, such as **Commit to main**. Two other labels show that the button does something else:

| Button | Result |
| --- | --- |
| **Stage all and commit** | Nothing is staged, so the commit contains all changes. |
| **Amend the latest commit** | You selected **Amend**. The new commit replaces the latest one. |
| **Commit without a branch** | No branch contains the commit. Create a branch to keep it. |

**Amend** changes only the commit that was the latest one when you selected the option. If another commit becomes the latest one, Nenrin clears **Amend** and shows your previous text again.
Nenrin keeps a changed message together with its commit. The message returns if you select **Amend** for the same commit again.

If the server already has the latest commit, a note tells you that the next push must replace it.
A second note appears if the first line of the message has more than 72 characters.

If a hook refuses the commit, the message stays in the field. Click **Show details** to read the reason.
Nenrin keeps an incomplete message for each worktree, also after you quit the app.

If you have no changes, the page shows the next step, such as **Publish the branch** or **Push 2 commits**.

## Get and send commits

The buttons at the top have these functions:

| Button | Result |
| --- | --- |
| **Fetch** | Reads the new commits of all remotes, and removes the names of deleted remote branches |
| **Pull** | Adds the new commits of the remote branch to your branch. The number shows how many commits wait. |
| **Push** | Sends your commits to the remote branch. The number shows how many commits wait. |

Nenrin does not fetch by itself. Click **Fetch** to update the numbers.

The first push of a branch creates the branch on the remote.
If the repository has several remotes, a dialog asks for the remote and the name of the branch.

### Combine your commits with other commits

If both branches have new commits, **Pull** and **Push** cannot continue.
A dialog then lists the commits that only the remote branch has, and offers these choices:

| Choice | Result |
| --- | --- |
| **Pull with rebase** | Moves your commits after the new commits of the remote |
| **Pull with merge** | Combines both branches with a merge commit |
| **Replace the remote branch** | Removes the listed commits from the server for everyone. Only available after a push. |

After a rebase or a merge, click **Push** again.

Nenrin cannot undo **Replace the remote branch**. Use it only if you rewrote your own commits, for example with **Amend**.
The option `--force-with-lease` of the command names the newest commit in the dialog.
If the remote branch has another commit by then, the command changes nothing. The dialog opens again with the new commits.

You can select another behavior for **Pull** in the [settings](#change-the-settings).

### Update the submodules

A pull or a switch to another branch can change the commits that your submodules need.
To check out these commits, press <kbd>⌘K</kbd> and select **Update submodules**.
The list contains the command only if the repository has the file `.gitmodules`. You cannot undo the command.

The setting `submodule.recurse=true` of Git has these effects:

- **Files of submodules:** The setting has no effect. A switch, a reset, and an abort keep the files, because an undo could not restore them.
- **Fetch and Push:** Git includes the submodules. A push sends the commits of a submodule that the server does not have.

### Change the remotes

1. Click **Manage remotes** next to **Remotes** in the sidebar.
2. Click **Add remote…**, **Change the address**, or **Remove**.
3. Click **Done**.

Nenrin does not fetch after you add a remote. Click **Fetch** to see its branches.
You cannot undo the changes of remotes.

## Read the history

The page **History** (<kbd>⌘2</kbd>) shows the commits as a graph. The newest commit is at the top.
Labels show the branches and the tags at a commit. If you have changes, the first row shows **Uncommitted changes**.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/history-dark.png">
  <img src="images/history-light.png" alt="The page History with the graph of all branches, and the details of the selected commit with its difference">
</picture>

The graph takes up to 30% of the width of the list. If a history needs more space, swipe to the left or to the right to see the other lines.
You can also drag the scroll bar below the graph. The graph moves by itself to the circle of the commit that you select.

Select a commit to see its message, its author, its parents, and the changed files.
Select two commits to see the difference between them.
To see a file in the full width, press <kbd>Return</kbd>. To go back, press <kbd>Esc</kbd>.

The button at the top left selects the commits: **All branches**, **Current branch**, or **Select a branch or a tag…**.

### Search the commits

1. Press <kbd>⌘F</kbd>.
2. Click the magnifying glass to select what the search compares:

   | Selection | The search finds |
   | --- | --- |
   | **Message and author** | Commits with this text in the message or the author, or with this start of the ID |
   | **File path** | Commits that changed this file. Enter the complete path from the folder of the repository. |
   | **Changed text** | Commits that added or removed this text. The search distinguishes upper case and lower case. |

3. Enter the text. The search starts after a short pause, or immediately with <kbd>Return</kbd>.

To stop a long search, click **Stop**. To see all commits again, press <kbd>Esc</kbd> in the search field.

### See who changed a line

1. Right-click a file, and select **Blame**.
2. Click a line to see the commit that changed it last.
3. Click **Blame before this commit** to see the file before that commit.

To go back to the previous version, press <kbd>Esc</kbd>.
The menu item **Show file history** lists all commits that changed the file, also under its earlier names.

### Work with a commit

Right-click a commit to see these commands:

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
| **Edit all commits of main…** | Changes the commits of the current branch, including the first one. Only the first commit of a repository has this command. |

With several selected commits, the menu contains **Copy IDs** and the commands to cherry-pick or revert all of them.

A reset has three modes:

| Mode | Files | Changes of the removed commits |
| --- | --- | --- |
| **Soft** | Stay | Staged |
| **Mixed** | Stay | Not staged |
| **Hard** | Change to the state of the commit | Removed, together with your uncommitted changes of tracked files |

You can undo a reset, except during an interrupted merge or rebase. The dialog then tells you this.

### Edit several commits

1. Right-click the commit before the first commit that you want to change.
2. Select **Edit the commits after this one…**. The dialog shows the oldest commit at the top.
   To change the first commit of the repository, right-click the first commit, and select **Edit all commits of main…**.
3. Select what happens with each commit:

   | Choice | Key | Result |
   | --- | --- | --- |
   | **Keep** | <kbd>P</kbd> | The commit stays as it is. |
   | **Edit message** | <kbd>R</kbd> | The commit gets another message. |
   | **Squash** | <kbd>S</kbd> | The commit above receives the changes and both messages. |
   | **Fixup** | <kbd>F</kbd> | The commit above receives the changes and keeps its message. |
   | **Drop** | <kbd>D</kbd> or <kbd>Delete</kbd> | The commit and its changes disappear. |
   | **Stop here** | <kbd>E</kbd> | The rebase stops after the commit, so you can change it. |

4. To change the order, drag a commit, or press <kbd>⌥↑</kbd> or <kbd>⌥↓</kbd>.
5. Click **Rebase**.

If you used **Stop here**, change the files and commit them with **Amend**. Then click **Continue** on the page **Changes**.

If the branch changes while the dialog is open, for example because of a commit in a terminal, **Rebase** changes nothing.
The dialog then opens again with your selections and with the new commits.
This also applies if the rebase fails before it changes something, for example because another Git command runs.
If the window shows another repository at that moment, the dialog opens after you return.

The command removes merge commits, so all commits are then in one line. The dialog tells you this.
Git does not run the hook `commit-msg` for a message that you change here.

## Work with branches and tags

The sidebar lists the branches, the remote branches, and the tags.
Click a name to see its commit in the history. Double-click a name to switch to it.

| Mark in the sidebar | Meaning |
| --- | --- |
| `↑2` | Your branch has 2 commits that the remote branch does not have. |
| `↓3` | The remote branch has 3 commits that your branch does not have. |
| `gone` | The remote branch does not exist any more. |

To switch to a branch, press <kbd>⌘B</kbd>, enter a part of its name, and press <kbd>Return</kbd>.
If another worktree uses the branch, Nenrin opens this worktree.

To create a branch, press <kbd>⇧⌘N</kbd>. Enter the name and the start of the branch, and click **Create branch**.

Right-click a branch to see these commands:

| Command | Result |
| --- | --- |
| **Switch to this branch** | Checks out the branch |
| **New worktree…** | Creates a [worktree](#use-worktrees) for the branch |
| **Show only its commits** | Shows the history of the branch |
| **New branch here…** | Creates a branch at the same commit |
| **Merge into main…** | Merges the branch into the current branch |
| **Rebase main onto this…** | Moves the commits of the current branch after this branch |
| **Rename…** | Changes the local name. The branch on the remote keeps its name. |
| **Set upstream…** | Selects the remote branch for **Pull** and **Push** |
| **Push** | Sends the commits of the branch |
| **Compare on GitHub**, **Create a pull request** | Opens the page in the browser |
| **Copy name** | Copies the name |
| **Delete** | Deletes the branch without a question. You can undo it. |

**Delete…** on a remote branch deletes the branch on the server. Nenrin asks first, because it cannot undo this.

### Merge a branch

1. Press <kbd>⇧⌘M</kbd>, or select **Merge into main…** in the menu of a branch.
2. Select the branch and one of these results:

   | Result | Meaning |
   | --- | --- |
   | **Automatic** | Creates a merge commit only if both branches have new commits |
   | **Always create a merge commit** | Keeps the branch visible in the history |
   | **Fast-forward only** | Moves the branch forward, and never creates a commit |
   | **Squash** | Stages all changes together. You write one commit for them. |

3. Click **Merge**.

To rebase the current branch, press <kbd>⌘K</kbd> and select **Rebase…**. Nenrin proposes the default branch.
Uncommitted changes stay, because Nenrin uses the option `--autostash`.

### Create a tag

1. Press <kbd>⌘K</kbd>, and select **New Tag…**.
2. Enter the name. With a message, the tag also records its author and its date.
3. Click **Create tag**.

A push does not send tags. To send a tag, right-click it in the sidebar and select **Push to origin**.

## Resolve conflicts

If both sides changed the same lines, a merge, a rebase, a cherry-pick, a revert, or a stash can stop.
Nenrin then shows the page **Changes**. A bar at the top describes the operation, such as **Merging feat/login into main**.

1. Select a file below **Conflicts**.
2. Select a version for each conflict in the file. To use one version for the whole file, click **Use the version of …** with the name of the branch or commit. This version replaces your changes in the file, and you cannot undo it, so Nenrin asks first.
3. Click **Mark as resolved**. Nenrin writes the file and stages it.
4. Repeat these steps for each file.
5. Click **Continue**.

Long lines wrap in this view, so that the buttons of a conflict stay visible. Nenrin shortens long names of branches. The tooltip of **Use the version of …** shows the full name.

Your selections stay while the page shows another file.
Select the versions again after another app changed the file, or after the window showed another repository or worktree.

To write another text:

1. Click **Edit result**. The editor contains your selected versions. The other conflicts keep their conflict markers.
2. Change the text, and remove the conflict markers. The line below the editor names the lines with markers.
3. Press <kbd>⌘S</kbd>, or click **Save**. If the text still has conflict markers, Nenrin asks first.
4. Click **Mark as resolved**.

- **File format:** Nenrin keeps the line endings, the byte order mark, and the end of the file.
- **Unsaved text:** Your text stays while the window shows another file, page, or repository, and after you quit. **Abort** asks first, and then discards your text.
- **Conflicts that end without your text:** **Skip**, **Use the version of …**, or another app can end the conflict before you save. Nenrin then keeps your text and shows a bar at the top. Click **Copy the text** to use the text, or **Discard** to remove it.
- **Changes of other apps:** If another app changed the file in the meantime, Nenrin asks before it replaces the file.
- **Other files:** **Edit result** is not available for files that are not UTF-8 text, for links, for submodules, for files over 1 MiB, and for files with more than one carriage return at the end of a line.
- **Full disk:** If Nenrin cannot write the whole file, it restores the old content and shows the reason. If the restore also fails, Nenrin says so and still has your text. Free some space, and save again.

You can also click **Open in editor** to use another app. Save the file in the other app, and click **Mark as resolved**.
For a file in Git LFS, Nenrin shows the sizes of both versions. Select one of them for the whole file.

The bar at the top has these buttons:

| Button | Result |
| --- | --- |
| **Continue** | Completes the operation, or goes to the next commit |
| **Skip** | Leaves out the current commit of a rebase or a cherry-pick, or the current patch. The conflicts that you resolved for the commit or the patch are lost, so Nenrin asks first. |
| **Abort** | Returns to the state before the operation. Your resolved conflicts and your unsaved texts are lost, so Nenrin asks first. |
| **End the search** | Ends a search with `git bisect`. To continue the search, use `git bisect` in a terminal. |

### If Git stops without a conflict

Git can also refuse a commit, for example because the commit adds a file that you have as an untracked file.
The bar then shows the reason. After a restart of Nenrin, the bar shows only that Git did not apply the commit.

| Operation | Next step |
| --- | --- |
| Rebase | Remove the cause, and click **Continue**. Git tries the commit again. **Skip** also tries the commit again. |
| Cherry-pick or revert of several commits | **Continue** leaves the commit out, and so does **Skip** in a cherry-pick. To include the commit, click **Abort**, remove the cause, and start again. |
| Any commit without changes, for example after you selected the current version of each file | Stage other changes, or leave the commit out. The bar names the button. |

### Apply patches from emails

Another app can also start `git am` to apply patches from emails. If Git stops, the bar shows the current patch, such as **patch 1 of 3**:

- **Skip:** Nenrin leaves out the current patch.
- **Refused patch:** Git can refuse a patch without a conflict. Change the files, stage them, and click **Continue**.
- **Undo:** After you complete the operation with **Continue** or **Skip**, the list of operations contains it as **Apply patches**. An undo removes all patches.
- **Unknown start:** Another command can change the start that Git recorded, for example `git reset`. Nenrin then adds no entry to the list, so you cannot undo the patches. **Abort** can keep the applied patches. The bar shows a message in this case.

## Use worktrees

A worktree is a second folder with the files of another branch. You can thus work on several branches at the same time.
The page **Worktrees** (<kbd>⌘3</kbd>) shows the state of each worktree:

| Text | Meaning |
| --- | --- |
| **In this window** | The other pages show this worktree. |
| **2 changed files** | The worktree has changes without a commit. |
| **1 conflict** | An operation waits for your decision. |
| **Rebase at step 2 of 5**, **Patch 1 of 3**, **Merge in progress** | An operation is not complete. |
| `↑2`, `↓3` | The branch and its remote branch have different commits. |
| **The remote branch is gone** | Somebody deleted the remote branch, for example after a merge. |
| **All changes are in origin/main** | The default branch contains the work of the worktree. |
| **No commits of its own** | The branch is new. |
| **Locked** | Git protects the worktree against removal. |
| **The folder is missing** | Another app deleted or moved the folder. |

To show a worktree in the window, select it and press <kbd>Return</kbd>. A double-click has the same result.
The buttons of a row open the folder in the terminal, in the editor, or in the Finder.

Nenrin reads the files of the other worktrees when you return to the page or to the app. To read them immediately, press <kbd>⌘R</kbd>.

### Create a worktree

1. Click **New worktree…**.
2. Select **New branch** and enter a name, or select **Existing branch** and choose a branch.
3. Check the folder. Nenrin proposes a folder beside your repository.
4. Click **Create worktree**.

### Remove a worktree

Select the worktree, and press <kbd>Delete</kbd>.
The branch and its commits stay. Files that Git ignores disappear together with the folder.

If you can lose changes, commits, or ignored files, a dialog lists them first. You cannot undo the removal.

If the folder of a worktree is missing, Git still keeps an entry for it. Select the worktree, and press <kbd>Delete</kbd> to remove its entry.
To remove the entries of all missing folders, click **Prune all…**. A dialog lists the folders first, because you cannot undo a prune.
If only the file `.git` in the folder is missing, Git refuses to remove the single entry. Click **Prune all…** instead.

If the folder is on a disk that is not connected, do not remove the entry. Git would not work in the folder any more.
Connect the disk, and open the worktree again.

To remove several worktrees, click **Remove 2 finished worktrees…**. The button appears if at least two worktrees are finished.
A worktree is finished if it has no changes and the default branch contains its own commits.
After a fast-forward, the latest entry in the reflog of the branch decides:

- **Finished:** The entry is a commit, a cherry-pick, a revert, a patch, or a rebase of commits.
- **New:** The entry is another movement, such as a reset or a fast-forward to the default branch. A branch without a reflog also counts as new.

Nenrin does not remove these worktrees:

| Message | Solution |
| --- | --- |
| **The main worktree contains the repository.** | Keep this folder. It contains the data of all worktrees. |
| **The window shows this worktree. Open another one first.** | Open another worktree, and try again. |
| **The worktree is locked. Run `git worktree unlock` in a terminal first.** | Run the command with the path of the worktree. |

## Save changes in a stash

A stash keeps your changes for later and gives you a clean folder.

1. Press <kbd>⇧⌘S</kbd>.
2. Enter a message, and select whether the stash contains the untracked files.
3. Click **Stash changes**.

The page **Stashes** (<kbd>⌘4</kbd>) lists the stashes with their files. Use these buttons:

| Button | Result |
| --- | --- |
| **Apply** | Restores the changes and keeps the stash |
| **Apply and drop** | Restores the changes and deletes the stash |
| **Drop** | Deletes the stash. You can undo it. |

## Sign in to a server

Nenrin runs the Git of your Mac, so your existing configuration applies:

- **HTTPS:** Git uses your credential helper, such as the keychain of macOS or the GitHub CLI.
- **SSH:** Git uses your SSH configuration and your SSH agent.

If Git or SSH needs more information, Nenrin shows one of these dialogs:

| Dialog | Action |
| --- | --- |
| **Git needs your user name** | Enter your name on the server, and click **Continue** |
| **Git needs your password** | Enter the password, the access token, or the passphrase of the key, and click **Continue** |
| **Do you trust this server?** | Compare the fingerprint with the one that the operator publishes. Click **Trust** only if both are the same. |

GitHub accepts an access token instead of your account password.

Nenrin does not store your answer. A credential helper can store it.
Without a credential helper, Git asks again for each connection.

Nenrin has no terminal for the questions of other programs, such as a signature that needs a passphrase.
Use an SSH agent, or an app that shows the question in its own window.

## Change the settings

Press <kbd>⌘,</kbd> to open the settings. Each change applies immediately.

| Setting | Default | Meaning |
| --- | --- | --- |
| **Pull** | **Fast-forward only** | What **Pull** does if both branches have new commits. See the next table. |
| **Terminal** | The first app that Nenrin finds | The app for **Open in Terminal**. The list contains the installed ones of these apps: Ghostty, iTerm, Warp, WezTerm, kitty, Alacritty, and Terminal. |
| **Editor** | The first app that Nenrin finds | The app for **Open in Editor**. The list contains the installed ones of the apps below. |
| **Text size** | 16 | The size of all texts, from 12 to 22 |
| **Differences** | **Unified** | **Unified** shows one column. **Split** shows both versions side by side. |
| **Wrap lines** | Off | Breaks lines that are wider than the window |
| **Ignore changes of spaces** | Off | Hides changes that contain only spaces |

**Editor** supports these apps: Zed, Visual Studio Code, Cursor, IntelliJ IDEA, RustRover, WebStorm, GoLand, PyCharm, Sublime Text, Nova, and Xcode.

The setting **Pull** has these values:

| Value | If both branches have new commits |
| --- | --- |
| **Fast-forward only** | [A dialog](#combine-your-commits-with-other-commits) offers a rebase or a merge. |
| **Rebase** | Nenrin moves your commits after the new commits of the remote. |
| **Merge** | Nenrin creates a merge commit. |

The window uses the light or the dark appearance of macOS.

## What Nenrin stores

| Content | Location |
| --- | --- |
| The settings, the list of your last 100 repositories, and the position of the window | `~/Library/Preferences/io.github.seijikohara.nenrin.plist` |
| The messages that no commit contains yet, the results of conflicts that you did not save yet, and the texts that Nenrin kept after a conflict | `~/Library/Application Support/Nenrin/drafts.json` |
| The undo records of a repository | `.git/nenrin/journal.json` in the repository |
| The undo records of another worktree | `.git/worktrees/<name>/nenrin/journal.json` in the repository |
| The number of the Git process that runs an operation | The file `git-process` beside `journal.json` |
| The previous content of changed files, for the undo | The object database of Git in the folder `.git` |

If Nenrin cannot read its settings, it starts with the default ones.
The previous text stays in the same file under the key `settings.damaged`.
If Nenrin cannot read the file `drafts.json`, it renames the file to `drafts.damaged.json` and starts without your texts.
Later unreadable files get a number, such as `drafts.damaged-2.json`.

Each worktree has its own list of operations. A list contains at most 100 operations, and you can undo each one for 14 days.
Git deletes the previous content later, during its usual cleanup.

The object database can also contain files that Git ignores, if an operation replaced them.
If such a file contained a password, this password stays in the folder `.git` until the cleanup.
A push does not send these objects.

To delete the undo records, quit Nenrin and delete the folder `nenrin` that contains `journal.json`.

Nenrin contains no telemetry. It connects to servers only through Git, when you clone, fetch, pull, or push.

## Solve a problem

If an operation fails, a message appears at the bottom right. Click **Show details** to see the command and the complete text of Git.

| Problem or message | Solution |
| --- | --- |
| **Nenrin needs Git** | Run `xcode-select --install` in a terminal, or install Git with Homebrew. Then click **Search again**. The message contains the reason if your Git does not start or is older than version 2.38. |
| **Nenrin cannot open …** with the text **… is not in a Git repository** | Select a folder inside a repository. To create a repository in this folder, click **Create…**. |
| **Nenrin cannot open …** with another text | Git explains the reason, for example that the folder belongs to another user. Correct the problem in a terminal, and open the folder again. |
| **… is a bare repository** | A bare repository has no files to show. Create a worktree with `git worktree add`, and open its folder. |
| macOS asks for access to a folder | Select **Allow**. To change your answer, open **System Settings** > **Privacy & Security** > **Files and Folders**. |
| **Git needs your name for commits. Run these commands in a terminal.** | Copy the commands, replace the name and the email address, and run them. |
| **Merge … needs a decision** | [Resolve the conflicts](#resolve-conflicts). The first word names the operation. |
| **The remote branch has other commits** | [Select a rebase or a merge](#combine-your-commits-with-other-commits). |
| **Nenrin cannot read the remote branch. Try to push again later** | Check your connection to the server, and try again. |
| **There is no branch to push** | Switch to a branch, or create one. A branch without commits also has nothing to push. |
| **There are no new commits** | Your repository already has all commits of the remote. |
| **There are no commits to edit** | Select an older commit. The command changes the commits after the selected one. |
| **The commit is not in the current branch** | Switch to a branch that contains the commit. |
| **The branch needs at least one commit** | Keep one or more commits in the list. |
| **The repository contains only a part of the history** | Run `git fetch --unshallow` in a terminal. The first commit is then in the repository. |
| **The first commit has no previous commit to combine with** | Select **Keep** for the first commit in the list, or move it down. |
| **Resolve the conflicts first. Git cannot stash them** | [Resolve the conflicts](#resolve-conflicts), or click **Abort**. |
| **All changed files are untracked. Include them in the stash** | Select **Include untracked files**. |
| **The change is staged** | Unstage the change before you discard it. |
| **The file has conflicts**, **… has a conflict. Resolve it first** | Select the versions, and click **Mark as resolved**. |
| **… is a submodule. Discard the changes in the submodule itself** | Open the folder of the submodule as a repository. |
| **… is a repository of its own, so the undo could not restore it** | Delete the folder in the Finder if you do not need it. |
| **… is in the place of …. Move or delete it first** | Move the named file, and discard the change again. |
| **Replace the changed file?** | Another app changed or deleted the file while you edited the result of its conflict. To keep the file on the disk, click **Cancel**, and then **Discard edits**. |
| **The file changed on the disk** | Another app changed the file. Select the versions again. |
| **… Nothing changed. Check …, and try again** | Another app or a second window changed the repository. The window shows the new state. Repeat the operation if you still need it. |
| **… The fetch is complete, but Nenrin added no commits to a branch …** | The branch or its upstream changed while the server sent the commits. Check the branch, and pull again. |
| **Nenrin cannot write …** | Check the permissions of the file and the free space of the disk. |
| **Nenrin cannot save your text** | Check the permissions of the folder `~/Library/Application Support/Nenrin` and the free space of the disk. Nenrin tries again after each change of the text. |
| **This repository has no website** | The remote has no address of GitHub, GitLab, or Bitbucket. |
| **Nenrin found no terminal**, **Nenrin found no editor** | Select another app in the [settings](#change-the-settings). |
| **Nenrin cannot create a repository in …** | Read the reason below the message, and select another folder. |
| **Git cannot …** | Read the reason below the message, and press <kbd>⌘R</kbd>. If the message stays, run `git status` in a terminal. |
| **The repository needs Git LFS …** | Run `brew install git-lfs` in a terminal, and press <kbd>⌘R</kbd>. |
| **Git still runs the operation. Wait until the process … ends** | The app stopped during the operation, but Git continues. Wait, and press <kbd>⌘R</kbd>. If the process does not end, stop it in the app **Activity Monitor**. |
| **Nenrin stopped in the middle of …. Abort it to restore the state before it** | The app stopped during **Continue**, **Skip**, or **Abort**. Click **Abort** on the page **Changes**. |
| An undo does not start | [See the reasons](#how-an-undo-works). |

If the solution does not help, [report the problem](https://github.com/seijikohara/nenrin/issues) with the text of the message.

## Keyboard shortcuts

| Action | Shortcut |
| --- | --- |
| Show **Changes**, **History**, **Worktrees**, **Stashes**, or **Undo history** | <kbd>⌘1</kbd> to <kbd>⌘5</kbd> |
| Find a command | <kbd>⌘K</kbd> |
| Undo or repeat an operation | <kbd>⌘Z</kbd>, <kbd>⇧⌘Z</kbd> |
| Search on the pages **Changes** and **History** | <kbd>⌘F</kbd> |
| Read the repository again | <kbd>⌘R</kbd> |
| Switch to another repository, or open one | <kbd>⌘O</kbd>, <kbd>⇧⌘O</kbd> |
| Open the repository in the terminal, the editor, or the Finder | <kbd>⌥⌘T</kbd>, <kbd>⌥⌘E</kbd>, <kbd>⌥⌘R</kbd> |
| Commit | <kbd>⌘↩</kbd> |
| Stage or unstage all files | <kbd>⇧⌘A</kbd>, <kbd>⇧⌘U</kbd> |
| Stash the changes | <kbd>⇧⌘S</kbd> |
| Save the result of a conflict | <kbd>⌘S</kbd> |
| Fetch, pull, or push | <kbd>⇧⌘F</kbd>, <kbd>⇧⌘L</kbd>, <kbd>⇧⌘P</kbd> |
| Switch to another branch | <kbd>⌘B</kbd> |
| Create or merge a branch | <kbd>⇧⌘N</kbd>, <kbd>⇧⌘M</kbd> |
| One or two columns in the differences | <kbd>⌥⌘D</kbd> |
| Wrap long lines | <kbd>⌥⌘W</kbd> |
| Show or hide the sidebar | <kbd>⌥⌘S</kbd> |
| Larger text, smaller text, original size | <kbd>⌘+</kbd>, <kbd>⌘−</kbd>, <kbd>⌘0</kbd> |
| Open the settings | <kbd>⌘,</kbd> |
| Close the window and quit | <kbd>⌘W</kbd> or <kbd>⌘Q</kbd> |
| Minimize the window | <kbd>⌘M</kbd> |
| Hide Nenrin, or hide the other apps | <kbd>⌘H</kbd>, <kbd>⌥⌘H</kbd> |

These shortcuts work in the lists:

| Action | Shortcut |
| --- | --- |
| Select the next or the previous row | <kbd>↓</kbd> or <kbd>J</kbd>, <kbd>↑</kbd> or <kbd>K</kbd> |
| Select the first or the last row | <kbd>Home</kbd> or <kbd>⌘↑</kbd>, <kbd>End</kbd> or <kbd>⌘↓</kbd> |
| Select more files or commits | <kbd>⇧↓</kbd>, <kbd>⇧↑</kbd> |
| Select all files or commits | <kbd>⌘A</kbd> |
| Copy the path, the ID, the message, the name, or the command | <kbd>⌘C</kbd> |

These keys depend on the page:

| Page | <kbd>Return</kbd> | <kbd>Delete</kbd> |
| --- | --- | --- |
| **Changes** | Moves to the difference. <kbd>Esc</kbd> returns to the list. | Discards the changes |
| **History** | Moves to the details of the commit | |
| **Worktrees** | Opens the worktree | Removes the worktree |
| **Stashes** | Applies the stash | Deletes the stash |
| **Undo history** | Does what the button of the row says | |

On the page **Changes**, <kbd>Space</kbd> stages or unstages the selected files.

To reach a control without the pointer, press <kbd>Tab</kbd>.
To close a dialog, press <kbd>Esc</kbd>.
