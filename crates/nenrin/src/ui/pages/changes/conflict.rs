//! The page part that resolves the conflicts of one file.

use std::{
    fs, io,
    ops::Range,
    path::{Path, PathBuf},
};

use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, Div, Entity, EventEmitter, FocusHandle,
    Focusable, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    TestSupportExt as _, Window,
    base::ElementExt as _,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        diff::{Diff, DiffConflictResolution, DiffEvent, DiffFile, DiffState},
        h_flex,
        scroll::Scrollbar,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, rems,
};
use nenrin_git::{Change, Conflict, Error, LfsFile, Operation, Repository, Side, StepId, Version};

use super::{
    open_in_editor,
    result::{self, ResultEditor, ResultEvent},
    versions::{Versions, shorten},
};
use crate::{
    assets::IconName,
    drafts::{ConflictId, EditedResult},
    format,
    model::RepositoryModel,
    theme::BODY,
    ui::{
        dialogs::{self, Style},
        elements::{explained, one_line, reading},
        notices,
    },
};

/// Git writes these characters around the versions, followed by a name.
const OUR_MARKER: &str = "<<<<<<<";
const THEIR_MARKER: &str = ">>>>>>>";
/// The width in pixels that the longest usual state needs, such as "Conflict markers in
/// lines 36, 38, and 40".
const STATE_WIDTH: f32 = 250.;
/// The width in pixels that the row of a conflict needs without a name: the title "Current
/// change" and three buttons. The library does not shorten the name in the row.
pub(super) const CONFLICT_WIDTH: f32 = 440.;
/// The space in pixels before and after a name.
const NAME_MARGIN: f32 = 20.;
/// The width in pixels of a wide letter in the row.
const LETTER_WIDTH: f32 = 8.;
/// The size in pixels of a letter for which these widths are correct. The user can select
/// another size.
const USUAL_REM: f32 = 16.;
/// A shorter part of a name does not help the user.
const SHORTEST_NAME: usize = 8;
/// More letters would hide the title of the row.
const LONGEST_NAME: usize = 48;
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
    /// The file in the latest state of the repository.
    change: Change,
    /// The space for a name in the row of a conflict, in letters.
    name_limit: usize,
    /// The versions in the index. A view shows only one conflict.
    conflict: ConflictId,
    /// The number of the latest reading. Older results are outdated.
    revision: u64,
    content: Content,
    state: Entity<DiffState>,
    /// The horizontal position of the conflicts.
    scroll: ScrollHandle,
    /// The editor for the result, which replaces the other parts of the view.
    editor: Option<(Entity<ResultEditor>, Subscription)>,
    /// A text from an earlier view. The next drawing opens the editor with it, because
    /// an editor needs the window.
    restored: Option<EditedResult>,
    /// The incomplete file on the disk after a failed writing. The view continues to show
    /// the content before it.
    remains: Option<Vec<u8>>,
    /// The list of the files. It gets the focus after the end of the editor.
    list: FocusHandle,
    _choice: Subscription,
}

/// The user changed, saved, or discarded the text in the editor.
pub struct ConflictEvent;

impl EventEmitter<ConflictEvent> for ConflictView {}

enum Content {
    Reading,
    Failed(SharedString),
    /// The user can select a place at a time.
    Places {
        name: SharedString,
        original: String,
        /// The names of both versions in the rows of the conflicts.
        names: [String; 2],
    },
    /// The user can only select one of both versions.
    Whole(SharedString),
    /// The conflict markers are not complete, so the view cannot show the places.
    Damaged {
        reason: SharedString,
        original: String,
    },
    /// The file has no conflict any more, but Git waits for the decision. A submodule has
    /// no text.
    Edited {
        reason: SharedString,
        original: Option<String>,
    },
}

