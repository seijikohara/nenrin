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
| Remove the app, your settings, the list of your repositories, and the commit messages without a commit | `brew uninstall --zap --cask nenrin` |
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
- **Large files:** Lines have no syntax colors in files over 1 MiB. Nenrin does not show changes over 20,000 lines or 8 MiB. You can edit the result of a conflict in files up to 1 MiB.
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

- **Nenrin:** [MIT license](LICENSE)
- **Dependencies:** The app contains the licenses in `Contents/Resources/ThirdPartyLicenses.txt`.
