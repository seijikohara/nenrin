//! The page part that resolves the conflicts of one file.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Window,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        diff::{Diff, DiffEvent, DiffFile, DiffState},
        h_flex, v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use nenrin_git::{Change, Conflict, Error, LfsFile, Operation, Repository, Side, StepId, Version};

use super::{open_in_editor, versions::Versions};
use crate::{
    assets::IconName,
    format,
    model::RepositoryModel,
    settings::Settings,
    theme::BODY,
    ui::{
        dialogs::{self, Style},
        elements::{Placeholder, reading},
        notices,
    },
};

/// Git writes these characters around the versions, followed by a name.
const OUR_MARKER: &str = "<<<<<<<";
const THEIR_MARKER: &str = ">>>>>>>";
/// The name of the file for the library. The view shows only one file.
const EXTENSION_ONLY: &str = "file";

/// Asks before the version `name` replaces the content of files. An undo cannot
/// restore a conflict, so the work of the user in the files would be lost. `step` is the
/// one to which the name belongs.
pub(super) fn confirm_version(
    paths: Vec<PathBuf>,
    side: Side,
    name: &str,
    step: Option<StepId>,
    model: &Entity<RepositoryModel>,
    window: &mut Window,
    cx: &mut App,
) {
    let files = match &*paths {
        [path] => path.display().to_string(),
        paths => format::count(paths.len(), "file"),
    };
    dialogs::confirm(
        Style::new(format!("Use the version of {name}?"), "Use this version").dangerous(),
        format!(
            "The version of {name} replaces {files}. Your changes in the conflicts are lost. \
             Nenrin cannot undo this."
        ),
        Operation::Resolve { paths, side, step },
        model,
        window,
        cx,
    );
}

/// Shows the conflicts of one file.
pub struct ConflictView {
    model: Entity<RepositoryModel>,
    versions: Versions,
    path: PathBuf,
    /// The number of the latest reading. Older results are outdated.
    revision: u64,
    content: Content,
    state: Entity<DiffState>,
    _choice: Subscription,
}

enum Content {
    Reading,
    Failed(SharedString),
    /// The user can select a place at a time.
    Places {
        name: SharedString,
        original: String,
    },
    /// The user can only select one of both versions.
    Whole(SharedString),
    /// The file has no conflict any more, but Git waits for the decision.
    Edited(SharedString),
}

/// The conflicts of a file as the disk contains them.
enum Reading {
    Places {
        file: Box<DiffFile>,
        original: String,
    },
    Whole(String),
    Edited(String),
}

/// What the app did with the resolved file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Written {
    Done,
    /// Another app changed the file after this app read it.
    Outdated,
}

impl Focusable for ConflictView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.state.focus_handle(cx)
    }
}

impl ConflictView {
    pub fn new(
        model: Entity<RepositoryModel>,
        change: &Change,
        versions: Versions,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = cx.new(|cx| DiffState::new([], cx));
        let choice = cx.subscribe(&state, |_, _, event, cx| {
            if matches!(event, DiffEvent::ConflictResolved(..)) {
                cx.notify();
            }
        });
        let mut view = Self {
            model,
            versions,
            path: change.path.clone(),
            revision: 0,
            content: Content::Reading,
            state,
            _choice: choice,
        };
        view.read(change, cx);
        view
    }

    /// Reads the file again. The choices of the user stay if the file is the same.
    pub fn update(&mut self, change: &Change, versions: Versions, cx: &mut Context<Self>) {
        let has_names = self.versions == versions;
        self.versions = versions;
        if !has_names {
            // The names are a part of the text.
            self.content = Content::Reading;
        }
        self.read(change, cx);
    }

    fn read(&mut self, change: &Change, cx: &mut Context<Self>) {
        self.revision += 1;
        let revision = self.revision;
        let reading = cx.background_spawn({
            let repository = self.model.read(cx).repository().clone();
            let (change, versions) = (change.clone(), self.versions.clone());
            async move { Reading::new(&repository, &change, &versions) }
        });
        cx.spawn(async move |this, cx| {
            let result = reading.await;
            // The view can be gone.
            let _ = this.update(cx, |this, cx| {
                if this.revision == revision {
                    this.install(result, cx);
                }
            });
        })
        .detach();
    }