/// The conflicts of a file as the disk contains them.
enum Reading {
    Places {
        file: Box<DiffFile>,
        original: String,
        names: [String; 2],
    },
    Whole(String),
    Damaged {
        reason: String,
        original: String,
    },
    Edited {
        reason: String,
        original: Option<String>,
    },
}

/// What the app did with the resolved file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Written {
    Done,
    /// Another app changed the file after this app read it.
    Outdated,
}

impl Focusable for ConflictView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.editor {
            Some((editor, _)) => editor.focus_handle(cx),
            None => self.state.focus_handle(cx),
        }
    }
}

impl ConflictView {
    pub fn new(
        model: Entity<RepositoryModel>,
        change: &Change,
        conflict: ConflictId,
        versions: Versions,
        list: FocusHandle,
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
            change: change.clone(),
            name_limit: LONGEST_NAME,
            conflict,
            revision: 0,
            content: Content::Reading,
            state,
            scroll: ScrollHandle::new(),
            editor: None,
            restored: None,
            remains: None,
            list,
            _choice: choice,
        };
        view.read(cx);
        view
    }

    /// Reads the file again. The choices of the user stay if the file is the same.
    pub fn update(&mut self, change: &Change, versions: Versions, cx: &mut Context<Self>) {
        let has_names = self.versions == versions;
        self.versions = versions;
        if !has_names && self.remains.is_none() {
            // The names are a part of the text.
            self.content = Content::Reading;
        }
        self.change = change.clone();
        self.read(cx);
    }

    /// Shortens the names in the rows of the conflicts to the width of the view. The
    /// tooltips of the buttons for the whole file have the full names.
    fn set_width(&mut self, width: f32, cx: &mut Context<Self>) {
        let limit = name_limit(width);
        if self.name_limit != limit {
            self.name_limit = limit;
            self.read(cx);
        }
    }

    /// Returns the names for the rows of the conflicts.
    fn short_names(&self) -> [String; 2] {
        let limit = self.name_limit;
        [self.versions.ours().to_owned(), self.versions.theirs()].map(|name| {
            if limit == 0 {
                String::new()
            } else {
                shorten(&name, limit)
            }
        })
    }

    /// Returns the conflict that the view shows.
    pub const fn conflict(&self) -> &ConflictId {
        &self.conflict
    }

    /// Shows a text that the user wrote before.
    pub fn restore(&mut self, result: EditedResult, cx: &mut Context<Self>) {
        self.restored = Some(result);
        cx.notify();
    }

    /// Returns the text in the editor if the user changed it.
    pub fn result(&self, cx: &App) -> Option<EditedResult> {
        let editor = self.editor.as_ref();
        self.restored
            .clone()
            .or_else(|| editor.and_then(|(editor, _)| editor.read(cx).result(cx)))
    }

    #[cfg(test)]
    pub fn editor(&self) -> Option<&Entity<ResultEditor>> {
        self.editor.as_ref().map(|(editor, _)| editor)
    }

    /// Opens the editor with the choices of the user.
    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(original) = self.content.text().map(str::to_owned) else {
            return;
        };
        let state = self.state.read(cx);
        let text = match (&self.content, state.files().first()) {
            (Content::Places { name, .. }, Some(file)) => with_choices(&original, file, |index| {
                state.conflict_resolution(name, index)
            }),
            _ => original.clone(),
        };
        let text = result::for_editor(&text);
        let result = EditedResult {
            conflict: Some(self.conflict),
            original,
            text,
        };
        self.open_editor(result, true, window, cx);
        self.focus_handle(cx).focus(window, cx);
    }

    fn open_editor(
        &mut self,
        result: EditedResult,
        is_new: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (model, path, list) = (self.model.clone(), self.path.clone(), self.list.clone());
        let remains = self.remains.clone();
        let editor = cx.new(|cx| {
            let editor = ResultEditor::new(model, path, result, is_new, list, window, cx);
            editor.with_incomplete_file(remains)
        });
        let events = cx.subscribe(&editor, |this, _, event, cx| {
            match event {
                ResultEvent::Changed => {}
                ResultEvent::Incomplete(remains) => this.set_incomplete(remains.clone()),
                ResultEvent::Closed => {
                    this.editor = None;
                    cx.notify();
                }
            }
            cx.emit(ConflictEvent);
        });
        self.editor = Some((editor, events));
        cx.notify();
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        self.revision += 1;
        let revision = self.revision;
        let reading = cx.background_spawn({
            let repository = self.model.read(cx).repository().clone();
            let (change, versions) = (self.change.clone(), self.versions.clone());
            let names = self.short_names();
            let remains = self.remains.clone();
            async move {
                let file = repository.root().join(&change.path);
                let is_incomplete = remains.is_some() && fs::read(file).ok() == remains;
                (!is_incomplete).then(|| Reading::new(&repository, &change, &versions, names))
            }
        });
        cx.spawn(async move |this, cx| {
            let result = reading.await;
            // The view can be gone.
            let _ = this.update(cx, |this, cx| {
                if this.revision == revision
                    && let Some(result) = result
                {
                    this.remains = None;
                    this.install(result, cx);
                }
            });
        })
        .detach();
    }

    /// Keeps the content in the view although the file on the disk has only a part of it.
    fn set_incomplete(&mut self, remains: Vec<u8>) {
        self.remains = Some(remains);
        // A reading that runs now can have the incomplete content.
        self.revision += 1;
    }

    fn install(&mut self, result: Result<Reading, Error>, cx: &mut Context<Self>) {
        self.content = match result {
            Ok(Reading::Places {
                file,
                original,
                names,
            }) => {
                let mut choices = Vec::new();
                if let Content::Places {
                    name,
                    original: current,
                    names: current_names,
                } = &self.content
                    && *current == original
                {
                    if *current_names == names {
                        return;
                    }
                    // Another width changes only the names.
                    let state = self.state.read(cx);
                    let count = 0..file.conflicts().len();
                    choices.extend(count.map(|index| state.conflict_resolution(name, index)));
                }
                let name = file.path().clone();
                self.state.update(cx, |state, cx| {
                    state.set_files([*file], cx);
                    for (index, choice) in choices.into_iter().enumerate() {
                        state.resolve_conflict(&name, index, choice, cx);
                    }
                });
                Content::Places {
                    name,
                    original,
                    names,
                }
            }
            Ok(Reading::Whole(reason)) => Content::Whole(reason.into()),
            Ok(Reading::Damaged { reason, original }) => Content::Damaged {
                reason: reason.into(),
                original,
            },
            Ok(Reading::Edited { reason, original }) => Content::Edited {
                reason: reason.into(),
                original,
            },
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
        let (original, text) = match &self.content {
            Content::Places { original, .. } => (original, self.resolved_text(cx)),
            // The file on the disk is not the one that the view shows.
            Content::Edited {
                original: Some(original),
                ..
            } if self.remains.is_some() => (original, Some(original.clone())),
            _ => {
                self.accept_file(cx);
                return;
            }
        };
        let Some(text) = text else {
            return;
        };
        let file = self.model.read(cx).repository().root().join(&self.path);
        let original = original.clone();
        let remains = self.remains.clone();
        let writing = cx.background_spawn(async move {
            let expected = [Some(original.as_bytes()), remains.as_deref()];
            let expected: Vec<&[u8]> = expected.into_iter().flatten().collect();
            write(&file, Some(&expected), &text)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = writing.await;
            // The view can be gone.
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish_writing(result, window, cx);
            });
        })
        .detach();
    }

    pub(super) fn finish_writing(
        &mut self,
        result: Result<Written, WriteError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(Written::Done) => self.accept_file(cx),
            Ok(Written::Outdated) => {
                notices::inform(
                    "The file changed on the disk",
                    "Another app changed the file. Select the versions again.",
                    window,
                    cx,
                );
                self.model.update(cx, |model, cx| model.refresh(cx));
            }
            Err(error) => {
                if let Some(remains) = &error.remains {
                    self.set_incomplete(remains.clone());
                }
                error.show(&self.path, window, cx);
            }
        }
    }

    fn render_sides(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let step = self.versions.step();
        let button = |id: &'static str, name: String, side: Side| {
            let label = format!("Use the version of {name}");
            Button::new(id)
                .outline()
                .small()
                // A button of the library keeps its width without a request.
                .min_w_0()
                .flex_shrink_1()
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
            let (title, explanation) = (title.to_owned(), explanation.clone());
            explained(IconName::GitMergeConflict, title, explanation).into_any_element()
        };
        match &self.content {
            Content::Reading => reading("Reading the file…", cx).into_any_element(),
            Content::Failed(error) => notice("Nenrin cannot read the file", error),
            Content::Whole(reason) | Content::Damaged { reason, .. } => {
                notice("Select one of both versions", reason)
            }
            Content::Edited { reason, .. } => notice("The file has no open place", reason),
            Content::Places { .. } => {
                let places = Diff::new(&self.state)
                    .size_full()
                    .header_visible(false)
                    // The buttons of a conflict are at the end of its row. The row would be as
                    // long as the longest line of the file.
                    .soft_wrap(true);
                // The buttons of a large text need more space than a small window has.
                let places = div()
                    .id("places")
                    .test_support()
                    .size_full()
                    .overflow_x_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        div()
                            .h_full()
                            .min_w(rems(CONFLICT_WIDTH / USUAL_REM))
                            .child(places),
                    );
                div()
                    .relative()
                    .size_full()
                    .child(places)
                    .child(Scrollbar::horizontal(&self.scroll))
                    .into_any_element()
            }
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
            Content::Edited { .. } => true,
            Content::Reading | Content::Failed(_) | Content::Whole(_) | Content::Damaged { .. } => {
                false
            }
        };
        let has_button = !matches!(self.content, Content::Whole(_) | Content::Damaged { .. });
        let buttons = h_flex()
            .gap_2()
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
            .when_some(self.content.text(), |this, text| {
                let obstacle = result::obstacle(text);
                this.child(
                    Button::new("edit-result")
                        .outline()
                        .small()
                        .label("Edit result")
                        .disabled(obstacle.is_some())
                        .when_some(obstacle, Button::tooltip)
                        .on_click(cx.listener(|this, _, window, cx| this.edit(window, cx))),
                )
            })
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
            });
        footer(state, buttons, cx)
    }
}

