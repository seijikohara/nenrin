//! The commands for changed files.

use std::path::Path;

use gpui_kit::{
    App, Context, Window,
    component::{
        WindowExt as _,
        menu::{PopupMenu, PopupMenuItem},
    },
};
use nenrin_git::{ChangeKind, InProgress, Operation, PatchTarget, Side};

use super::{
    ChangesPage,
    conflict::confirm_version,
    rows::{FileRow, Key, Mark, Section, paths},
};
use crate::{
    actions::{Confirm, Toggle},
    assets::IconName,
    format,
    model::Destination,
    ui::{
        dialogs::{self, Style},
        elements::copy,
        notices,
    },
};

/// A command that applies to one or more files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileCommand {
    Stage,
    Unstage,
    Discard,
}

impl FileCommand {
    pub const ALL: [Self; 3] = [Self::Stage, Self::Unstage, Self::Discard];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Stage => "Stage",
            Self::Unstage => "Unstage",
            Self::Discard => "Discard",
        }
    }

    pub const fn icon(self) -> IconName {
        match self {
            Self::Stage => IconName::Plus,
            Self::Unstage => IconName::Minus,
            Self::Discard => IconName::Undo2,
        }
    }

    /// Returns the section of the files that the command changes.
    pub const fn section(self) -> Section {
        match self {
            Self::Stage | Self::Discard => Section::Unstaged,
            Self::Unstage => Section::Staged,
        }
    }

    /// Returns the operation for all files that the command can change. `without_undo`
    /// is whether no undo can restore the discarded changes.
    pub fn operation(self, files: &[FileRow], without_undo: bool) -> Option<Operation> {
        let paths = paths(files, self.section());
        if paths.is_empty() {
            return None;
        }
        Some(match self {
            Self::Stage => Operation::Stage { paths },
            Self::Unstage => Operation::Unstage { paths },
            Self::Discard => Operation::Discard {
                paths,
                without_undo,
            },
        })
    }

    /// Returns the number of files that the command changes.
    pub fn count(self, files: &[FileRow]) -> usize {
        let section = self.section();
        files
            .iter()
            .filter(|file| file.key.section == section)
            .count()
    }

    /// Describes the command for several files, such as "Stage 2 files".
    pub fn label_for(self, count: usize) -> String {
        if count < 2 {
            self.label().to_owned()
        } else {
            format!("{} {}", self.label(), format::count(count, "file"))
        }
    }
}

impl ChangesPage {
    /// Runs a command for files. A command without a matching file does nothing.
    pub(super) fn run(
        &self,
        command: FileCommand,
        files: &[FileRow],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(operation) = command.operation(files, self.is_without_undo(cx)) {
            self.perform_or_ask(operation, window, cx);
        }
    }

    /// Returns whether an interrupted operation waits. The list of operations contains
    /// it only as a whole, so no undo can restore the work between its steps.
    pub(super) fn is_without_undo(&self, cx: &App) -> bool {
        let snapshot = self.model.read(cx).snapshot();
        snapshot.is_some_and(|snapshot| snapshot.status.step.is_some())
    }

    /// Performs an operation for files or lines. The app asks before work disappears that
    /// no undo can restore.
    pub(super) fn perform_or_ask(
        &self,
        operation: Operation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_loss = matches!(
            operation,
            Operation::Discard {
                without_undo: true,
                ..
            } | Operation::ApplyLines {
                target: PatchTarget::Discard,
                without_undo: true,
                ..
            }
        );
        let snapshot = self.model.read(cx).snapshot();
        let waiting = snapshot.and_then(|snapshot| snapshot.status.in_progress.as_ref());
        let Some(waiting) = waiting.filter(|_| is_loss).map(InProgress::name) else {
            return self.perform(operation, cx);
        };
        // The second click of a double click arrives before the next drawing.
        if window.has_active_dialog(cx) {
            return;
        }
        dialogs::confirm(
            Style::new(format!("{}?", operation.title()), "Discard").dangerous(),
            format!("The {waiting} is not complete, so an undo cannot restore what you discard."),
            operation,
            &self.model,
            window,
            cx,
        );
    }

    /// Stages the selected files, or unstages them if all of them are staged.
    pub(super) fn toggle(&mut self, _: &Toggle, window: &mut Window, cx: &mut Context<Self>) {
        if self.leaves_key_to_button(window, cx) {
            return;
        }
        let files = self.selected();
        let command = [FileCommand::Stage, FileCommand::Unstage]
            .into_iter()
            .find(|command| command.count(&files) > 0);
        match command {
            Some(command) => self.run(command, &files, window, cx),
            None if files.is_empty() => {}
            None => notices::inform(
                "The file has conflicts",
                "Select the versions, and mark the file as resolved.",
                window,
                cx,
            ),
        }
    }

    /// Returns whether a button in the list has the focus. The button then gets the key.
    fn leaves_key_to_button(&self, window: &Window, cx: &mut Context<Self>) -> bool {
        let has_button = !self.focus.is_focused(window);
        if has_button {
            cx.propagate();
        }
        has_button
    }