    fn install(&mut self, result: Result<Reading, Error>, cx: &mut Context<Self>) {
        self.content = match result {
            Ok(Reading::Places { file, original }) => {
                if matches!(&self.content, Content::Places { original: current, .. } if *current == original)
                {
                    return;
                }
                let name = file.path().clone();
                self.state
                    .update(cx, |state, cx| state.set_files([*file], cx));
                Content::Places { name, original }
            }
            Ok(Reading::Whole(reason)) => Content::Whole(reason.into()),
            Ok(Reading::Edited(reason)) => Content::Edited(reason.into()),
            Err(error) => Content::Failed(error.to_string().into()),
        };
        cx.notify();
    }

    /// Informs Git that the file on the disk is correct.
    fn accept_file(&self, cx: &mut Context<Self>) {
        let operation = Operation::Resolve {
            paths: vec![self.path.clone()],
            side: Side::Edited,
            step: self.versions.step(),
        };
        self.model
            .update(cx, |model, cx| model.perform(operation, cx));
    }

    /// Returns the file with the choices of the user, or `None` if a choice is
    /// missing.
    fn resolved_text(&self, cx: &App) -> Option<String> {
        match &self.content {
            Content::Places { name, .. } => self.state.read(cx).resolved_text(name),
            _ => None,
        }
    }

    /// Returns the number of places without a choice.
    fn open_places(&self, cx: &App) -> usize {
        let Content::Places { name, .. } = &self.content else {
            return 0;
        };
        let state = self.state.read(cx);
        let count = state
            .files()
            .first()
            .map_or(0, |file| file.conflicts().len());
        (0..count)
            .filter(|&index| state.conflict_resolution(name, index).is_none())
            .count()
    }

    /// Writes the choices to the file, and informs Git.
    fn mark_as_resolved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Content::Places { original, .. } = &self.content else {
            self.accept_file(cx);
            return;
        };
        let Some(text) = self.resolved_text(cx) else {
            return;
        };
        let file = self.model.read(cx).repository().root().join(&self.path);
        let original = original.clone();
        let writing = cx.background_spawn(async move { write(&file, &original, &text) });
        cx.spawn_in(window, async move |this, cx| {
            let result = writing.await;
            // The view can be gone.
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(Written::Done) => this.accept_file(cx),
                Ok(Written::Outdated) => {
                    notices::inform(
                        "The file changed on the disk",
                        "Another app changed the file. Select the versions again.",
                        window,
                        cx,
                    );
                    this.model.update(cx, |model, cx| model.refresh(cx));
                }
                Err(error) => {
                    let title = format!("Nenrin cannot write {}", this.path.display());
                    notices::show_error(title, &error.into(), window, cx);
                }
            });
        })
        .detach();
    }

    fn render_sides(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let step = self.versions.step();
        let button = |id: &'static str, name: String, side: Side| {
            let label = format!("Use the version of {name}");
            Button::new(id)
                .outline()
                .small()
                .min_w_0()
                .tooltip(label.clone())
                .accessibility_label(label.clone())
                .child(div().min_w_0().truncate().child(label))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let paths = vec![this.path.clone()];
                    confirm_version(paths, side, &name, step, &this.model, window, cx);
                }))
        };
        h_flex()
            .flex_none()
            .gap_2()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(button(
                "use-ours",
                self.versions.ours().to_owned(),
                Side::Ours,
            ))
            .child(button("use-theirs", self.versions.theirs(), Side::Theirs))
    }

    fn render_content(&self, cx: &mut Context<Self>) -> AnyElement {
        let notice = |title: &str, explanation: &SharedString| {
            Placeholder::new(IconName::GitMergeConflict, title.to_owned())
                .explanation(explanation.clone())
                .render(cx)
                .into_any_element()
        };
        match &self.content {
            Content::Reading => reading("Reading the file…", cx).into_any_element(),
            Content::Failed(error) => notice("Nenrin cannot read the file", error),
            Content::Whole(reason) => notice("Select one of both versions", reason),
            Content::Edited(reason) => notice("The file has no open place", reason),
            Content::Places { .. } => Diff::new(&self.state)
                .size_full()
                .header_visible(false)
                .soft_wrap(Settings::get(cx).wraps_lines)
                .into_any_element(),
        }
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let count = self.open_places(cx);
        let state = match &self.content {
            Content::Places { .. } if count == 0 => "All conflicts have a version".to_owned(),
            Content::Places { .. } => format!("{} left", format::count(count, "conflict")),
            _ => String::new(),
        };
        let can_finish = match &self.content {
            Content::Places { .. } => count == 0,
            Content::Edited(_) => true,
            Content::Reading | Content::Failed(_) | Content::Whole(_) => false,
        };
        let has_button = !matches!(self.content, Content::Whole(_));
        let theme = cx.theme();
        h_flex()
            .flex_none()
            .h_11()
            .gap_2()
            .px_4()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .text_size(BODY)
            .child(div().flex_1().min_w_0().truncate().child(state))
            .child(
                Button::new("open-in-editor")
                    .outline()
                    .small()
                    .label("Open in editor")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let file = this.model.read(cx).repository().root().join(&this.path);
                        open_in_editor(&file, cx);
                    })),
            )
            .when(has_button, |this| {
                this.child(
                    Button::new("mark-as-resolved")
                        .primary()
                        .small()
                        .label("Mark as resolved")
                        .disabled(!can_finish)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.mark_as_resolved(window, cx);
                        })),
                )
            })
    }
}