impl Render for ConflictView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(result) = self.restored.take() {
            self.open_editor(result, false, window, cx);
        }
        let view = v_flex().size_full().min_w_0();
        if let Some((editor, _)) = &self.editor {
            return view.child(editor.clone());
        }
        let this = cx.weak_entity();
        let limit = self.name_limit;
        let measure = move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
            let scale = window.rem_size().as_f32() / USUAL_REM;
            let width = bounds.size.width.as_f32() / scale;
            if name_limit(width) != limit {
                // The view cannot change while the window draws it.
                cx.defer(move |cx| {
                    let _ = this.update(cx, |this, cx| this.set_width(width, cx));
                });
            }
        };
        let has_sides = !matches!(self.content, Content::Edited { .. });
        view.when(has_sides, |this| this.child(self.render_sides(cx)))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_content(cx))
                    .on_prepaint(measure),
            )
            .child(self.render_footer(cx))
    }
}

impl Content {
    /// Returns the text on the disk if the user can edit it.
    fn text(&self) -> Option<&str> {
        match self {
            Self::Places { original, .. } | Self::Damaged { original, .. } => Some(original),
            Self::Edited { original, .. } => original.as_deref(),
            Self::Reading | Self::Failed(_) | Self::Whole(_) => None,
        }
    }
}