    pub(super) fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let files = self.selected();
        if FileCommand::Discard.count(&files) > 0 {
            self.run(FileCommand::Discard, &files, window, cx);
        } else if FileCommand::Unstage.count(&files) > 0 {
            notices::inform(
                "The change is staged",
                "Unstage the change before you discard it.",
                window,
                cx,
            );
        }
    }

    /// Moves the focus to the content of the selected file.
    pub(super) fn enter(&mut self, _: &Confirm, window: &mut Window, cx: &mut Context<Self>) {
        use gpui_kit::Focusable as _;
        if self.leaves_key_to_button(window, cx) {
            return;
        }
        let focus = match &self.conflict {
            Some(conflict) => conflict.focus_handle(cx),
            None if self.diff.read(cx).file().is_some() => self.diff.focus_handle(cx),
            None => return,
        };
        focus.focus(window, cx);
    }

    pub(super) fn copy_paths(files: &[FileRow], window: &mut Window, cx: &mut Context<Self>) {
        let paths: Vec<String> = files
            .iter()
            .map(|file| file.key.path.display().to_string())
            .collect();
        if !paths.is_empty() {
            copy(paths.join("\n"), path_noun(files.len()), window, cx);
        }
    }

    /// Selects the row below the pointer, and builds the menu for all selected
    /// files.
    pub(super) fn open_menu(
        &mut self,
        key: &Key,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PopupMenu {
        self.focus.focus(window, cx);
        // The file can be gone since the latest drawing.
        if !self.order.contains(key) {
            return menu;
        }
        if !self.selection.contains(key) {
            self.select(|selection, _| selection.select_for_menu(key.clone()), cx);
        }
        let files = self.selected();
        let menu = self.add_changes(menu, &files, cx);
        self.add_links(menu, &files, cx)
    }

    /// Adds the commands that change the repository.
    fn add_changes(&self, menu: PopupMenu, files: &[FileRow], cx: &mut Context<Self>) -> PopupMenu {
        let mut menu = menu;
        for command in FileCommand::ALL {
            let count = command.count(files);
            if count == 0 {
                continue;
            }
            let (this, files) = (cx.weak_entity(), files.to_vec());
            menu = menu.item(
                PopupMenuItem::new(command.label_for(count))
                    .icon(command.icon())
                    .on_click(move |_, window, cx| {
                        // The page can be gone.
                        let _ = this.update(cx, |this, cx| {
                            this.run(command, &files, window, cx);
                        });
                    }),
            );
        }
        let conflicts = paths(files, Section::Conflicts);
        if let Some(versions) = self.versions.as_ref().filter(|_| !conflicts.is_empty()) {
            let sides = [
                (versions.ours().to_owned(), Side::Ours),
                (versions.theirs(), Side::Theirs),
            ];
            let step = versions.step();
            for (name, side) in sides {
                let (model, paths) = (self.model.clone(), conflicts.clone());
                let label = format!("Use the version of {name}");
                menu = menu.item(PopupMenuItem::new(label).icon(IconName::GitMerge).on_click(
                    move |_, window, cx| {
                        confirm_version(paths.clone(), side, &name, step, &model, window, cx);
                    },
                ));
            }
        }
        menu.separator()
    }

    /// Adds the commands that show a file at another place.
    fn add_links(&self, menu: PopupMenu, files: &[FileRow], cx: &mut Context<Self>) -> PopupMenu {
        let [file] = files else {
            let files = files.to_vec();
            return menu.item(copy_item(files, cx));
        };
        let path = file.key.path.clone();
        let full_path = self.model.read(cx).repository().root().join(&path);
        let exists = full_path.symlink_metadata().is_ok();
        let is_new = matches!(
            file.mark,
            Mark::Change(ChangeKind::Untracked | ChangeKind::Added)
        );
        let is_untracked = file.mark == Mark::Change(ChangeKind::Untracked);
        let link = |label: &str, icon: IconName, destination: Destination| {
            let model = self.model.clone();
            PopupMenuItem::new(label.to_owned())
                .icon(icon)
                .on_click(move |_, _, cx| {
                    model.update(cx, |model, cx| model.show(destination.clone(), cx));
                })
        };
        let open = |act: fn(&Path, &mut gpui_kit::App)| {
            let full_path = full_path.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut gpui_kit::App| {
                act(&full_path, cx);
            }
        };
        menu.item(
            PopupMenuItem::new("Open")
                .icon(IconName::ExternalLink)
                .disabled(!exists)
                .on_click(open(|file, cx| cx.open_with_system(file))),
        )
        .item(
            PopupMenuItem::new("Show in Finder")
                .icon(IconName::Folder)
                .disabled(!exists)
                .on_click(open(|file, _| nenrin_macos::reveal_in_finder(file))),
        )
        .item(copy_item(files.to_vec(), cx))
        .separator()
        .item(
            link(
                "Show file history",
                IconName::GitGraph,
                Destination::FileHistory(path.clone()),
            )
            .disabled(is_new),
        )
        .item(
            link("Blame", IconName::User, Destination::Blame(path, None))
                .disabled(!exists || is_untracked),
        )
    }
}

fn copy_item(files: Vec<FileRow>, cx: &mut Context<ChangesPage>) -> PopupMenuItem {
    let this = cx.weak_entity();
    let label = if files.len() == 1 {
        "Copy path"
    } else {
        "Copy paths"
    };
    PopupMenuItem::new(label)
        .icon(IconName::Copy)
        .on_click(move |_, window, cx| {
            // The page can be gone.
            let _ = this.update(cx, |_, cx| ChangesPage::copy_paths(&files, window, cx));
        })
}

const fn path_noun(count: usize) -> &'static str {
    if count == 1 { "the path" } else { "the paths" }
}
