//! Renders the window with an invented repository and saves the images.
//!
//! The example uses the headless renderer of GPUI, so it needs no permission to
//! record the screen. The images contain no data of this Mac.
//!
//! ```sh
//! cargo run --package nenrin --example screenshots -- docs/images
//! ```
//!
//! A name after the folder renders only the scenes whose names contain it. With
//! `--all`, the example also renders the states that the documentation does not
//! show. With `--smallest`, every scene uses the smallest window and the largest
//! text.

mod demo;

use std::{fs::File, io::BufWriter, path::Path, sync::Arc};

use anyhow::{Context as _, Result, ensure};
use gpui_kit::{
    Action, AnyWindowHandle, AppContext as _, Entity, HeadlessAppContext, Keystroke, Pixels,
    ScrollDelta, Size, Window, WindowAppearance, base::Root, point, px, size,
    test::TestWindowExt as _,
};
use image::{
    DynamicImage, RgbaImage,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use nenrin::{
    actions::{self, About, AddWorktree, CloneRepository, CreateTag, ManageRemotes, Rebase},
    assets::Assets,
    model::{Destination, Page},
    settings::{DiffLayout, Settings, Values},
    theme,
    ui::{Shell, dialogs},
};
use nenrin_git::{
    Control, MergeMode, Operation, PullMode, RemoteBranchName, Repository, testing::TestRepository,
};

use crate::demo::Demo;

const WINDOW: Size<Pixels> = size(px(1_280.), px(800.));
/// The smallest size that the app allows. Scenes with [`SMALL`] in the name use
/// it.
const SMALLEST_WINDOW: Size<Pixels> = size(px(960.), px(600.));
const SMALL: &str = "-small";
/// The largest size of the text in the settings.
const LARGEST_TEXT: u8 = 22;

/// The first row of the sidebar that moves.
const FIRST_ROW: usize = 5;
/// The distance to the other rows of the sidebar in a small window.
const SCROLLED: f32 = 300.;

/// Changes the window before the picture.
type Act = fn(&mut Scene<'_>) -> Result<()>;

/// A window with the repository.
struct Scene<'a> {
    cx: &'a mut HeadlessAppContext,
    window: AnyWindowHandle,
    shell: Entity<Shell>,
    /// Another repository, which disappears after the picture.
    other: Option<TestRepository>,
}

impl Scene<'_> {
    fn show(&mut self, destination: Destination) -> Result<()> {
        let shell = self.shell.clone();
        self.update(|window, cx| {
            shell.update(cx, |shell, cx| shell.show(&destination, window, cx));
        })
    }

    /// Presses keys, such as `cmd-k`.
    fn press(&mut self, keys: &'static str) -> Result<()> {
        for key in keys.split_whitespace() {
            let key = Keystroke::parse(key)?;
            self.update(|window, cx| {
                window.dispatch_keystroke(key, cx);
            })?;
        }
        Ok(())
    }

    /// Types text into the field with the focus.
    fn write(&mut self, text: &'static str) -> Result<()> {
        self.update(|window, cx| window.input(text, cx))
    }

    /// Shows a copy of the repository in another state.
    fn show_copy(&mut self, folder: &str) -> Result<()> {
        let home = std::env::home_dir().context("The folder exists")?;
        let root = home.join("Developer").join(folder).join("harbor");
        self.show(Destination::Repository(root))
    }

    /// Adds unusual states to the repository, and shows a page. `name` selects
    /// another folder beside the repository.
    fn show_unusual(&mut self, name: Option<&str>, page: Page) -> Result<()> {
        let repository = self.repository()?;
        demo::add_unusual_states(&repository)?;
        if let Some(name) = name {
            let folder = repository.root().with_file_name(name);
            self.show(Destination::Repository(folder))?;
        }
        self.show(Destination::Page(page))?;
        self.press("cmd-r")
    }

    /// Returns the open repository.
    fn repository(&self) -> Result<Repository> {
        let app = self.cx.app.borrow();
        let model = self.shell.read(&app).model();
        let model = model.context("The window shows a repository")?;
        Ok(model.read(&app).repository().clone())
    }

    /// Performs a command without a key.
    fn run(&mut self, action: impl Action) -> Result<()> {
        self.update(|window, cx| window.dispatch_action(Box::new(action), cx))
    }

    /// Opens the menu of a row in the sidebar.
    fn open_menu(&mut self, row: usize) -> Result<()> {
        // A small window shows only the first rows.
        self.update(|window, cx| {
            if window.try_find(("row", row)).is_none() {
                let distance = ScrollDelta::Pixels(point(px(0.), px(-SCROLLED)));
                window.scroll(("row", FIRST_ROW), distance, cx);
            }
        })?;
        self.update(|window, cx| window.right_click(("row", row), cx))
    }

    /// Shows the dialog after a server refused a push.
    fn reject_push(&mut self) -> Result<()> {
        let shell = self.shell.clone();
        self.update(|window, cx| {
            let Some(model) = shell.read(cx).model().cloned() else {
                return;
            };
            let operation = Operation::Push {
                branch: "feat/moon-phases".to_owned(),
                destination: RemoteBranchName {
                    remote: "origin".to_owned(),
                    branch: "main".to_owned(),
                },
                replaces: None,
            };
            dialogs::remotes::resolve_push(&model, &operation, window, cx);
        })
    }

    fn refuse_pull(&mut self) -> Result<()> {
        let shell = self.shell.clone();
        self.update(|window, cx| {
            let model = shell.read(cx).model().cloned();
            let snapshot = model.as_ref().and_then(|model| model.read(cx).snapshot());
            let pull = snapshot.map(|snapshot| snapshot.pull(PullMode::FastForward));
            if let (Some(model), Some(pull)) = (model, pull) {
                dialogs::remotes::resolve_pull(&model, &pull, window, cx);
            }
        })
    }

    /// Opens the menu of a commit in the history.
    fn open_commit_menu(&mut self, index: usize) -> Result<()> {
        self.show(Destination::Page(Page::History))?;
        // A small window shows the commit only after the selection reaches it.
        for _ in 0..index {
            self.press("down")?;
        }
        self.update(|window, cx| window.right_click(("commit", index), cx))
    }

    /// Opens a repository with many branches and long names.
    fn open_crowded_repository(&mut self, branches: usize) -> Result<()> {
        let test = TestRepository::new();
        let start = test.commit("feat: start").to_string();
        for number in 1..=branches {
            let branch = format!("feature/a-very-long-name-of-a-branch-that-never-ends-{number}");
            test.git(&["switch", "--quiet", "--create", &branch, &start]);
            test.commit(&format!(
                "feat: a long subject that explains every detail of the change number {number}\n\n\
                 See https://example.com/a/long/address/without/a/space/that/does/not/fit/{number} \
                 for the reasons."
            ));
            test.git(&["switch", "--quiet", "main"]);
            test.commit(&format!("feat: change number {number}"));
        }
        let folder = test.repository().root().to_owned();
        self.other = Some(test);
        self.show(Destination::Repository(folder))?;
        self.show(Destination::Page(Page::History))
    }

    /// Opens a repository in which the app ended during a merge.
    fn open_unfinished_repository(&mut self) -> Result<()> {
        let test = TestRepository::new();
        test.commit_file("src/tide.rs", "//! The tides.\n", "feat: start");
        test.git(&["switch", "--quiet", "--create", "feat/moon-phases"]);
        test.commit_file("src/moon.rs", "//! The moon.\n", "feat: add the moon");
        test.git(&["switch", "--quiet", "main"]);
        let repository = test.repository();
        let create = Operation::CreateBranch {
            name: "feat/moon-rise".to_owned(),
            start: "HEAD".to_owned(),
            switches: false,
        };
        repository.perform(&create, &Control::default()).result?;
        test.perform_unrecorded(&Operation::Merge {
            source: "feat/moon-phases".to_owned(),
            mode: MergeMode::Automatic,
            head: repository.head()?,
        });
        let folder = repository.root().to_owned();
        self.other = Some(test);
        self.show(Destination::Repository(folder))?;
        self.show(Destination::Page(Page::Undo))
    }

    /// Opens a repository with a changed file in Git LFS.
    fn open_lfs_repository(&mut self) -> Result<()> {
        let test = TestRepository::new();
        let pointer = |digit: &str, size: u32| {
            let hash = digit.repeat(64);
            format!("version https://git-lfs.github.com/spec/v1\noid sha256:{hash}\nsize {size}\n")
        };
        test.commit_file("maps/moon.tiff", &pointer("1", 18_400_000), "feat: start");
        test.write("maps/moon.tiff", pointer("2", 24_100_000));
        let folder = test.repository().root().to_owned();
        self.other = Some(test);
        self.show(Destination::Repository(folder))
    }

    /// Opens a repository with a conflict.
    fn open_conflict(&mut self) -> Result<()> {
        self.open_conflict_of("main", "feat/ten-samples")
    }

    /// Opens a repository with a conflict between branches whose names are too long for the
    /// buttons.
    fn open_conflict_with_long_names(&mut self) -> Result<()> {
        self.open_conflict_of(
            "release/2026.12-tide-tables-for-all-northern-harbors",
            "feat/calculate-ten-samples-in-each-hour-for-the-graph",
        )
    }

    /// Opens a repository with a conflict between two branches.
    fn open_conflict_of(&mut self, current: &str, incoming: &str) -> Result<()> {
        let test = TestRepository::new();
        let content = |step: &str| {
            format!(
                "//! The tide of a harbor.\n\n{}/// Returns the times of the samples.\n\
                 pub fn samples(hours: u32) -> impl Iterator<Item = f64> {{\n    \
                 let step = {step};\n    (0..).map(move |index| f64::from(index) * step)\n        \
                 .take_while(move |&time| time < f64::from(hours))\n}}\n",
                "/// The names of the harbors.\npub mod names {}\n\n".repeat(10),
            )
        };
        test.commit_file("src/tide.rs", &content("0.5"), "feat: start");
        test.git(&["switch", "--quiet", "--create", incoming]);
        test.commit_file("src/tide.rs", &content("0.1"), "fix: add samples");
        test.git(&["switch", "--quiet", "main"]);
        if current != "main" {
            test.git(&["switch", "--quiet", "--create", current]);
        }
        test.commit_file("src/tide.rs", &content("0.25"), "fix: add some samples");
        let merge = Operation::Merge {
            source: incoming.to_owned(),
            mode: MergeMode::Automatic,
            head: test.repository().head()?,
        };
        test.repository()
            .perform(&merge, &Control::default())
            .result?;
        self.show(Destination::Repository(test.repository().root().to_owned()))?;
        self.other = Some(test);
        Ok(())
    }

    /// Opens a repository with a conflict, and changes the text of its result.
    fn edit_conflict(&mut self) -> Result<()> {
        self.open_conflict()?;
        self.update(|window, cx| window.click("edit-result", cx))?;
        self.write("    // Four samples in each hour are sufficient.\n")
    }

    /// Opens a repository with patches from emails, the first of which has a conflict.
    fn open_patched_repository(&mut self) -> Result<TestRepository> {
        let test = TestRepository::new();
        test.commit_file("src/tide.rs", "const STEP: f64 = 0.5;\n", "feat: start");
        test.git(&["switch", "--quiet", "--create", "patches"]);
        test.commit_file(
            "src/tide.rs",
            "const STEP: f64 = 0.1;\n",
            "fix: calculate ten samples in each hour",
        );
        test.commit_file("src/moon.rs", "//! The moon.\n", "feat: add the moon");
        test.git(&["switch", "--quiet", "main"]);
        test.commit_file(
            "src/tide.rs",
            "const STEP: f64 = 0.25;\n",
            "fix: calculate four samples in each hour",
        );
        test.start_patches("main..patches");
        self.show(Destination::Repository(test.repository().root().to_owned()))?;
        Ok(test)
    }

    /// Copies two commits. An untracked file prevents the second one.
    fn refuse_commit(&mut self) -> Result<()> {
        let test = TestRepository::new();
        test.commit_file("src/tide.rs", "//! The tide.\n", "feat: start");
        test.git(&["switch", "--quiet", "--create", "feat/moon"]);
        test.commit_file("src/sun.rs", "//! The sun.\n", "feat: add the sun");
        test.commit_file("src/moon.rs", "//! The moon.\n", "feat: add the moon");
        test.git(&["switch", "--quiet", "main"]);
        test.write("src/moon.rs", "//! My moon.\n");
        self.show(Destination::Repository(test.repository().root().to_owned()))?;
        let copy = Operation::CherryPick {
            ids: ["feat/moon~1", "feat/moon"]
                .map(|name| test.tip(name))
                .into(),
            head: test.repository().head()?,
        };
        let model = self.shell.read(&self.cx.app.borrow()).model().cloned();
        let model = model.context("The window shows a repository")?;
        self.update(|_, cx| model.update(cx, |model, cx| model.perform(copy, cx)))?;
        self.other = Some(test);
        Ok(())
    }

    fn update(&mut self, act: impl FnOnce(&mut Window, &mut gpui_kit::App)) -> Result<()> {
        self.cx.update_window(self.window, |_, window, cx| {
            window.draw(cx).clear(cx);
            act(window, cx);
        })?;
        self.cx.run_until_parked();
        Ok(())
    }
}