impl Reading {
    /// Reads the file in the working tree. The function blocks.
    /// `names` are the names of both versions in the rows of the conflicts.
    fn new(
        repository: &Repository,
        change: &Change,
        versions: &Versions,
        names: [String; 2],
    ) -> Result<Self, Error> {
        if change.is_submodule {
            return Ok(Self::Edited {
                reason: "Check out the correct commit in the submodule. Then mark it as resolved."
                    .to_owned(),
                original: None,
            });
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
        let named = with_names(&original, &names);
        match DiffFile::parse_conflicts(library_name(&change.path), &named) {
            Ok(file) if file.conflicts().is_empty() => Ok(Self::Edited {
                reason: "The file has no conflict markers. Mark it as resolved if its content is \
                         correct."
                    .to_owned(),
                original: Some(original),
            }),
            Ok(file) => Ok(Self::Places {
                file: Box::new(file),
                original,
                names,
            }),
            Err(error) => Ok(Self::Damaged {
                reason: format!(
                    "The conflict markers in line {} are not complete. Edit the result, or \
                     select one of both versions.",
                    error.line()
                ),
                original,
            }),
        }
    }
}

/// Returns the last line of the view. In a narrow window, the buttons get their own line
/// below the state.
pub(super) fn footer(state: String, buttons: Div, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .flex_none()
        .flex_wrap()
        .min_h_11()
        .gap_x_2()
        .gap_y_1()
        .px_4()
        .py_2()
        .border_t_1()
        .border_color(theme.border)
        .bg(theme.sidebar)
        .text_size(BODY)
        .child(one_line("state", state).flex_1().min_w(px(STATE_WIDTH)))
        .child(buttons.flex_wrap().justify_end().min_w_0().ml_auto())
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

/// Returns the number of letters that fit into the row of a conflict beside its buttons.
fn name_limit(width: f32) -> usize {
    // A negative number becomes zero.
    let letters = ((width - CONFLICT_WIDTH - NAME_MARGIN) / LETTER_WIDTH) as usize;
    if letters < SHORTEST_NAME {
        0
    } else {
        letters.min(LONGEST_NAME)
    }
}

/// Replaces the names in the markers. Git writes "HEAD" and hashes, which do
/// not help the user. The markers are not a part of the resolved file.
fn with_names(text: &str, [ours, theirs]: &[String; 2]) -> String {
    let name = |line: &str| {
        [(OUR_MARKER, ours), (THEIR_MARKER, theirs)]
            .into_iter()
            .find(|(marker, _)| {
                line.strip_prefix(marker)
                    .is_some_and(|rest| rest.trim_end().is_empty() || rest.starts_with(' '))
            })
            .map(|(marker, name)| match &**name {
                "" => format!("{marker}\n"),
                name => format!("{marker} {name}\n"),
            })
    };
    text.split_inclusive('\n')
        .map(|line| name(line).unwrap_or_else(|| line.to_owned()))
        .collect()
}

/// Replaces the places that have a choice. The other places keep their markers.
fn with_choices(
    text: &str,
    file: &DiffFile,
    choice: impl Fn(usize) -> Option<DiffConflictResolution>,
) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    // The library counts the lines from one.
    let part = |range: Range<usize>| lines[range.start - 1..range.end - 1].concat();
    let mut result = String::with_capacity(text.len());
    let mut next = 1;
    for (index, conflict) in file.conflicts().iter().enumerate() {
        let place = conflict.lines();
        result.push_str(&part(next..place.start));
        next = place.end;
        let (current, incoming) = (conflict.current_lines(), conflict.incoming_lines());
        result.push_str(&match choice(index) {
            Some(DiffConflictResolution::Current) => part(current),
            Some(DiffConflictResolution::Incoming) => part(incoming),
            Some(DiffConflictResolution::Both) => part(current) + &part(incoming),
            // The markers also stay for a choice that a later version of the library adds.
            None | Some(_) => part(place),
        });
    }
    result + &part(next..lines.len() + 1)
}

/// Returns a name that has the extension of the file. The library finds the
/// language with it.
pub(super) fn library_name(path: &Path) -> String {
    Path::new(EXTENSION_ONLY)
        .with_extension(path.extension().unwrap_or_default())
        .to_string_lossy()
        .into_owned()
}

/// Why the app could not write a file.
#[derive(Debug)]
pub(super) struct WriteError {
    pub error: io::Error,
    /// The incomplete content on the disk. `None` means that the file has its old content.
    pub remains: Option<Vec<u8>>,
}

impl WriteError {
    #[cfg(test)]
    pub fn incomplete(remains: Vec<u8>) -> Self {
        Self {
            error: io::ErrorKind::StorageFull.into(),
            remains: Some(remains),
        }
    }

