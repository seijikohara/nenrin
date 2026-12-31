# Contribute to Nenrin

The document is for Rust developers who want to change Nenrin.

- **Language:** Nenrin is a native macOS app, written in Rust.
- **User interface:** [GPUI](https://gpui.rs) draws the window on the GPU.
- **Git:** The app runs the Git executable of the Mac and contains no Git library.
- **Data:** The app keeps the settings as JSON in the user defaults of macOS, and the unsaved texts and the undo records in JSON files.

## Build from source

You need [rustup](https://rustup.rs) and the Xcode Command Line Tools, which contain Git. `rust-toolchain.toml` selects the Rust version.

| Task | Command |
| --- | --- |
| Run the app | `cargo run --release` |
| Build `target/bundle/Nenrin.app` | `script/bundle` |
| Run the tests | `cargo test --workspace` |
| Run the linter | `cargo clippy --workspace --all-targets --all-features -- -D warnings` |
| Format the code | `cargo fmt --all` |
| Render the images of the documentation | `cargo run -p nenrin --example screenshots -- docs/images` |

- **Approval:** A build on your own Mac needs no approval.
- **Missing tools:** If the build fails with `xcrun: error: invalid active developer path`, run `xcode-select --install`.
- **Images:** The example `screenshots` renders the window with an invented repository, so the example does not record your screen.
- **More images:** With the option `--all`, the example also renders the states that the documentation does not show. Use another folder for the additional images.
- **Smallest window:** With the option `--smallest`, the example renders all states in the smallest window with the largest text. Use the images to find controls outside the window.

## Source code

The workspace has three crates:

| Crate | Content | Rule |
| --- | --- | --- |
| `crates/nenrin_git` | Runs Git, reads its output, and records the operations for the undo | No `unsafe` code, and no dependency on macOS or GPUI |
| `crates/nenrin_macos` | All calls to macOS, such as the dialog for passwords and the list of the installed editors | All `unsafe` code of the app |
| `crates/nenrin` | The app: window, pages, dialogs, and settings | Calls to macOS only through `nenrin_macos` |

An operation that can have an undo goes through the following steps:

```mermaid
flowchart TD
    request["The user starts an operation from the list in operation.rs"]
    seen{"seen.rs: Does the repository match the window?"}
    refuse["The operation changes nothing"]
    plan["plan.rs selects the Git commands and the parts that they can change"]
    before["snapshot.rs records the state before the operation"]
    unfinished["recovery.rs marks the operation as unfinished in the journal"]
    run["git.rs runs the commands"]
    waits{"interruption.rs: Does Git wait for the user?"}
    pending["journal.rs keeps the operation until the user completes or aborts it"]
    after["change.rs compares the states before and after the operation"]
    journal["journal.rs adds the operation to the list"]
    request --> seen
    seen -- No --> refuse
    seen -- Yes --> plan --> before --> unfinished --> run --> waits
    waits -- Yes --> pending
    waits -- No --> after --> journal
```

`perform.rs` controls the steps.

### Files that run Git

| Path | Content |
| --- | --- |
| `nenrin_git/src/git.rs` | Finds the Git executable, runs Git, and reports the progress |
| `nenrin_git/src/operation.rs` | Lists all changes that a user can make, with their names and commands |
| `nenrin_git/src/plan.rs` | Decides what an operation does in the current state, and which parts the operation can change |
| `nenrin_git/src/seen.rs` | Refuses an operation if the repository differs from the window |
| `nenrin_git/src/perform.rs` | Runs an operation and records the operation |
| `nenrin_git/src/invocation.rs` | Describes one run of Git, and writes the command for the user |
| `nenrin_git/src/interruption.rs` | Finds an operation that waits for the user |
| `nenrin_git/src/patches.rs` | Finds the state before another app started to apply patches |

### Files that contain the undo

| Path | Content |
| --- | --- |
| `nenrin_git/src/snapshot.rs` | Records the state of the branches, the index, and the files |
| `nenrin_git/src/change.rs` | Compares the states before and after an operation |
| `nenrin_git/src/journal.rs` | Reads and writes the file with the operations |
| `nenrin_git/src/stash.rs` | Lists the stashes, and deletes or adds one stash by its commit |
| `nenrin_git/src/recovery.rs` | Records the state that Nenrin finds after the app ended during an operation, and explains an unknown commit |
| `nenrin_git/src/undo.rs` | Checks the operation to undo or to repeat, and explains obstacles |
| `nenrin_git/src/preview.rs` | Lists the deleted, changed, and staged files and the moved branches, for the dialog before a restore |
| `nenrin_git/src/restore.rs` | Changes the repository back, and refuses to remove later work |

- **Proof:** An undo, a redo, and a restore delete or move only the parts that the record proves. Without a proof, the part stays, or Nenrin refuses the step with a reason.
- **No proof:** A text in the reflog, a similar name, and a close time prove nothing.
- **File:** The path had no file directly before the operation, or the list of the untracked files does not contain the path.
- **Branch:** The branch has the recorded commit, and no other worktree uses the branch. The current branch moves only together with its files.
- **Stash:** Exactly one stash contains the recorded changes, or the user selected the stash by its commit.

### Files that read a repository

| Path | Content |
| --- | --- |
| `nenrin_git/src/status.rs` | The changed files and the conflicts |
| `nenrin_git/src/diff.rs`, `raw_diff.rs`, `patch.rs` | The changed lines of a file, and patches for single lines |
| `nenrin_git/src/lfs.rs` | The pointers of files in Git LFS |
| `nenrin_git/src/log.rs`, `graph.rs`, `details.rs`, `blame.rs` | The commits, the graph, the details of a commit, and the origin of each line |
| `nenrin_git/src/refs.rs`, `worktree.rs` | The branches, tags, remotes, and worktrees, and the branches that other worktrees use |
| `nenrin_git/src/hosting.rs` | The web pages on GitHub, GitLab, and Bitbucket |

### Files that draw the app

| Path | Content |
| --- | --- |
| `nenrin/src/actions.rs` | The commands, the shortcuts, and the menus |
| `nenrin/src/model` | The state of the open repository, and the running operations |
| `nenrin/src/settings.rs` | The settings and the list of the repositories |
| `nenrin/src/drafts.rs` | The messages without a commit, and the results of conflicts that the user did not save |
| `nenrin/src/quit.rs` | The answer to macOS whether the app can quit |
| `nenrin/src/ui/pages` | One module for each page |
| `nenrin/src/ui/dialogs` | The dialogs with the options of an operation |
| `nenrin/src/ui/held_keys.rs` | The keys that must not start an operation: the repeats of a held key, and the keys for the rows behind a menu |
| `nenrin/src/ui/selection.rs` | The selected rows of a list, which stay selected after a change of the list |
| `nenrin/src/ui/shell.rs` | The window, which connects the pages, the sidebar, and the dialogs |

### Files that build and publish the app

| Path | Content |
| --- | --- |
| `crates/nenrin/examples/screenshots` | Renders the images of the documentation |
| `script/bundle` | Creates and signs the app bundle |
| `script/third-party-licenses` | Collects the licenses of the dependencies for the app bundle |
| `.github/workflows/ci.yml` | Checks each pull request and each commit on `develop` |
| `.github/workflows/build.yml` | Tests a commit, and builds the app bundle for `nightly.yml` and `release.yml` |
| `.github/workflows/nightly.yml` | Replaces the nightly build |
| `.github/workflows/release.yml` | Publishes a release |

### Rules for a change

- **Git does the work:** Change a repository only through the Git executable. Do not write to the folder `.git`, except to the folder `nenrin` in `.git`.
- **One list of operations:** Add each change of a repository to `Operation`, so that the app can show the command and record the change.
- **Undo first:** If an operation can have an undo, record all parts that the operation changes. An operation without undo that can lose work needs a dialog that names the missing undo.
- **Only what the user saw:** An operation contains the state that the window showed, such as the branch and its latest commit. `seen.rs` compares the state with the repository before the first change.
- **No loss of later work:** An undo must refuse to start if somebody changed the same part after the operation.
- **No password in the app:** Never store or log an answer that the user enters for Git or SSH.
- **Only temporary repositories in tests:** Use `TestRepository` from `nenrin_git/src/testing.rs`. A test must not read the repositories or the Git configuration of the developer.
- **Invented names in tests and images:** Never add real names, addresses, or repositories.
- **The item that the user sees:** A click can arrive after a change of the list and before the next drawing. Use the ID of the drawn item, and never the number of the row.
- **The same facts in the documentation:** If you change a label, a shortcut, or the undo of an operation, also change the [user guide](docs/guide.md).
- **A reason for each `unsafe` block:** Describe in a `SAFETY` comment why the call is correct.

## Components and dependencies

- **Components:** Build the window with the components of [GPUI Kit](https://gpui-kit.com). Create an own element only if GPUI Kit has no component with the function, and describe the reason in a comment.
- **Versions:** Keep each crate at its latest version. The command `cargo update --dry-run --verbose` lists the crates with a newer version.
- **Older versions:** If another crate needs an older version, write the reason above the entry in `Cargo.toml`.
- **Unused crates:** Remove each crate and each feature that the code does not use.

## Sign the app with your own certificate

By default, `script/bundle` creates an ad hoc signature, so macOS cannot recognize two builds as the same app.
Each build can need the access to your folders again.

A certificate from your own keychain gives your builds the same identity on your own Mac:

1. Open **Keychain Access**, and select **Keychain Access** > **Certificate Assistant** > **Create a Certificate**.
2. Enter a name, such as `Nenrin Development`.
3. Select the identity type **Self Signed Root**.
4. Select the certificate type **Code Signing**.
5. Run the script with the name of the certificate:

   ```sh
   CODESIGN_IDENTITY="Nenrin Development" script/bundle
   ```

> [!CAUTION]
> Never add a certificate or its private key to the repository.

## Branches

| Branch | Content | Effect of each new commit |
| --- | --- | --- |
| `develop` | The latest state. `develop` is the default branch. | A workflow replaces the prerelease `nightly`. |
| `main` | The released state | A workflow publishes a release with a new tag. |

To submit a change:

1. Create a branch from `develop`.
2. Write the commit messages in the format of [Conventional Commits](https://www.conventionalcommits.org).
3. Open a pull request to `develop`.
4. After the check succeeds, merge the pull request with **Squash and merge** or **Rebase and merge**.

## Publish a release

1. Open a pull request from `develop` to `main`:

   ```sh
   gh pr create --base main --head develop --title "Release" --body ""
   ```

2. After the check succeeds, merge the pull request with **Create a merge commit**.

The release workflow then tests the commit, builds the app, and creates the tag and the release.

- **Format of the tag:** `vYYYY.MM.DD-N`, for example `v2026.12.28-1`
- **Date:** The date in Japan at the start of the workflow
- **Number:** `N` counts the releases of the date and starts at 1.

| Situation | Action |
| --- | --- |
| You want to build the same commit again. | Run `gh workflow run release.yml --ref main`. The release gets the next number. |
| You want to update the cask before the daily update of the [Homebrew tap](https://github.com/seijikohara/homebrew-tap). | Run `gh workflow run update.yml --repo seijikohara/homebrew-tap`. |
| The release workflow fails. | Correct the cause, and run the workflow again. A failed workflow publishes no release. |
| The nightly workflow fails. | Correct the cause, and run the workflow again. The previous nightly build stays available. |

## Protected branches and tags

[Rulesets](https://github.com/seijikohara/nenrin/rules) protect the branches and the release tags.
The rules apply to everyone, including administrators.

| Ruleset | Target | Rules |
| --- | --- | --- |
| `develop` | `develop` | No deletion and no force push. A change needs a pull request, a successful check, and a linear history. |
| `main` | `main` | No deletion and no force push. A change needs a pull request, a successful check, and a merge commit. |
| `release tags` | `v*` | Nobody can move or delete a tag. |

The tag `nightly` has no protection, because each nightly build moves the tag.

## Write the documents

The [document standard](https://github.com/seijikohara/homebrew-tap/blob/main/docs/document-standard.md) applies to all apps of the Homebrew tap.
The most important rules:

- **Sentences:** Write one fact in each sentence, in the active voice, with at most 25 words.
- **Nouns:** Repeat the noun instead of a demonstrative such as `this` or `those`.
- **Facts:** State measured values and conditions. Do not state an opinion or a guess.
- **Form:** Prefer a list or a table to a long explanation.
- **README:** Describe what the app does for its user. Technical elements belong in `CONTRIBUTING.md`.