/// The pictures of the documentation.
const DOCUMENTED: &[(&str, Act)] = &[
    ("changes", |scene| {
        // The empty message gets the focus.
        scene.press("end cmd-enter")?;
        scene.write("fix: calculate the age of the moon before 2000")
    }),
    ("history", |scene| {
        scene.show(Destination::Page(Page::History))
    }),
    ("worktrees", |scene| {
        scene.show(Destination::Page(Page::Worktrees))
    }),
    ("undo", |scene| scene.show(Destination::Page(Page::Undo))),
];

/// Other states that show problems of the layout.
const OTHER: &[(&str, Act)] = &[
    ("other-changes-message", |scene| {
        scene.press("cmd-enter")?;
        scene.write(
            "feat: show the age of the moon, the lit part, and the next full moon in the table\n\n\
             The table reads the harbor.\nIt has one more column.\nThe width is the same.",
        )
    }),
    ("other-changes-several", |scene| scene.press("cmd-a")),
    ("other-changes-filter", |scene| {
        scene.press("cmd-f")?;
        scene.write("moon")
    }),
    ("other-changes-hover", |scene| {
        scene.press("end")?;
        scene.update(|window, cx| window.hover(("file", 4_usize), cx))
    }),
    ("other-changes-menu", |scene| {
        scene.update(|window, cx| window.right_click(("file", 4_usize), cx))
    }),
    ("other-changes-spaces", |scene| {
        scene.press("end")?;
        scene.update(|_, cx| {
            Settings::update(cx, |values| {
                values.ignores_spaces = true;
                values.diff_layout = DiffLayout::Split;
            });
        })
    }),
    ("other-changes-text", |scene| {
        scene.press("cmd-= cmd-= cmd-= end")
    }),
    ("other-changes-rebase", |scene| {
        scene.show_copy(demo::REBASE_FOLDER)?;
        scene.press("down")
    }),
    ("other-changes-deleted", |scene| {
        scene.show_copy(demo::REBASE_FOLDER)
    }),
    ("other-changes-lfs", |scene| scene.open_lfs_repository()),
    ("other-changes-patch-conflict", |scene| {
        scene.other = Some(scene.open_patched_repository()?);
        Ok(())
    }),
    ("other-changes-conflict-small", |scene| {
        scene.open_conflict()
    }),
    ("other-changes-conflict-names-small", |scene| {
        scene.open_conflict_with_long_names()
    }),
    ("other-changes-conflict-edit", |scene| scene.edit_conflict()),
    ("other-changes-conflict-save-small", |scene| {
        scene.edit_conflict()?;
        scene.press("cmd-s")
    }),
    ("other-changes-conflict-names", |scene| {
        scene.open_conflict_with_long_names()
    }),
    ("other-changes-conflict-kept-small", |scene| {
        scene.edit_conflict()?;
        // Another app resolves the conflict.
        let test = scene.other.as_ref().context("The repository is open")?;
        test.git(&["add", "src/tide.rs"]);
        scene.press("cmd-r")
    }),
    ("other-changes-commit-refused-small", |scene| {
        scene.refuse_commit()
    }),
    ("other-changes-patch-refused", |scene| {
        let test = scene.open_patched_repository()?;
        test.git(&["checkout", "HEAD", "--", "src/tide.rs"]);
        scene.other = Some(test);
        scene.press("cmd-r")
    }),
    ("other-changes-clean", |scene| {
        scene.show_copy(demo::CLEAN_FOLDER)
    }),
    ("other-stashes", |scene| {
        scene.show(Destination::Page(Page::Stashes))
    }),
    ("other-history-search", |scene| {
        scene.show(Destination::Page(Page::History))?;
        scene.press("cmd-f d e g r e e s enter")
    }),
    ("other-history-nothing", |scene| {
        scene.show(Destination::Page(Page::History))?;
        scene.press("cmd-f x y z enter")
    }),
    ("other-history-expanded", |scene| {
        scene.show(Destination::Page(Page::History))?;
        scene.press("down down down enter enter")
    }),
    ("other-history-compare", |scene| {
        scene.show(Destination::Page(Page::History))?;
        scene.press("shift-down")
    }),
    ("other-history-many", |scene| {
        scene.show(Destination::Page(Page::History))?;
        scene.press("cmd-a")
    }),
    ("other-history-file", |scene| {
        scene.show(Destination::FileHistory("src/moon.rs".into()))
    }),
    ("other-history-blame", |scene| {
        scene.show(Destination::Blame("src/tide.rs".into(), None))
    }),
    ("other-history-blame-commit", |scene| {
        scene.show(Destination::Blame("src/tide.rs".into(), None))?;
        scene.press("down down down down down")
    }),
    ("other-history-menu", |scene| scene.open_commit_menu(3)),
    ("other-history-reset", |scene| {
        scene.open_commit_menu(3)?;
        // The command before the last one.
        scene.press("up up enter")
    }),
    ("other-history-rebase", |scene| {
        scene.open_commit_menu(8)?;
        scene.press("up enter")?;
        scene.press("home down d down f down down s")
    }),
    ("other-history-rebase-merge", |scene| {
        scene.open_commit_menu(18)?;
        scene.press("up enter")?;
        scene.press("home s")
    }),
    ("other-history-crowded-small", |scene| {
        scene.open_crowded_repository(14)?;
        scene.press("down")
    }),
    ("other-history-lanes", |scene| {
        scene.open_crowded_repository(40)?;
        scene.press("end up")
    }),
    ("other-history-blame-small", |scene| {
        scene.show(Destination::Blame("src/tide.rs".into(), None))?;
        scene.press("down")
    }),
    ("other-history-wide", |scene| {
        scene.show(Destination::Page(Page::History))?;
        scene.press("alt-cmd-s")
    }),
    ("other-history-reword", |scene| {
        scene.open_commit_menu(8)?;
        scene.press("up enter")?;
        scene.press("r")
    }),
    ("other-history-large-text", |scene| {
        scene.show(Destination::Page(Page::History))?;
        scene.press("cmd-= cmd-= cmd-=")
    }),
    ("other-commands", |scene| scene.press("cmd-k")),
    ("other-branches", |scene| scene.press("cmd-b")),
    ("other-repositories", |scene| scene.press("cmd-o")),
    ("other-new-branch", |scene| scene.press("shift-cmd-n")),
    ("other-new-branch-taken", |scene| {
        scene.press("shift-cmd-n")?;
        scene.update(|window, cx| window.input("main", cx))
    }),
    ("other-new-tag", |scene| scene.run(CreateTag)),
    ("other-merge", |scene| {
        scene.press("shift-cmd-m enter down down enter")
    }),
    ("other-merge-merged", |scene| {
        scene.press("shift-cmd-m enter down enter")
    }),
    ("other-merge-list", |scene| scene.press("shift-cmd-m enter")),
    ("other-rebase", |scene| scene.run(Rebase)),
    ("other-remotes", |scene| scene.run(ManageRemotes)),
    ("other-remotes-add", |scene| {
        scene.run(ManageRemotes)?;
        scene.update(|window, cx| window.click("add-remote", cx))
    }),
    ("other-remotes-remove", |scene| {
        scene.run(ManageRemotes)?;
        scene.update(|window, cx| window.click("remove", cx))
    }),
    ("other-rejection", |scene| scene.reject_push()),
    ("other-rejection-replace", |scene| {
        scene.reject_push()?;
        scene.update(|window, cx| window.click("Replace the remote branch", cx))
    }),
    ("other-pull", |scene| scene.refuse_pull()),
    ("other-clone", |scene| {
        scene.run(CloneRepository)?;
        scene.update(|window, cx| window.input("git@github.com:harbor-tides/buoys.git", cx))
    }),
    ("other-clone-failed", |scene| {
        scene.run(CloneRepository)?;
        scene.update(|window, cx| {
            window.input("/missing/buoys.git", cx);
            window.press("enter", cx);
        })
    }),
    ("other-settings", |scene| scene.press("cmd-,")),
    ("other-settings-git", |scene| {
        scene.press("cmd-, tab down enter")
    }),
    ("other-settings-differences", |scene| {
        scene.press("cmd-, tab down down enter")
    }),
    ("other-settings-search", |scene| {
        scene.press("cmd-,")?;
        scene.write("space")
    }),
    ("other-settings-text-small", |scene| {
        scene.press("cmd-= cmd-= cmd-= cmd-= cmd-= cmd-= cmd-, tab down enter")
    }),
    ("other-about", |scene| scene.run(About)),
    ("other-sidebar-keys", |scene| {
        scene.show(Destination::Page(Page::History))?;
        // The fields of the page and the buttons of the sections come before the pages.
        for _ in 0..8 {
            scene.press("shift-tab")?;
        }
        scene.press("down")
    }),
    ("other-menu-branch", |scene| scene.open_menu(12)),
    ("other-branch-rename", |scene| {
        scene.open_menu(12)?;
        scene.press("down down down down down down down enter")
    }),
    ("other-branch-upstream", |scene| {
        scene.open_menu(12)?;
        scene.press("down down down down down down down down enter")
    }),
    ("other-branch-delete-remote", |scene| {
        scene.open_menu(19)?;
        scene.press("up enter")
    }),
    ("other-menu-remote", |scene| scene.open_menu(17)),
    ("other-menu-remote-branch", |scene| scene.open_menu(19)),
    ("other-menu-tag", |scene| {
        // Closes the branches and the remotes, and opens the tags.
        for section in [6_usize, 7, 8] {
            scene.update(|window, cx| window.click(("row", section), cx))?;
        }
        scene.open_menu(9)
    }),
    ("other-large-text-rejection", |scene| {
        scene.press("cmd-= cmd-= cmd-=")?;
        scene.reject_push()
    }),
    ("other-large-text-settings", |scene| {
        scene.press("cmd-= cmd-= cmd-= cmd-,")
    }),
    ("other-large-text", |scene| scene.press("cmd-= cmd-= cmd-=")),
    ("other-new-worktree", |scene| {
        scene.update(|window, cx| window.dispatch_action(Box::new(AddWorktree), cx))
    }),
    ("other-stash-changes", |scene| scene.press("shift-cmd-s")),
    ("other-remove-worktree", |scene| {
        scene.show(Destination::Page(Page::Worktrees))?;
        scene.press("down backspace")
    }),
    ("other-remove-worktrees", |scene| {
        scene.show(Destination::Page(Page::Worktrees))?;
        scene.update(|window, cx| {
            window.click("remove-finished", cx);
        })
    }),
    ("other-worktree-states", |scene| {
        scene.show_unusual(None, Page::Worktrees)?;
        scene.press("cmd-r down down")
    }),
    ("other-stash-states", |scene| {
        scene.show_unusual(None, Page::Stashes)?;
        scene.press("down")
    }),
    ("other-undo-states", |scene| {
        scene.show(Destination::Page(Page::Undo))?;
        // Every image starts with the state that the previous one left.
        scene.press("shift-cmd-z shift-cmd-z shift-cmd-z cmd-z cmd-z down down")
    }),
    ("other-undo-interrupted", |scene| {
        scene.show_unusual(Some(demo::INTERRUPTED_WORKTREE), Page::Undo)
    }),
    ("other-undo-unfinished", |scene| {
        scene.open_unfinished_repository()
    }),
    ("other-undo-restore", |scene| {
        scene.open_unfinished_repository()?;
        scene.press("cmd-z")
    }),
    ("other-empty-worktrees", |scene| {
        scene.show_unusual(Some(demo::NEW_REPOSITORY), Page::Worktrees)
    }),
    ("other-empty-stashes", |scene| {
        scene.show_unusual(Some(demo::NEW_REPOSITORY), Page::Stashes)
    }),
    ("other-empty-undo", |scene| {
        scene.show_unusual(Some(demo::NEW_REPOSITORY), Page::Undo)
    }),
    ("other-worktrees-small", |scene| {
        scene.show_unusual(None, Page::Worktrees)?;
        scene.press("cmd-= cmd-=")
    }),
    ("other-stashes-small", |scene| {
        scene.show_unusual(None, Page::Stashes)?;
        scene.press("cmd-= cmd-=")
    }),
    ("other-undo-small", |scene| {
        scene.show(Destination::Page(Page::Undo))?;
        scene.press("end cmd-= cmd-=")
    }),
];

