<div align="center">

<img src="docs/images/icon.png" alt="" width="112">

# Nenrin

**A Git client that shows its commands and can undo your mistakes**

[![CI](https://github.com/seijikohara/nenrin/actions/workflows/ci.yml/badge.svg?branch=develop)](https://github.com/seijikohara/nenrin/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/seijikohara/nenrin?label=release)](https://github.com/seijikohara/nenrin/releases/latest)
[![License](https://img.shields.io/github/license/seijikohara/nenrin)](LICENSE)

[Install](#install) | [User guide](docs/guide.md) | [Contribute](CONTRIBUTING.md)

</div>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/changes-dark.png">
  <img src="docs/images/changes-light.png" alt="The page Changes with staged files, the difference of a file, a commit message, and the latest Git command at the bottom">
</picture>

Nenrin is a Git client for Macs with Apple silicon. Its name is the Japanese word 年輪, the rings that record the history of a tree.
It is a native app, written in Rust. [GPUI](https://gpui.rs) draws the window on the GPU.

- **Undo:** <kbd>⌘Z</kbd> reverses a commit, a merge, a rebase, a reset, a deleted branch, or discarded changes. A page lists the last 100 operations. The guide shows [what Nenrin can undo](docs/guide.md#what-nenrin-can-undo).
- **Visible commands:** The bottom of the window shows the Git commands of the latest operation. You can copy each command and run it in a terminal.
- **All worktrees in one window:** One page shows the changes, the conflicts, and the unpushed commits of each worktree. It also marks the worktrees whose work is complete.
- **Precise commits:** Stage, unstage, or discard files, hunks, or single lines. Hide the changes of spaces to find the real changes.
- **History:** A graph shows all branches. Search the messages, the paths, or the changed text, and see who changed each line.
- **Your own Git:** Nenrin runs the Git of your Mac with your configuration, hooks, and credential helpers. It stores no password and contains no telemetry.

## Install

You need a Mac with Apple silicon and macOS 14 or later.
Nenrin does not support Macs with an Intel processor.
Development and tests use macOS 26. Earlier versions are untested.

Nenrin also needs Git 2.38 or later. To check your Mac, run `git --version` in a terminal.
If the command reports an error or an earlier version, run `xcode-select --install`, or install Git with [Homebrew](https://formulae.brew.sh/formula/git).

### Install with Homebrew

1. Run this command:

   ```sh
   brew install --cask seijikohara/tap/nenrin
   ```

2. [Approve the app](#approve-the-app).

To update the app, run `brew upgrade --cask nenrin`.
The cask contains a new release within one day.

To remove the app, run `brew uninstall --cask nenrin`.
With the option `--zap`, Homebrew also removes your settings, the list of your repositories, and the messages that no commit contains yet.
Your repositories stay. Each one keeps its [undo records](docs/guide.md#what-nenrin-stores) in its Git folder.

For the nightly build, use the cask `seijikohara/tap/nenrin@nightly` instead.
It contains the latest commit of the `develop` branch.
A nightly build has no version for Homebrew, so `brew upgrade` skips it unless you name the cask.
You can install only one of the two casks.

### Install without Homebrew

1. Download one of these builds:

   | Build | Content | Download |
   | --- | --- | --- |
   | Release | The latest release, from the `main` branch | [`Nenrin-arm64.zip`](https://github.com/seijikohara/nenrin/releases/latest/download/Nenrin-arm64.zip) |
   | Nightly | The latest commit of the `develop` branch | [`Nenrin-nightly-arm64.zip`](https://github.com/seijikohara/nenrin/releases/download/nightly/Nenrin-nightly-arm64.zip) |

2. Open the archive, and move **Nenrin** to the **Applications** folder.
3. [Approve the app](#approve-the-app).

To update the app, repeat these steps. Nenrin does not update itself.

### Approve the app

Apple has not notarized Nenrin, so macOS blocks the first start.
Notarization needs a paid Apple Developer account, which this project does not have.
Approve the app only if you trust this repository:

1. Open **Nenrin**. In the warning, select **Done**, not **Move to Trash**.
2. Open **System Settings**, and select **Privacy & Security**.
3. Scroll down to **Security**, and select **Open Anyway** next to the message about Nenrin. The button disappears about one hour after step 1.
4. Enter your login password.

macOS asks again after each update, because it cannot recognize two builds as the same app.
[Apple describes these steps](https://support.apple.com/en-us/102445) in more detail.

### Verify the download

GitHub signs a record of the origin of each build.
To make sure that this repository produced your download, run this command before you open the archive:

```sh
gh attestation verify Nenrin-arm64.zip --repo seijikohara/nenrin
```

For the nightly build, use the name of its archive.
If the command reports an error, delete the archive and download it again.

## First steps

Click **Open…** and select the folder of a repository, or drop the folder on the window.
You can then use these commands:

| Goal | Action |
| --- | --- |
| Commit your changes | Press <kbd>⌘1</kbd>, stage the files with <kbd>Space</kbd>, write a message, and press <kbd>⌘↩</kbd> |
| Commit a part of a file | Select the lines in the difference, and click **Stage lines** |
| Undo the latest operation | Press <kbd>⌘Z</kbd> |
| Switch to another branch | Press <kbd>⌘B</kbd>, and enter a part of its name |
| Get and send commits | Click **Pull** or **Push** |
| Find a commit | Press <kbd>⌘2</kbd> and <kbd>⌘F</kbd>, and enter a word |
| See the state of all worktrees | Press <kbd>⌘3</kbd> |
| Find a command | Press <kbd>⌘K</kbd> |

macOS can ask whether Nenrin may use the folder of a repository, such as **Documents**. Select **Allow**.

The [user guide](docs/guide.md) explains all pages, the settings, and all keyboard shortcuts.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/worktrees-dark.png">
  <img src="docs/images/worktrees-light.png" alt="The page Worktrees with five worktrees, two of which are finished">
</picture>

## Performance

| Measurement | Value |
| --- | --- |
| Memory with an open repository | 27 MB |
| CPU time in 10 minutes without use | 0.01 seconds |
| Size of the app | 29 MB |

The values come from a release build on December 31, 2026. These conditions apply:

- **Mac:** Apple M2 Pro with 32 GB of memory and macOS 26.7.5.
- **Memory:** The physical footprint that the command `footprint` reports.
- **Repository:** The repository of Homebrew with 55,062 commits. The display slept during the measurement.

These times come from the same repository. The test program contains no window:

| Measurement | Time |
| --- | --- |
| Read the complete history | 0.6 s |
| Calculate the graph of this history | 9 ms |
| Read the status of the files | 0.1 s |

## Limits

- **Operations without undo:** Nenrin cannot undo a push, a change of a remote or a worktree, or the steps **Continue**, **Skip**, and **Abort**. The [guide](docs/guide.md#what-nenrin-can-undo) contains the complete list.
- **Content without undo:** An undo does not restore the content of submodules, the reflog, or the extended attributes of files.
- **Merges with conflicts:** An undo cannot restore what you discard or reset during an interrupted merge or rebase. Nenrin asks first. Merges and rebases from other apps have no undo.
- **Forced quit:** Nenrin can restore the state before an operation that the app did not finish. The restore can also replace changes that you make to the same files before Nenrin starts again.
- **Ignored files:** Git can move a new file into a folder that the other branch renamed. If an ignored file is already there, Git replaces it. An undo does not restore this ignored file.
- **Conflicts:** Nenrin shows the versions of each conflict, and you select from them. To write another text, open the file in an editor.
- **Finished worktrees:** Nenrin cannot tell a new branch from a branch that a fast-forward merged. The command for all finished worktrees skips both.
- **First commit:** You can reorder, combine, and remove commits, but not the first commit of a repository.
- **Patches:** Nenrin shows an interrupted `git am` as a rebase.
- **Graph:** The graph shows at most 10 lines beside each other.
- **Large files:** Lines have no syntax colors in files over 1 MiB. Nenrin does not show changes over 20,000 lines or 8 MiB.
- **Trust:** Open only repositories that you trust. Git runs the programs that the settings of a repository name, such as filters and hooks.
- **Submodules:** Nenrin does not update submodules by itself. Use the command **Update submodules**. With the setting `submodule.recurse=true`, a push also sends the commits of the submodules.
- **Git LFS:** Nenrin shows the size of a file in Git LFS instead of its lines, and stages only the whole file. After `git lfs prune`, an undo cannot restore the discarded content of the file.
- **Own servers:** Links to GitLab, Bitbucket, and GitHub Enterprise on your own server are untested.
- **Languages:** The app is available only in English.
- **Not included:** Nenrin does not show or manage pull requests and issues. It can open the web page for a new pull request.

## Prior art

| Project | Idea |
| --- | --- |
| [Fork](https://git-fork.com) | A fast native window with the graph, the changes, and an editor for a rebase |
| [Sourcetree](https://www.sourcetreeapp.com) | A sidebar with branches, remotes, tags, and stashes, and staging of single lines |

Nenrin is an independent project. It contains no code from these products.

## License

Nenrin uses the [MIT license](LICENSE).
The app bundle contains the licenses of all dependencies in `Contents/Resources/ThirdPartyLicenses.txt`.
