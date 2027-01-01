<div align="center">

<img src="docs/images/icon.png" alt="Icon of Nenrin" width="112">

# Nenrin

**Nenrin is a Git client that shows its commands and can undo your mistakes**

[![CI](https://github.com/seijikohara/nenrin/actions/workflows/ci.yml/badge.svg?branch=develop)](https://github.com/seijikohara/nenrin/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/seijikohara/nenrin?label=release)](https://github.com/seijikohara/nenrin/releases/latest)
[![License](https://img.shields.io/github/license/seijikohara/nenrin)](LICENSE)

[Install](#install) | [First steps](#first-steps) | [Performance](#performance) | [Limits](#limits) | [User guide](docs/guide.md) | [Contribute](CONTRIBUTING.md)

</div>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/changes-dark.png">
  <img src="docs/images/changes-light.png" alt="The page Changes with two staged files and four other changed files. The right side shows the difference of the file moon.rs. The field at the lower left contains a commit message. The bar at the bottom shows the latest Git command.">
</picture>

Nenrin is a Git client for Macs with Apple silicon.

- **Undo:** <kbd>⌘Z</kbd> reverses a commit, a merge, a rebase, a reset, a deleted branch, or discarded changes. A page lists the last 100 operations, and the guide shows [what Nenrin can undo](docs/guide.md#what-nenrin-can-undo).
- **Restore after a forced quit:** If the app stops during an operation, Nenrin can restore the state before the operation when you open the repository again. A dialog first lists the branches, the deleted files, the changed files, and the stashes.
- **Visible commands:** The bottom of the window shows the Git commands of the latest operation. You can copy each command and run the command in a terminal.
- **All worktrees in one window:** One page shows the changes, the conflicts, and the unpushed commits of each worktree. The page also marks the worktrees whose work is complete.
- **Commits of single lines:** Stage, unstage, or discard files, hunks, or single lines. To find the other changes, hide the changes of spaces.
- **Conflicts:** Select a version for each conflict, or write the result in the window.
- **History:** A graph shows all branches. You can search the messages, the paths, or the changed text, and see who changed each line.
- **One window:** Nenrin runs only once, and opens its window with the [last position and size](docs/guide.md#start-the-app).
- **Your own Git:** Nenrin runs the Git of your Mac with your configuration, hooks, and credential helpers.
- **Privacy:** Nenrin stores no password and contains no telemetry.

The name is the Japanese word 年輪, the rings that record the history of a tree.

## Install

| Requirement | Value |
| --- | --- |
| Mac | Apple silicon. Nenrin does not support an Intel processor. |
| macOS | 14 or later. Development and tests use macOS 26, and earlier versions are untested. |
| Git | 2.38 or later. To see the version, run `git --version`. If Git is missing or older, run `xcode-select --install`, or install [Git with Homebrew](https://formulae.brew.sh/formula/git). |

### Install with Homebrew

1. Run the command:

   ```sh
   brew install --cask seijikohara/tap/nenrin
   ```

2. [Approve the app](#approve-the-app).

| Task | Command |
| --- | --- |
| Update the app | `brew upgrade --cask nenrin` |
| Remove the app | `brew uninstall --cask nenrin` |
| Remove the app, your settings, the list of your repositories, and your unfinished commit messages and conflict results | `brew uninstall --zap --cask nenrin` |
| Install the nightly build | `brew install --cask seijikohara/tap/nenrin@nightly` |
| Update the nightly build | `brew upgrade --cask nenrin@nightly` |

- **Release:** The cask contains a new release within one day.
- **Nightly build:** The build contains the latest commit of the `develop` branch. `brew upgrade` skips the build unless you name the cask, because the build has no version.
- **One cask:** You can install only one of the two casks at the same time.
- **Your repositories:** Homebrew never removes a repository. Each repository keeps its [undo records](docs/guide.md#what-nenrin-stores) in its Git folder.

### Install without Homebrew

1. Download a build:

   | Build | Content | Download |
   | --- | --- | --- |
   | Release | The latest release, from the `main` branch | [`Nenrin-arm64.zip`](https://github.com/seijikohara/nenrin/releases/latest/download/Nenrin-arm64.zip) |
   | Nightly | The latest commit of the `develop` branch | [`Nenrin-nightly-arm64.zip`](https://github.com/seijikohara/nenrin/releases/download/nightly/Nenrin-nightly-arm64.zip) |

2. Open the archive.
3. Move **Nenrin** to the **Applications** folder.
4. [Approve the app](#approve-the-app).

> [!NOTE]
> Nenrin does not update itself. To update the app, repeat the steps.

### Approve the app

macOS blocks the first start of Nenrin, because Apple has not notarized the app.

- **Reason:** The notarization needs a paid Apple Developer account, which the project does not have.
- **Repetition:** macOS asks again after each update, because macOS cannot recognize two builds as the same app.

> [!IMPORTANT]
> Approve the app only if you trust the repository.

1. Open **Nenrin**. macOS shows a warning.
2. In the warning, select **Done**, not **Move to Trash**.
3. Open **System Settings** > **Privacy & Security**.
4. Under **Security**, select **Open Anyway** next to the message about Nenrin. The button disappears about one hour after step 1.
5. Enter your login password.

Apple describes the steps in [Safely open apps on your Mac](https://support.apple.com/en-us/102445).

### Verify the download

GitHub signs a record of the origin of each build.
Before you open the archive, run the command to make sure that the repository produced your download:

```sh
gh attestation verify Nenrin-arm64.zip --repo seijikohara/nenrin
```

- **Nightly build:** Use the name of the nightly archive, `Nenrin-nightly-arm64.zip`.
- **Error:** If the command reports an error, delete the archive, and download the archive again.

## First steps

To open a repository, click **Open…** and select its folder, or drop the folder on the window.

| Goal | Action |
| --- | --- |
| Commit your changes | Press <kbd>⌘1</kbd>, stage the files with <kbd>Space</kbd>, write a message, and press <kbd>⌘↩</kbd>. |
| Commit a part of a file | Select the lines in the difference, and click **Stage lines**. |
| Undo the latest operation | Press <kbd>⌘Z</kbd>. |
| Switch to another branch | Press <kbd>⌘B</kbd>, and enter a part of its name. |
| Get and send commits | Click **Pull** or **Push**. |
| Find a commit | Press <kbd>⌘2</kbd> and <kbd>⌘F</kbd>, and enter a word. |
| See the state of all worktrees | Press <kbd>⌘3</kbd>. |
| Find a command | Press <kbd>⌘K</kbd>. |

> [!NOTE]
> macOS can ask whether Nenrin may use the folder of a repository, such as **Documents**. Select **Allow**.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/worktrees-dark.png">
  <img src="docs/images/worktrees-light.png" alt="The page Worktrees with five worktrees. Two of the worktrees have the text “All changes are in origin/main”. The button “Remove 2 finished worktrees…” is above the list.">
</picture>

The [user guide](docs/guide.md) explains all pages, the settings, and all keyboard shortcuts.

## Performance

| Subject | Measurement | Value |
| --- | --- | --- |
| App with an open repository | Memory | 27 MB |
| App with an open repository | CPU time in 10 minutes without use | 0.01 s |
| App on the disk | Size | 32 MB |
| Repository with 55,062 commits | Time to read the complete history | 0.6 s |
| Repository with 55,062 commits | Time to calculate the graph of the history | 10 ms |
| Repository with 55,062 commits | Time to read the status of the files | 0.1 s |

<details>
<summary>Conditions of the measurement</summary>

- **Build:** A release build on January 1, 2027
- **Mac:** Apple M2 Pro with 32 GB of memory and macOS 26.7.5
- **Repository:** The repository of Homebrew with 55,062 commits, for all values
- **Memory:** The physical footprint that the command `footprint` reports
- **Display:** The display slept during the measurement of the app.
- **Times:** A test program without a window measured the three times. The table shows the median of five measurements.

</details>

## Limits

### Undo

- **Operations without undo:** Nenrin cannot undo a push, a change of a remote or a worktree, or the steps **Continue**, **Skip**, and **Abort**. The guide contains [the complete list](docs/guide.md#what-nenrin-can-undo).
- **Content without undo:** An undo does not restore the content of submodules, the reflog, or the extended attributes of files.
- **Interrupted operations:** An undo cannot restore what you discard or reset during an interrupted merge or rebase. Nenrin asks first.
- **Operations of other apps:** You cannot undo a merge or a rebase that another app started.
- **Forced quit:** Nenrin cannot distinguish an operation that the app did not finish from the work that you did before you opened the repository again. The restore removes both from the same branches and files. The dialog lists all changes, and a redo returns them until the next operation.
- **Forced quit during a commit or a reset:** Nenrin records no files for a commit and for a reset without **Hard**. The restore works only if you did not check out or create another commit.
- **Ignored files:** Git can move an added file into a folder that the other branch renamed. If the folder contains an ignored file with the same name, Git replaces the ignored file, and an undo does not restore the ignored file.

### Files

- **Syntax colors:** **Blame** shows a file over 1 MiB without syntax colors, because the analysis of a larger file needs several seconds.
- **Large changes:** Nenrin does not show changes over 20,000 lines or 8 MiB, because each line needs memory.
- **Large files with conflicts:** You can edit the result of a conflict in files up to 1 MiB, because Nenrin saves the text again after each pause.
- **Git LFS:** Nenrin shows the size of a file in Git LFS instead of its lines, and stages only the whole file. After `git lfs prune`, an undo cannot restore the discarded content of the file.

### Repositories and servers

- **Trust:** Open only repositories that you trust. Git runs the programs that the settings of a repository name, such as filters and hooks.
- **Submodules:** Nenrin does not update submodules by itself. Use the command **Update submodules**.
- **Push with submodules:** With the setting `submodule.recurse=true`, a push also sends the commits of the submodules.
- **Own servers:** Links to GitLab, Bitbucket, and GitHub Enterprise on your own server are untested.
- **Pull requests and issues:** Nenrin does not show or manage pull requests and issues. Nenrin can open the web page for a new pull request.
- **Languages:** The app is available only in English.

## Prior art

| Project | Idea |
| --- | --- |
| [Fork](https://git-fork.com) | A native window with the graph, the changes, and an editor for a rebase |
| [Sourcetree](https://www.sourcetreeapp.com) | A sidebar with branches, remotes, tags, and stashes, and staging of single lines |

Nenrin is an independent project and contains no code from the listed products.

## License

- **Nenrin:** [MIT license](LICENSE)
- **Dependencies:** The app contains the licenses in `Contents/Resources/ThirdPartyLicenses.txt`.