fn main() -> Result<()> {
    let mut arguments = std::env::args().skip(1);
    let folder = arguments.next().context("Pass the folder for the images")?;
    let arguments: Vec<String> = arguments.collect();
    let (options, names): (Vec<_>, Vec<_>) = arguments
        .into_iter()
        .partition(|argument| argument.starts_with("--"));
    let has_all = options.iter().any(|option| option == "--all");
    let is_smallest = options.iter().any(|option| option == "--smallest");

    let home = tempfile::tempdir()?;
    let home = home.path().canonicalize()?;
    // SAFETY: the program has no other threads yet.
    unsafe { std::env::set_var("HOME", &home) };
    let demo = demo::create(&home)?;
    let mut scenes: Vec<_> = DOCUMENTED.iter().collect();
    if has_all || !names.is_empty() {
        scenes.extend(OTHER);
    }
    let mut count = 0;
    for (name, act) in scenes {
        if !names.is_empty() && !names.iter().any(|part| name.contains(part.as_str())) {
            continue;
        }
        for (suffix, appearance) in [
            ("light", WindowAppearance::Light),
            ("dark", WindowAppearance::Dark),
        ] {
            let size = if is_smallest || name.contains(SMALL) {
                SMALLEST_WINDOW
            } else {
                WINDOW
            };
            let text_size = is_smallest.then_some(LARGEST_TEXT);
            let name = format!("{name}-{suffix}");
            let image = render(Some(&demo), size, text_size, appearance, *act)
                .with_context(|| format!("Failed to render {name}"))?;
            save(Path::new(&folder), &name, image)?;
            count += 1;
        }
    }
    if has_all {
        let image = render(None, WINDOW, None, WindowAppearance::Light, |_| Ok(()))?;
        save(Path::new(&folder), "other-welcome-light", image)?;
    }
    ensure!(count > 0, "No scene has this name");
    Ok(())
}