    /// Tells the user the reason and the state of the file.
    pub fn show(self, path: &Path, window: &mut Window, cx: &mut App) {
        let title = format!("Nenrin cannot write {}", path.display());
        notices::show_error(title, &self.error.into(), window, cx);
    }
}

impl From<io::Error> for WriteError {
    fn from(error: io::Error) -> Self {
        Self {
            error,
            remains: None,
        }
    }
}

/// Replaces the content of a file. The file must still have one of the `expected`
/// contents, and `None` permits every content.
pub(super) fn write(
    file: &Path,
    expected: Option<&[&[u8]]>,
    text: &str,
) -> Result<Written, WriteError> {
    write_with(file, expected, text, |file, content| {
        fs::write(file, content)
    })
}

/// Replaces the content of a file with `replace`, which can stop in the middle.
fn write_with(
    file: &Path,
    expected: Option<&[&[u8]]>,
    text: &str,
    replace: impl Fn(&Path, &[u8]) -> io::Result<()>,
) -> Result<Written, WriteError> {
    if file.symlink_metadata().is_ok_and(|data| data.is_symlink()) {
        // The target of the link can be outside the repository.
        return Err(io::Error::other("the file is a symbolic link now").into());
    }
    if let Some(expected) = expected {
        let current = fs::read(file)?;
        if current == text.as_bytes() {
            return Ok(Written::Done);
        }
        if !expected.contains(&&*current) {
            return Ok(Written::Outdated);
        }
    }
    let old = match fs::read(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        content => Some(content?),
    };
    let Err(error) = replace(file, text.as_bytes()) else {
        return Ok(Written::Done);
    };
    let restored = match &old {
        // The file is still complete if the app could not open it.
        Some(old) if fs::read(file).is_ok_and(|current| current == *old) => Ok(()),
        Some(old) => replace(file, old),
        None => match fs::remove_file(file) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        },
    };
    if restored.is_ok() {
        return Err(error.into());
    }
    Err(WriteError {
        error: io::Error::new(
            error.kind(),
            format!(
                "{error}. The file on the disk is not complete, because Nenrin could not \
                 restore it. Nenrin still has the text. Try again."
            ),
        ),
        remains: Some(fs::read(file).unwrap_or_default()),
    })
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
        let names = Default::default();
        let reading = Reading::new(repository, &snapshot.status.changes[0], &versions, names);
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
            with_names(text, &["main", "“Write c”"].map(str::to_owned)),
            "a\n<<<<<<< main\nb\n=======\nc\n>>>>>>> “Write c”\n<<<<<<<x\n"
        );
        assert_eq!(
            with_names(text, &Default::default()),
            "a\n<<<<<<<\nb\n=======\nc\n>>>>>>>\n<<<<<<<x\n"
        );
    }

    #[test]
    fn a_name_uses_only_the_free_space() {
        assert_eq!(name_limit(0.), 0);
        assert_eq!(name_limit(CONFLICT_WIDTH), 0);
        assert_eq!(name_limit(CONFLICT_WIDTH + 100.), 10);
        assert_eq!(name_limit(2_000.), LONGEST_NAME);
    }

    #[test]
    fn a_choice_replaces_only_its_place() {
        use DiffConflictResolution::{Both, Current, Incoming};
        let place = "<<<<<<< HEAD\r\nb\r\n||||||| base\nx\n=======\r\nc\n>>>>>>> feature\n";
        let text = format!("a\n{place}d\r\n{place}e");
        let file = DiffFile::parse_conflicts("file", &text).unwrap();
        let result = |choices: [_; 2]| with_choices(&text, &file, |index| choices[index]);
        assert_eq!(result([None, None]), text);
        assert_eq!(
            result([Some(Current), None]),
            format!("a\nb\r\nd\r\n{place}e")
        );
        assert_eq!(result([Some(Both), Some(Incoming)]), "a\nb\r\nc\nd\r\nc\ne");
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
        assert_eq!(write(&file, Some(&[b"old"]), "new").unwrap(), Written::Done);
        assert_eq!(
            write(&file, Some(&[b"old"]), "other").unwrap(),
            Written::Outdated
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), "new");
        // The file has the text already.
        assert_eq!(write(&file, Some(&[b"old"]), "new").unwrap(), Written::Done);
        assert_eq!(write(&file, None, "other").unwrap(), Written::Done);
        assert_eq!(fs::read_to_string(&file).unwrap(), "other");
        assert!(write(&folder.path().join("missing"), Some(&[b""]), "").is_err());
    }

    #[test]
    fn a_link_is_not_followed() {
        let folder = tempfile::tempdir().unwrap();
        let (file, link) = (folder.path().join("file"), folder.path().join("link"));
        fs::write(&file, "old").unwrap();
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(write(&link, Some(&[b"old"]), "new").is_err());
        assert!(write(&link, None, "new").is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "old");
    }

    /// Writes only the first bytes, like a full disk does.
    fn stop_early(file: &Path, content: &[u8]) -> io::Result<()> {
        fs::write(file, &content[..content.len().min(2)])?;
        Err(io::ErrorKind::StorageFull.into())
    }

    #[test]
    fn a_failed_writing_restores_the_file() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a.txt");
        fs::write(&file, "old").unwrap();
        // The old content needs no more space.
        let replace = |file: &Path, content: &[u8]| {
            if content == b"old" {
                fs::write(file, content)
            } else {
                stop_early(file, content)
            }
        };
        for expected in [Some(&[&b"old"[..]][..]), None] {
            let error = write_with(&file, expected, "new text", replace).unwrap_err();
            assert_eq!(error.error.kind(), io::ErrorKind::StorageFull);
            assert_eq!(error.remains, None);
            assert_eq!(fs::read_to_string(&file).unwrap(), "old");
        }
        // Another app deleted the file.
        fs::remove_file(&file).unwrap();
        let error = write_with(&file, None, "new text", replace).unwrap_err();
        assert_eq!(error.remains, None);
        assert!(!file.exists());
    }

    #[test]
    fn a_file_without_its_old_content_is_known() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a.txt");
        fs::write(&file, "old").unwrap();
        let error = write_with(&file, Some(&[b"old"]), "new text", stop_early).unwrap_err();
        let remains = error.remains.unwrap();
        assert_eq!(remains, fs::read(&file).unwrap());
        assert!(error.error.to_string().contains("not complete"));
        assert_eq!(
            write(&file, Some(&[b"old", &remains]), "new text").unwrap(),
            Written::Done
        );
    }

    #[test]
    fn a_file_without_permission_stays_as_it_is() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a.txt");
        fs::write(&file, "old").unwrap();
        let mut permissions = fs::metadata(&file).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&file, permissions).unwrap();
        let error = write(&file, Some(&[b"old"]), "new").unwrap_err();
        assert_eq!(error.remains, None, "the file has its content");
        assert_eq!(fs::read_to_string(&file).unwrap(), "old");
    }
}