impl Render for ConflictView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let has_sides = !matches!(self.content, Content::Edited(_));
        v_flex()
            .size_full()
            .min_w_0()
            .when(has_sides, |this| this.child(self.render_sides(cx)))
            .child(div().flex_1().min_h_0().child(self.render_content(cx)))
            .child(self.render_footer(cx))
    }
}

impl Reading {
    /// Reads the file in the working tree. The function blocks.
    fn new(repository: &Repository, change: &Change, versions: &Versions) -> Result<Self, Error> {
        if change.is_submodule {
            return Ok(Self::Edited(
                "Check out the correct commit in the submodule. Then mark it as resolved."
                    .to_owned(),
            ));
        }
        if let Some(reason) = change
            .conflict
            .and_then(|conflict| missing_side(conflict, versions))
        {
            return Ok(Self::Whole(reason));
        }
        if let Some([ours, theirs]) = repository.lfs_files_in_conflict(&change.path)? {
            // The places would be lines of the pointers. A mixed pointer names no content.
            return Ok(Self::Whole(format!(
                "The file is in Git LFS. {} {}",
                lfs_version(versions.ours(), ours.as_ref()),
                lfs_version(&versions.theirs(), theirs.as_ref())
            )));
        }
        let file = repository.root().join(&change.path);
        let is_link = file.symlink_metadata().is_ok_and(|data| data.is_symlink());
        let content = repository.content(Version::WorkingTree, &change.path)?;
        let text = content.and_then(|content| String::from_utf8(content).ok());
        let Some(original) = text.filter(|text| !is_link && !text.contains('\0')) else {
            return Ok(Self::Whole(
                "The file is not a text file, so Nenrin cannot show its conflicts.".to_owned(),
            ));
        };
        let named = with_names(&original, versions.ours(), &versions.theirs());
        match DiffFile::parse_conflicts(library_name(&change.path), &named) {
            Ok(file) if file.conflicts().is_empty() => Ok(Self::Edited(
                "The file has no conflict markers. Mark it as resolved if its content is correct."
                    .to_owned(),
            )),
            Ok(file) => Ok(Self::Places {
                file: Box::new(file),
                original,
            }),
            Err(error) => Ok(Self::Whole(format!(
                "The conflict markers in line {} are not complete. Correct them in an editor, \
                 or select one of both versions.",
                error.line()
            ))),
        }
    }
}

/// Explains a conflict in which one side has no version of the file.
fn missing_side(conflict: Conflict, versions: &Versions) -> Option<String> {
    let (ours, theirs) = (versions.ours().to_owned(), versions.theirs());
    let (missing, existing, verb) = match conflict {
        Conflict::BothModified | Conflict::BothAdded => return None,
        Conflict::BothDeleted => {
            return Some(
                "Both sides deleted or renamed the file. Both versions remove it.".to_owned(),
            );
        }
        Conflict::DeletedByUs => (ours, theirs, "changed"),
        Conflict::DeletedByThem => (theirs, ours, "changed"),
        Conflict::AddedByUs => (theirs, ours, "added"),
        Conflict::AddedByThem => (ours, theirs, "added"),
    };
    Some(format!(
        "The version of {existing} {verb} the file. The version of {missing} removes it."
    ))
}

