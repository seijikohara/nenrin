//! The editor for the text that resolves the conflicts of a file.

use std::{
    io,
    path::{Path, PathBuf},
};

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Window,
    component::{
        Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        diff::DiffFile,
        h_flex,
        input::{Editor, EditorState, InputEvent, Position, TabSize},
        v_flex,
    },
    div,
};
use similar::{Algorithm, DiffOp, capture_diff_slices};

use super::conflict::{WriteError, Written, footer, library_name, write};
use crate::{
    actions::{EDITOR_CONTEXT, SaveResult},
    drafts::{ConflictId, EditedResult},
    format,
    model::RepositoryModel,
    settings::Settings,
    theme::BODY,
    ui::dialogs::{self, Style},
};

/// The app saves the edited text again after each pause, so the text has a limit in
/// bytes. Larger files with conflicts need another editor.
pub(super) const EDITABLE_SIZE: usize = 1024 * 1024;

/// Git writes these characters around the versions, followed by a name.
const MARKERS: [&str; 4] = ["<<<<<<<", "|||||||", "=======", ">>>>>>>"];
/// The mark for UTF-8 at the start of a file. The editor would show it as a character.
const BYTE_ORDER_MARK: char = '\u{feff}';
/// The width of an indent. The editor does not know the settings of the project.
const TAB_SIZE: usize = 4;
/// The number of lines in a sentence. The user finds the other ones in the text.
const NAMED_LINES: usize = 3;

/// Lets the user write the content of a file with conflicts.
pub struct ResultEditor {
    model: Entity<RepositoryModel>,
    path: PathBuf,
    /// The conflict that the text resolves.
    conflict: Option<ConflictId>,
    /// The content of the file on the disk when the user started.
    original: String,
    /// The incomplete file on the disk after a failed writing.
    remains: Option<Vec<u8>>,
    /// The text without the changes of the user. `None` means that the user wrote the
    /// text before the page opened.
    initial: Option<SharedString>,
    field: Entity<EditorState>,
    is_changed: bool,
    /// The lines of the text that look like conflict markers.
    markers: Vec<usize>,
    is_saving: bool,
    /// The element that gets the focus after the end of the editor.
    next_focus: FocusHandle,
    _subscriptions: [Subscription; 2],
}

pub enum ResultEvent {
    /// The user changed the text.
    Changed,
    /// The app could write only this part of the file.
    Incomplete(Vec<u8>),
    /// The file on the disk has the text, or the user discarded it.
    Closed,
}

impl EventEmitter<ResultEvent> for ResultEditor {}