/// Opens the window, performs the steps, and returns the image.
fn render(
    demo: Option<&Demo>,
    size: Size<Pixels>,
    text_size: Option<u8>,
    appearance: WindowAppearance,
    act: Act,
) -> Result<RgbaImage> {
    let text_system = gpui_kit::platform::current_platform(true).text_system();
    let mut cx = HeadlessAppContext::with_platform(text_system, Arc::new(Assets), || {
        gpui_kit::platform::current_headless_renderer()
    });
    // The window waits for real Git processes.
    cx.allow_parking();
    let repositories = |demo: &Demo| {
        let folder = demo.repository.root().parent().map(Path::to_owned);
        let folder = folder.unwrap_or_default();
        let others = demo::OTHER_REPOSITORIES.map(|name| folder.join(name));
        [vec![demo.repository.root().to_owned()], others.into()].concat()
    };
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::init(cx);
        let mut values = Values {
            repositories: demo.map(repositories).unwrap_or_default(),
            ..Values::default()
        };
        values.text_size = text_size.unwrap_or(values.text_size);
        Settings::temporary(values, cx);
        actions::init(cx);
        cx.set_reduce_motion(true);
    });
    let git = demo.map_or_else(nenrin_git::testing::git, |demo| demo.git.clone());
    let mut shell = None;
    let window = cx.open_window(size, |window, cx| {
        let view = cx.new(|cx| Shell::new(Some(git), window, cx));
        shell = Some(view.clone());
        cx.new(|cx| Root::new(view, window, cx))
    })?;
    cx.run_until_parked();
    // GPUI announces the appearance of a new window, which selects the theme.
    cx.update(|cx| theme::apply(appearance, cx));
    let mut scene = Scene {
        cx: &mut cx,
        window: window.into(),
        shell: shell.context("The window has a content")?,
        other: None,
    };
    act(&mut scene)?;
    // A part of the layout needs the size from the previous drawing.
    for _ in 0..3 {
        scene.update(|_, _| {})?;
    }
    cx.capture_screenshot(window.into())
}

fn save(folder: &Path, name: &str, image: RgbaImage) -> Result<()> {
    let path = folder.join(format!("{name}.png"));
    let file = BufWriter::new(File::create(&path)?);
    // The window is opaque, so the image needs no transparency.
    let image = DynamicImage::from(DynamicImage::from(image).into_rgb8());
    image.write_with_encoder(PngEncoder::new_with_quality(
        file,
        CompressionType::Best,
        FilterType::Adaptive,
    ))?;
    println!("{}", path.display());
    Ok(())
}