/// Describes a version of a file in Git LFS.
fn lfs_version(name: &str, file: Option<&LfsFile>) -> String {
    match file {
        Some(file) => {
            let size = format::size(file.size);
            format!("The size of the version of {name} is {size}.")
        }
        None => format!("The version of {name} is not in Git LFS."),
    }
}

/// Replaces the names in the markers. Git writes "HEAD" and hashes, which do
/// not help the user. The markers are not a part of the resolved file.
fn with_names(text: &str, ours: &str, theirs: &str) -> String {
    let name = |line: &str| {
        [(OUR_MARKER, ours), (THEIR_MARKER, theirs)]
            .into_iter()
            .find(|(marker, _)| {
                line.strip_prefix(marker)
                    .is_some_and(|rest| rest.trim_end().is_empty() || rest.starts_with(' '))
            })
            .map(|(marker, name)| format!("{marker} {name}\n"))
    };
    text.split_inclusive('\n')
        .map(|line| name(line).unwrap_or_else(|| line.to_owned()))
        .collect()
}

/// Returns a name that has the extension of the file. The library finds the
/// language with it.
fn library_name(path: &Path) -> String {
    Path::new(EXTENSION_ONLY)
        .with_extension(path.extension().unwrap_or_default())
        .to_string_lossy()
        .into_owned()
}

/// Replaces the content of a file that still has the content `original`.
fn write(file: &Path, original: &str, text: &str) -> io::Result<Written> {
    if fs::read(file)? != original.as_bytes() {
        return Ok(Written::Outdated);
    }
    fs::write(file, text)?;
    Ok(Written::Done)
}

#[cfg(test)]
mod tests {
    use nenrin_git::{Control, MergeMode, testing::TestRepository};

    use super::*;
    use crate::model::Snapshot;

    #[test]
    fn a_conflict_in_git_lfs_has_only_complete_versions() {
        let test = TestRepository::new();
        let commit = |digit: &str, size: u32| {
            let hash = digit.repeat(64);
            let text = format!(
                "version https://git-lfs.github.com/spec/v1\noid sha256:{hash}\nsize {size}\n"
            );
            test.commit_file("data", &text, "Change the file");
        };
        commit("1", 10);
        test.git(&["switch", "--create", "feature"]);
        commit("2", 20);
        test.git(&["switch", "main"]);
        commit("3", 3_000);
        let repository = test.repository();
        let merge = Operation::Merge {
            source: "feature".to_owned(),
            mode: MergeMode::Automatic,
            head: repository.head().unwrap(),
        };
        let execution = repository.perform(&merge, &Control::default());
        execution.result.unwrap();
        let snapshot = Snapshot::read(repository).unwrap();
        let versions = Versions::read(repository, &snapshot);
        let reading = Reading::new(repository, &snapshot.status.changes[0], &versions);
        let Ok(Reading::Whole(reason)) = reading else {
            panic!("the page offers the lines of the pointer");
        };
        assert_eq!(
            reason,
            "The file is in Git LFS. The size of the version of main is 3 KB. \
             The size of the version of feature is 20 bytes."
        );
    }

    #[test]
    fn the_markers_have_the_names_of_the_versions() {
        let text = "a\n<<<<<<< HEAD\nb\n=======\nc\n>>>>>>> 1234567 (Write c)\n<<<<<<<x\n";
        assert_eq!(
            with_names(text, "main", "“Write c”"),
            "a\n<<<<<<< main\nb\n=======\nc\n>>>>>>> “Write c”\n<<<<<<<x\n"
        );
    }

    #[test]
    fn the_library_gets_only_the_extension() {
        assert_eq!(library_name(Path::new("src/a \"b\".rs")), "file.rs");
        assert_eq!(library_name(Path::new("Makefile")), "file");
    }

    #[test]
    fn a_changed_file_is_not_replaced() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a.txt");
        fs::write(&file, "old").unwrap();
        assert_eq!(write(&file, "old", "new").unwrap(), Written::Done);
        assert_eq!(write(&file, "old", "other").unwrap(), Written::Outdated);
        assert_eq!(fs::read_to_string(&file).unwrap(), "new");
        assert!(write(&folder.path().join("missing"), "", "").is_err());
    }
}