impl Focusable for ResultEditor {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl ResultEditor {
    /// Shows `result`. `is_new` means that the user did not change the text yet.
    pub fn new(
        model: Entity<RepositoryModel>,
        path: PathBuf,
        result: EditedResult,
        is_new: bool,
        next_focus: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let EditedResult {
            conflict,
            original,
            text,
        } = result;
        let text = SharedString::from(text);
        let markers = marker_lines(&text);
        let field = cx.new(|cx| {
            let mut field = EditorState::new(window, cx)
                .language(language(&path))
                .tab_size(indent(&text))
                .soft_wrap(Settings::get(cx).wraps_lines)
                .default_value(text.clone());
            if let Some(first) = markers.first() {
                let line = u32::try_from(first - 1).unwrap_or_default();
                field.set_cursor_position(Position::new(line, 0), window, cx);
            }
            field
        });
        let subscriptions = [
            cx.subscribe(&field, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.examine(cx);
                    cx.emit(ResultEvent::Changed);
                }
            }),
            cx.observe_global_in::<Settings>(window, |this, window, cx| {
                let wraps_lines = Settings::get(cx).wraps_lines;
                this.field
                    .update(cx, |field, cx| field.set_soft_wrap(wraps_lines, window, cx));
            }),
        ];
        Self {
            model,
            path,
            conflict,
            original,
            remains: None,
            initial: is_new.then_some(text),
            field,
            is_changed: !is_new,
            markers,
            is_saving: false,
            next_focus,
            _subscriptions: subscriptions,
        }
    }

    /// Permits the replacement of an incomplete file that the app wrote.
    pub fn with_incomplete_file(mut self, remains: Option<Vec<u8>>) -> Self {
        self.remains = remains;
        self
    }

    pub fn text(&self, cx: &App) -> SharedString {
        self.field.read(cx).value()
    }

    /// Returns the height of a line on the screen.
    #[cfg(test)]
    pub fn line_height(&self, cx: &App) -> Option<gpui_kit::Pixels> {
        let caret = self.field.read(cx).prepaint_caret_geometry()?;
        Some(caret.line_height())
    }

    /// Returns the text if the user changed it.
    pub fn result(&self, cx: &App) -> Option<EditedResult> {
        self.is_changed.then(|| EditedResult {
            conflict: self.conflict,
            original: self.original.clone(),
            text: self.text(cx).to_string(),
        })
    }

    /// Finds out what the footer says about the text.
    fn examine(&mut self, cx: &mut Context<Self>) {
        let text = self.text(cx);
        self.is_changed = self.initial.as_ref() != Some(&text);
        self.markers = marker_lines(&text);
        cx.notify();
    }

    /// Writes the text to the file, but asks first if it contains conflict markers.
    fn save(&mut self, _: &SaveResult, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_saving {
            return;
        }
        let handle = window.window_handle();
        if self.markers.is_empty() {
            self.write(false, handle, cx);
            return;
        }
        let explanation = format!(
            "The text has conflict markers in {}. Remove them before you mark the file as \
             resolved.",
            lines(&self.markers)
        );
        let style = Style::new("Save with conflict markers?", "Save").dangerous();
        self.ask(style, explanation, window, cx, move |this, cx| {
            this.write(false, handle, cx);
        });
    }

    /// Writes the text to the file. `replaces_changes` means that the user knows about
    /// the changes of another app.
    fn write(&mut self, replaces_changes: bool, window: AnyWindowHandle, cx: &mut Context<Self>) {
        if self.is_saving {
            return;
        }
        self.is_saving = true;
        cx.notify();
        let text = self.text(cx);
        let writing = cx.background_spawn({
            let file = self.model.read(cx).repository().root().join(&self.path);
            let (original, remains) = (self.original.clone(), self.remains.clone());
            let text = text.clone();
            async move {
                let content = for_file(&original, &text);
                let expected = [Some(original.as_bytes()), remains.as_deref()];
                let expected: Vec<&[u8]> = expected.into_iter().flatten().collect();
                let expected = (!replaces_changes).then_some(&*expected);
                match write(&file, expected, &content) {
                    Err(WriteError { error, .. })
                        if error.kind() == io::ErrorKind::NotFound && !replaces_changes =>
                    {
                        Ok((Written::Outdated, content))
                    }
                    result => result.map(|written| (written, content)),
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let result = writing.await;
            // The window or the editor can be gone.
            let _ = window.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| this.finish(&text, result, window, cx))
            });
        })
        .detach();
    }

    pub(super) fn finish(
        &mut self,
        text: &SharedString,
        result: Result<(Written, String), WriteError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.is_saving = false;
        cx.notify();
        match result {
            Ok((Written::Done, content)) => {
                self.model.update(cx, |model, cx| model.refresh(cx));
                if self.text(cx) == *text {
                    self.close(window, cx);
                    return;
                }
                // The user continued to write in the meantime.
                self.original = content;
                self.remains = None;
                self.initial = Some(text.clone());
                self.examine(cx);
                cx.emit(ResultEvent::Changed);
            }
            Ok((Written::Outdated, _)) => {
                let handle = window.window_handle();
                let path = self.path.display();
                let explanation = format!(
                    "Another app changed or deleted {path} after you started to edit. Your text \
                     replaces the file. Nenrin cannot undo this."
                );
                let style = Style::new("Replace the changed file?", "Replace").dangerous();
                self.ask(style, explanation, window, cx, move |this, cx| {
                    this.write(true, handle, cx);
                });
            }
            Err(error) => {
                if let Some(remains) = &error.remains {
                    self.remains = Some(remains.clone());
                    cx.emit(ResultEvent::Incomplete(remains.clone()));
                }
                error.show(&self.path, window, cx);
            }
        }
    }

    fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_changed {
            self.close(window, cx);
            return;
        }
        let handle = window.window_handle();
        let explanation = format!(
            "The file {} stays as it is on the disk. Nenrin cannot undo this.",
            self.path.display()
        );
        let style = Style::new("Discard your edits?", "Discard edits").dangerous();
        self.ask(style, explanation, window, cx, move |_, cx| {
            let this = cx.entity();
            // The dialog uses the window until the end of its command.
            cx.defer(move |cx| {
                // The window can be closed.
                let _ = handle.update(cx, |_, window, cx| {
                    this.update(cx, |this, cx| this.close(window, cx));
                });
            });
        });
    }

    fn close(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.next_focus.focus(window, cx);
        cx.emit(ResultEvent::Closed);
    }

    /// Asks a question about the text. `act` runs after the user agrees.
    fn ask(
        &self,
        style: Style,
        explanation: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        act: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let this = cx.weak_entity();
        let act = move |_, cx: &mut App| {
            // Another command can have closed the editor.
            let _ = this.update(cx, |this, cx| act(this, cx));
        };
        dialogs::confirm_all(style, explanation, Vec::new(), act, window, cx);
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let state = if self.markers.is_empty() {
            "No conflict markers left".to_owned()
        } else {
            format!("Conflict markers in {}", lines(&self.markers))
        };
        let buttons = h_flex()
            .flex_none()
            .gap_2()
            .child(
                Button::new("discard-edits")
                    .outline()
                    .small()
                    .label("Discard edits")
                    .disabled(self.is_saving)
                    .on_click(cx.listener(|this, _, window, cx| this.discard(window, cx))),
            )
            .child(
                Button::new("save-result")
                    .primary()
                    .small()
                    .label("Save")
                    .tooltip_with_action("Save the file", &SaveResult, Some(EDITOR_CONTEXT))
                    .disabled(self.is_saving)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.save(&SaveResult, window, cx);
                    })),
            );
        footer(state, buttons, cx)
    }
}

impl Render for ResultEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .min_w_0()
            .key_context(EDITOR_CONTEXT)
            .on_action(cx.listener(Self::save))
            .child(
                div().flex_1().min_h_0().child(
                    Editor::new(&self.field)
                        .h_full()
                        .appearance(false)
                        .bordered(false)
                        // The usual size of the library does not follow the settings.
                        .text_size(BODY)
                        .aria_label("Result"),
                ),
            )
            .child(self.render_footer(cx))
    }
}

/// Returns the reason why the editor cannot show the content of a file.
pub(super) fn obstacle(content: &str) -> Option<String> {
    if content.len() > EDITABLE_SIZE {
        let limit = EDITABLE_SIZE / (1024 * 1024);
        return Some(format!(
            "The file is larger than {limit} MiB. Open it in an editor."
        ));
    }
    let position = content.find("\r\r\n")?;
    let number = content[..position].matches('\n').count() + 1;
    // The editor would remove one of the carriage returns.
    Some(format!(
        "The end of line {} has more than one carriage return. Open the file in an editor.",
        format::digits(number)
    ))
}

/// Returns the content of a file as the editor shows it. The editor uses only one kind
/// of line ending.
pub(super) fn for_editor(content: &str) -> String {
    content
        .strip_prefix(BYTE_ORDER_MARK)
        .unwrap_or(content)
        .replace("\r\n", "\n")
}

/// Returns the content for a file that had the content `original`. The text gets the
/// byte order mark and the line endings of the file.
fn for_file(original: &str, text: &str) -> String {
    // Text from the clipboard can have other line endings.
    let text = text.replace("\r\n", "\n");
    let mark = original.starts_with(BYTE_ORDER_MARK);
    let endings = original.matches('\n').count();
    let windows_endings = original.matches("\r\n").count();
    let text = if windows_endings == 0 {
        text
    } else if windows_endings == endings {
        text.replace('\n', "\r\n")
    } else {
        with_mixed_endings(original, &text, windows_endings * 2 > endings)
    };
    if mark {
        format!("{BYTE_ORDER_MARK}{text}")
    } else {
        text
    }
}

/// Adds the line endings of a file with both kinds. A line of the file keeps its ending,
/// and a new line gets the more frequent one.
fn with_mixed_endings(original: &str, text: &str, prefers_windows: bool) -> String {
    let shown = for_editor(original);
    let old: Vec<&str> = shown.split_inclusive('\n').collect();
    let new: Vec<&str> = text.split_inclusive('\n').collect();
    let old_endings: Vec<bool> = original
        .split_inclusive('\n')
        .map(|line| line.ends_with("\r\n"))
        .collect();
    let mut endings = vec![prefers_windows; new.len()];
    for operation in capture_diff_slices(Algorithm::Myers, &old, &new) {
        if let DiffOp::Equal {
            old_index,
            new_index,
            len,
        } = operation
        {
            endings[new_index..new_index + len]
                .copy_from_slice(&old_endings[old_index..old_index + len]);
        }
    }
    new.iter()
        .zip(endings)
        .map(|(line, is_windows)| match line.strip_suffix('\n') {
            Some(line) if is_windows => format!("{line}\r\n"),
            _ => (*line).to_owned(),
        })
        .collect()
}

/// Returns the numbers of the lines that look like conflict markers.
fn marker_lines(text: &str) -> Vec<usize> {
    let is_marker = |line: &str| {
        MARKERS.iter().any(|marker| {
            line.strip_prefix(marker)
                .is_some_and(|rest| rest.trim_end().is_empty() || rest.starts_with(' '))
        })
    };
    text.lines()
        .zip(1..)
        .filter(|(line, _)| is_marker(line))
        .map(|(_, number)| number)
        .collect()
}

/// Names lines in a sentence, such as "lines 2, 4, and 6".
fn lines(numbers: &[usize]) -> String {
    let named: Vec<String> = numbers
        .iter()
        .take(NAMED_LINES)
        .map(|&number| format::digits(number))
        .collect();
    let others = numbers.len() - named.len();
    match &*named {
        [line] => format!("line {line}"),
        [first, second] => format!("lines {first} and {second}"),
        named if others > 0 => format!(
            "lines {}, and {}",
            named.join(", "),
            format::count(others, "other line")
        ),
        [named @ .., last] => format!("lines {}, and {last}", named.join(", ")),
        [] => String::new(),
    }
}

/// Returns the indent of a text. Some formats, such as Makefiles, need tabs.
fn indent(text: &str) -> TabSize {
    let count = |indent| text.lines().filter(|line| line.starts_with(indent)).count();
    TabSize {
        tab_size: TAB_SIZE,
        hard_tabs: count('\t') > count(' '),
    }
}

/// Returns the name of the language for the colors.
fn language(path: &Path) -> SharedString {
    // The library finds the language only for a file with a difference.
    DiffFile::parse_conflicts(library_name(path), "")
        .map(|file| file.language())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_without_a_change_gives_the_same_file() {
        for content in [
            "",
            "one",
            "one\ntwo\n",
            "one\r\ntwo\r\n",
            "one\r\ntwo",
            "\u{feff}one\r\n",
            "\u{feff}one\n",
            "one\ntwo\r\nthree\n",
            "one\r\ntwo\r\nthree\nfour",
        ] {
            let shown = for_editor(content);
            assert!(!shown.contains(['\r', '\u{feff}']), "{content:?}");
            assert_eq!(for_file(content, &shown), content);
        }
    }

    #[test]
    fn a_carriage_return_inside_a_line_stays() {
        for content in ["a\rb\r\nc\r\n", "a\rb\n", "a\r\nb\r", "a\r\rb"] {
            assert_eq!(for_file(content, &for_editor(content)), content);
            assert_eq!(obstacle(content), None);
        }
    }

    #[test]
    fn a_line_with_two_carriage_returns_prevents_the_edit() {
        let reason = obstacle("a\nb\r\r\nc\r\r\n").unwrap();
        assert!(reason.contains("line 2"), "{reason}");
    }

    #[test]
    fn new_lines_have_the_ending_of_the_file() {
        assert_eq!(for_file("a\r\nb\r\n", "a\nc\nb\n"), "a\r\nc\r\nb\r\n");
        assert_eq!(for_file("a\nb\n", "a\r\nc\r\nb"), "a\nc\nb");
        assert_eq!(for_file("a\nb", "a\nb\n"), "a\nb\n");
        // The other lines of a file with both endings stay the same.
        let original = "a\r\nb\nc\r\nd\ne\r\n";
        assert_eq!(
            for_file(original, "a\nb\nx\nd\nz\n"),
            "a\r\nb\nx\r\nd\nz\r\n"
        );
        assert_eq!(for_file("a\nb\r\nc\n", "x\nb\nc"), "x\nb\r\nc");
    }

    #[test]
    fn the_editor_finds_the_conflict_markers() {
        let text = "a\n<<<<<<< HEAD\nb\n||||||| base\n=======\nc\n>>>>>>> feature\n\
                    <<<<<<<x\n========\n =======\n";
        assert_eq!(marker_lines(text), [2, 4, 5, 7]);
        assert!(marker_lines("a\n").is_empty());
    }

    #[test]
    fn a_sentence_names_only_some_lines() {
        assert_eq!(lines(&[2]), "line 2");
        assert_eq!(lines(&[2, 4]), "lines 2 and 4");
        assert_eq!(lines(&[2, 4, 1_006]), "lines 2, 4, and 1,006");
        assert_eq!(lines(&[2, 4, 6, 8]), "lines 2, 4, 6, and 1 other line");
        assert_eq!(lines(&[2, 4, 6, 8, 9]), "lines 2, 4, 6, and 2 other lines");
    }

    #[test]
    fn the_indent_is_the_one_of_the_text() {
        assert!(indent("all:\n\techo\n").hard_tabs);
        assert!(!indent("fn a() {\n    b();\n}\n").hard_tabs);
    }
}
