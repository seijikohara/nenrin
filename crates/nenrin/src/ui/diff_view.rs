//! The two versions of a file, with commands for hunks and lines.

use std::{collections::BTreeSet, ops::Range, path::PathBuf, rc::Rc};

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription, Window,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        diff::{
            Diff, DiffAnnotation, DiffEvent, DiffFile, DiffHunkSeparator, DiffLinePosition,
            DiffLineRange, DiffMode, DiffSide, DiffState,
        },
        empty::Empty,
        h_flex, v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    text,
};
use nenrin_git::{
    ChangeKind, DiffContent, FileDiff, Fingerprint, Hunk, LfsFile, Line, LineKind, LineSelection,
    PatchTarget,
};

use super::elements::{empty, explained, one_line, reading};
use crate::{
    assets::IconName,
    format,
    settings::{DiffLayout, Settings},
    theme::{BODY, CAPTION},
};

/// The user applies lines or a hunk.
#[derive(Clone, Debug)]
pub enum DiffViewEvent {
    Apply {
        target: PatchTarget,
        path: PathBuf,
        lines: LineSelection,
        /// The difference with the lines.
        fingerprint: Fingerprint,
    },
}

/// Shows the difference of one file.
pub struct DiffView {
    content: Content,
    /// The commands for hunks and lines, in the order of the buttons.
    targets: Vec<PatchTarget>,
    /// Whether an operation changes the file. The lines are then outdated, so the
    /// commands wait for the next difference.
    is_busy: bool,
    state: Entity<DiffState>,
    /// The name of the file for the library. It has no special characters.
    name: SharedString,
    _subscriptions: [Subscription; 2],
}

enum Content {
    Nothing(SharedString),
    Reading,
    Failed(SharedString),
    File(Rc<FileDiff>),
}

impl EventEmitter<DiffViewEvent> for DiffView {}

impl Focusable for DiffView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.state.focus_handle(cx)
    }
}

impl DiffView {
    /// Creates a view without a file. `text` tells the user what to select.
    pub fn new(text: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        let state = cx.new(|cx| {
            DiffState::new([], cx)
                .with_mode(mode(cx))
                // The engine already limits the unchanged lines.
                .with_context_lines(None)
        });
        let subscriptions = [
            cx.subscribe(&state, |_, _, event, cx| {
                if matches!(event, DiffEvent::SelectionChanged(_)) {
                    cx.notify();
                }
            }),
            cx.observe_global::<Settings>(|this, cx| {
                let mode = mode(cx);
                this.state.update(cx, |state, cx| state.set_mode(mode, cx));
                cx.notify();
            }),
        ];
        Self {
            content: Content::Nothing(text.into()),
            targets: Vec::new(),
            is_busy: false,
            state,
            name: SharedString::default(),
            _subscriptions: subscriptions,
        }
    }

    /// Shows that no file is selected.
    pub fn clear(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.content = Content::Nothing(text.into());
        self.set_files([], cx);
    }

    /// Shows that the difference is not available yet. The previous file stays
    /// visible if `keeps_file` is true, so a refresh does not flicker.
    pub fn set_reading(&mut self, keeps_file: bool, cx: &mut Context<Self>) {
        if !keeps_file || !matches!(self.content, Content::File(_)) {
            self.content = Content::Reading;
            cx.notify();
        }
    }

    pub fn set_error(&mut self, error: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.content = Content::Failed(error.into());
        self.set_files([], cx);
    }

    /// Shows a file. `targets` are the commands for its hunks and lines.
    pub fn set_file(&mut self, file: FileDiff, targets: Vec<PatchTarget>, cx: &mut Context<Self>) {
        let is_same = matches!(&self.content, Content::File(current) if **current == file);
        self.targets = targets;
        if is_same {
            cx.notify();
            return;
        }
        self.name = safe_name(&file);
        let files = patch(&file, &self.name)
            .and_then(|patch| {
                DiffFile::parse(&patch)
                    .inspect_err(|error| log::error!("the patch is not valid: {error}"))
                    .ok()
            })
            .unwrap_or_default();
        self.content = Content::File(Rc::new(file));
        self.set_files(files, cx);
    }

    /// Disables or enables the commands for hunks and lines.
    pub fn set_busy(&mut self, is_busy: bool, cx: &mut Context<Self>) {
        if self.is_busy != is_busy {
            self.is_busy = is_busy;
            cx.notify();
        }
    }

    /// Returns the file that the view shows.
    pub fn file(&self) -> Option<&FileDiff> {
        match &self.content {
            Content::File(file) => Some(file),
            _ => None,
        }
    }

    fn set_files(&mut self, files: impl IntoIterator<Item = DiffFile>, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, cx| state.set_files(files, cx));
        cx.notify();
    }

    /// Moves to the next or the previous change.
    pub fn step(&self, is_forward: bool, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            if is_forward {
                state.next_change(cx);
            } else {
                state.previous_change(cx);
            }
        });
    }

    /// Returns the changed lines in the selection of the user.
    fn selected_lines(&self, cx: &App) -> LineSelection {
        let range = self.state.read(cx).selected_lines();
        match (&self.content, range) {
            (Content::File(file), Some(range)) => lines_in_range(hunks(file), &range),
            _ => LineSelection::new(),
        }
    }

    /// Requests a command for lines of `drawn`, which is the difference that the user sees.
    fn apply(
        &mut self,
        target: PatchTarget,
        drawn: &Rc<FileDiff>,
        lines: LineSelection,
        cx: &mut Context<Self>,
    ) {
        // Another difference arrived after the latest drawing. The lines have other numbers.
        let file = match &self.content {
            Content::File(file) if Rc::ptr_eq(file, drawn) => file,
            _ => return,
        };
        // The second click of a double click arrives before the next drawing.
        if self.is_busy {
            return;
        }
        cx.emit(DiffViewEvent::Apply {
            target,
            path: file.path.clone(),
            lines,
            fingerprint: file.fingerprint,
        });
        self.set_busy(true, cx);
        self.state
            .update(cx, |state, cx| state.set_selected_lines(None, cx));
    }

    /// Shows the commands for the selected lines.
    fn render_selection(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.targets.is_empty() {
            return None;
        }
        let lines = self.selected_lines(cx);
        if lines.is_empty() {
            return None;
        }
        let Content::File(file) = &self.content else {
            return None;
        };
        let theme = cx.theme();
        let count = format::count(lines.len(), "changed line");
        let buttons = self.targets.iter().map(|&target| {
            let (file, lines) = (file.clone(), lines.clone());
            Button::new(("apply", target as usize))
                .small()
                .map(|button| match target {
                    PatchTarget::Discard => button.outline(),
                    PatchTarget::Stage | PatchTarget::Unstage => button.primary(),
                })
                .label(format!("{} lines", verb(target)))
                .disabled(self.is_busy)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.apply(target, &file, lines.clone(), cx);
                }))
        });
        Some(
            h_flex()
                .flex_none()
                .h_10()
                .gap_2()
                .px_4()
                .border_t_1()
                .border_color(theme.border)
                .bg(theme.sidebar)
                .text_size(BODY)
                .child(div().flex_1().child(text!(format!("{count} selected"))))
                .children(buttons)
                .into_any_element(),
        )
    }

    fn render_file(&self, file: &Rc<FileDiff>, cx: &mut Context<Self>) -> AnyElement {
        let hunks = hunks(file);
        if hunks.is_empty() {
            return notice(file).into_any_element();
        }
        let settings = Settings::get(cx);
        let annotations = annotations(hunks, &self.name);
        let this = cx.weak_entity();
        let (file, targets, is_busy) = (file.clone(), self.targets.clone(), self.is_busy);
        Diff::new(&self.state)
            .size_full()
            .header_visible(false)
            .soft_wrap(settings.wraps_lines)
            .hunk_separator(DiffHunkSeparator::None)
            .annotations(annotations)
            .render_annotation(move |annotation, _, cx| {
                let index = hunk_of(annotation);
                let Some(hunk) = index.and_then(|index| self::hunks(&file).get(index)) else {
                    return div().into_any_element();
                };
                let index = index.unwrap_or_default();
                let buttons = targets.iter().map(|&target| {
                    let (this, file) = (this.clone(), file.clone());
                    let lines = hunk_lines(index, hunk);
                    Button::new(("hunk", index * PatchTarget::COUNT + target as usize))
                        .ghost()
                        .xsmall()
                        .label(format!("{} hunk", verb(target)))
                        .disabled(is_busy)
                        .on_click(move |_, _, cx| {
                            // The view can be gone.
                            let _ = this.update(cx, |this, cx| {
                                this.apply(target, &file, lines.clone(), cx);
                            });
                        })
                });
                let theme = cx.theme();
                h_flex()
                    .w_full()
                    .h_7()
                    .gap_2()
                    .px_3()
                    .bg(theme.sidebar)
                    .text_size(CAPTION)
                    .text_color(theme.muted_foreground)
                    .when(index > 0, |this| {
                        this.border_t_1().border_color(theme.border)
                    })
                    // A long line makes the row wider than the window, so the
                    // buttons are at the start.
                    .children(buttons)
                    .child(
                        one_line(("position", index), position(hunk))
                            .font_family(theme.mono_font_family.clone())
                            .flex_1(),
                    )
                    .into_any_element()
            })
            .into_any_element()
    }
}

impl Render for DiffView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.content {
            Content::Nothing(text) => empty(IconName::FileDiff, text.clone()).into_any_element(),
            Content::Reading => reading("Reading the changes…", cx).into_any_element(),
            Content::Failed(error) => {
                let title = "Git cannot show the changes";
                explained(IconName::CircleAlert, title, error.clone()).into_any_element()
            }
            Content::File(file) => self.render_file(&file.clone(), cx),
        };
        v_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .child(div().flex_1().min_h_0().child(content))
            .children(self.render_selection(cx))
    }
}

/// The number of variants gives every button of a hunk its own identifier.
trait Count {
    const COUNT: usize;
}

impl Count for PatchTarget {
    const COUNT: usize = 3;
}

fn mode(cx: &App) -> DiffMode {
    match Settings::get(cx).diff_layout {
        DiffLayout::Unified => DiffMode::Unified,
        DiffLayout::Split => DiffMode::Split,
    }
}

const fn verb(target: PatchTarget) -> &'static str {
    match target {
        PatchTarget::Stage => "Stage",
        PatchTarget::Unstage => "Unstage",
        PatchTarget::Discard => "Discard",
    }
}

fn hunks(file: &FileDiff) -> &[Hunk] {
    match &file.content {
        DiffContent::Text(hunks) => hunks,
        _ => &[],
    }
}

/// Explains why a file has no lines to show.
fn notice(file: &FileDiff) -> Empty {
    let (icon, title, explanation) = match &file.content {
        DiffContent::Text(_) => match (file.kind, &file.old_path) {
            (ChangeKind::Renamed | ChangeKind::Copied, Some(old_path)) => (
                IconName::FileText,
                "The content is the same",
                format!("The previous path is {}.", old_path.display()),
            ),
            (ChangeKind::Added | ChangeKind::Untracked, _) => (
                IconName::File,
                "The file is empty",
                "The new file has no content.".to_owned(),
            ),
            _ => (
                IconName::FileText,
                "The text is the same",
                "Only the permissions of the file or its spaces changed.".to_owned(),
            ),
        },
        DiffContent::Binary => (
            IconName::File,
            "This is not a text file",
            "Nenrin shows the changes of text files.".to_owned(),
        ),
        DiffContent::TooLarge => (
            IconName::FileText,
            "The change is very large",
            "Open the file in an editor to see the changes.".to_owned(),
        ),
        DiffContent::Submodule { from, to } => {
            let commit = |id: &Option<_>| {
                id.map_or("no commit".to_owned(), |id: nenrin_git::Oid| id.short())
            };
            (
                IconName::FolderGit2,
                "The submodule has another commit",
                format!(
                    "The commit changed from {} to {}.",
                    commit(from),
                    commit(to)
                ),
            )
        }
        DiffContent::Lfs { from, to } => (
            IconName::File,
            "The file is in Git LFS",
            lfs_explanation(file.kind, from.as_ref(), to.as_ref()),
        ),
    };
    explained(icon, title, explanation)
}

/// Describes the sizes of both versions of a file in Git LFS.
fn lfs_explanation(kind: ChangeKind, from: Option<&LfsFile>, to: Option<&LfsFile>) -> String {
    let size = |file: &LfsFile| format::size(file.size);
    match (from.map(size), to.map(size)) {
        (Some(from), Some(to)) if from == to => format!("The content changed. The size is {to}."),
        (Some(from), Some(to)) => format!("The size changed from {from} to {to}."),
        (Some(from), None) if kind == ChangeKind::Deleted => format!("The size was {from}."),
        (Some(from), None) => format!(
            "The current version is not in Git LFS. The size of the previous one was {from}."
        ),
        (None, Some(to)) if matches!(kind, ChangeKind::Added | ChangeKind::Untracked) => {
            format!("The size is {to}.")
        }
        (None, Some(to)) => {
            format!("The previous version is not in Git LFS. The size of the current one is {to}.")
        }
        (None, None) => String::new(),
    }
}

/// Describes the position of a hunk, such as "Line 12, fn main()".
fn position(hunk: &Hunk) -> String {
    let (start, count) = if hunk.new.1 == 0 { hunk.old } else { hunk.new };
    let lines = match count {
        0 | 1 => format!("Line {}", start.max(1)),
        _ => format!("Lines {start}–{}", start + count - 1),
    };
    let heading = hunk.heading.trim();
    if heading.is_empty() {
        lines
    } else {
        format!("{lines}, {heading}")
    }
}

/// Returns a path without the characters that end or escape a path in a patch.
/// The library finds the language with the extension.
fn safe_name(file: &FileDiff) -> SharedString {
    file.path
        .to_string_lossy()
        .chars()
        .map(|letter| {
            if letter.is_control() || matches!(letter, '"' | '\\') {
                '_'
            } else {
                letter
            }
        })
        .collect::<String>()
        .into()
}

/// Writes a patch in the format of Git for the library.
fn patch(file: &FileDiff, name: &str) -> Option<String> {
    let hunks = hunks(file);
    if hunks.is_empty() {
        return None;
    }
    let mut patch = format!("diff --git a/{name} b/{name}\n");
    let is_new = matches!(file.kind, ChangeKind::Added | ChangeKind::Untracked);
    let is_deleted = file.kind == ChangeKind::Deleted;
    if is_new {
        patch.push_str("new file mode 100644\n--- /dev/null\n");
    } else {
        if is_deleted {
            patch.push_str("deleted file mode 100644\n");
        }
        patch.push_str(&format!("--- a/{name}\n"));
    }
    if is_deleted {
        patch.push_str("+++ /dev/null\n");
    } else {
        patch.push_str(&format!("+++ b/{name}\n"));
    }
    for hunk in hunks {
        let ((old_start, old_count), (new_start, new_count)) = (hunk.old, hunk.new);
        patch.push_str(&format!(
            "@@ -{old_start},{old_count} +{new_start},{new_count} @@\n"
        ));
        for line in &hunk.lines {
            patch.push(match line.kind {
                LineKind::Context => ' ',
                LineKind::Added => '+',
                LineKind::Removed => '-',
            });
            patch.push_str(&line.text);
            patch.push('\n');
            if line.lacks_line_break {
                patch.push_str("\\ No newline at end of file\n");
            }
        }
    }
    Some(patch)
}

/// Returns the places for the commands of the hunks: the start of the file for
/// the first hunk, and the last line of the previous hunk for all others.
fn annotations(hunks: &[Hunk], name: &SharedString) -> Vec<DiffAnnotation> {
    let last_line = |hunk: &Hunk| {
        let line = hunk.lines.last()?;
        let (side, number) = side_and_number(line)?;
        Some(DiffLinePosition::new(name.clone(), side, number))
    };
    (0..hunks.len())
        .filter_map(|index| {
            let id = ("hunk", index);
            Some(match index.checked_sub(1) {
                None => DiffAnnotation::file(id, name.clone()),
                Some(previous) => {
                    DiffAnnotation::line(id, last_line(&hunks[previous])?).full_width()
                }
            })
        })
        .collect()
}

/// Returns the number of the hunk that an annotation introduces.
fn hunk_of(annotation: &DiffAnnotation) -> Option<usize> {
    match annotation.id() {
        gpui_kit::ElementId::NamedInteger(_, index) => usize::try_from(*index).ok(),
        _ => None,
    }
}

/// Returns the side that shows a line, and the number of the line on this side.
fn side_and_number(line: &Line) -> Option<(DiffSide, usize)> {
    let (side, number) = match line.kind {
        LineKind::Removed => (DiffSide::Original, line.old_number),
        LineKind::Context | LineKind::Added => (DiffSide::Modified, line.new_number),
    };
    Some((side, usize::try_from(number?).ok()?))
}

/// Selects all changed lines of a hunk.
fn hunk_lines(index: usize, hunk: &Hunk) -> LineSelection {
    changed_lines(index, hunk, 0..hunk.lines.len())
}

fn changed_lines(index: usize, hunk: &Hunk, range: Range<usize>) -> LineSelection {
    range
        .filter(|&line| hunk.lines[line].kind != LineKind::Context)
        .map(|line| (index, line))
        .collect()
}

/// Finds the changed lines in a range of the library. A range on one side
/// contains only lines of this side. A range over both sides contains all lines
/// between its ends in the order of the patch.
fn lines_in_range(hunks: &[Hunk], range: &DiffLineRange) -> LineSelection {
    let number_on = |line: &Line, side: DiffSide| {
        let number = match side {
            DiffSide::Original => line.old_number,
            DiffSide::Modified => line.new_number,
        };
        number.and_then(|number| usize::try_from(number).ok())
    };
    let all = || {
        hunks
            .iter()
            .enumerate()
            .flat_map(|(hunk, content)| (0..content.lines.len()).map(move |line| (hunk, line)))
    };
    let line_at = |(hunk, line): (usize, usize)| &hunks[hunk].lines[line];
    let is_changed = |position: &(usize, usize)| line_at(*position).kind != LineKind::Context;

    if range.side() == range.end_side() {
        let numbers = range.start().min(range.end())..=range.start().max(range.end());
        return all()
            .filter(is_changed)
            .filter(|&position| {
                number_on(line_at(position), range.side())
                    .is_some_and(|number| numbers.contains(&number))
            })
            .collect();
    }
    let find =
        |side, number| all().find(|&position| number_on(line_at(position), side) == Some(number));
    let ends = (
        find(range.side(), range.start()),
        find(range.end_side(), range.end()),
    );
    let (Some(start), Some(end)) = ends else {
        return BTreeSet::new();
    };
    let positions = start.min(end)..=start.max(end);
    all()
        .filter(is_changed)
        .filter(|position| positions.contains(position))
        .collect()
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use nenrin_git::{DiffOptions, DiffTarget, testing::TestRepository};

    use super::*;
    use crate::settings::Values;

    /// Reads the difference of a file with changes in two places.
    fn two_hunks() -> FileDiff {
        let test = TestRepository::new();
        let lines: Vec<String> = (1..=30).map(|number| format!("line {number}")).collect();
        test.commit_file("a.rs", &(lines.join("\n") + "\n"), "Add a file");
        let mut changed = lines;
        changed[1] = "changed 2".to_owned();
        changed.insert(2, "added 3".to_owned());
        changed.remove(28);
        test.write("a.rs", changed.join("\n") + "\n");
        let target = DiffTarget::Unstaged {
            path: "a.rs".into(),
        };
        test.repository()
            .diff(&target, DiffOptions::default())
            .unwrap()
    }

    /// Returns the texts of the selected lines with their sign.
    fn texts(file: &FileDiff, lines: &LineSelection) -> Vec<String> {
        lines
            .iter()
            .map(|&(hunk, line)| {
                let line = &hunks(file)[hunk].lines[line];
                let sign = match line.kind {
                    LineKind::Context => ' ',
                    LineKind::Added => '+',
                    LineKind::Removed => '-',
                };
                format!("{sign}{}", line.text)
            })
            .collect()
    }

    #[test]
    fn the_library_understands_the_patch() {
        let file = two_hunks();
        let patch = patch(&file, "a.rs").unwrap();
        let files = DiffFile::parse(&patch).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path(), "a.rs");
        assert_eq!(files[0].language(), "rust");
        assert_eq!((files[0].additions(), files[0].deletions()), (2, 2));
    }

    #[test]
    fn new_and_deleted_files_have_one_side() {
        let test = TestRepository::new();
        test.commit_file("old.txt", "one\n", "Add a file");
        std::fs::remove_file(test.repository().root().join("old.txt")).unwrap();
        test.write("new.txt", "two");
        for (path, additions, deletions) in [("old.txt", 0, 1), ("new.txt", 1, 0)] {
            let target = DiffTarget::Unstaged { path: path.into() };
            let file = test
                .repository()
                .diff(&target, DiffOptions::default())
                .unwrap();
            let patch = patch(&file, path).unwrap();
            let files = DiffFile::parse(&patch).unwrap();
            assert_eq!(files[0].path(), path);
            assert_eq!(
                (files[0].additions(), files[0].deletions()),
                (additions, deletions)
            );
        }
    }

    #[test]
    fn a_file_in_git_lfs_has_its_sizes() {
        let file = |size| LfsFile {
            hash: "1".repeat(64),
            size,
        };
        let (small, large) = (file(4), file(5_000_000));
        for (kind, from, to, text) in [
            (
                ChangeKind::Untracked,
                None,
                Some(&small),
                "The size is 4 bytes.",
            ),
            (ChangeKind::Added, None, Some(&large), "The size is 5 MB."),
            (
                ChangeKind::Deleted,
                Some(&small),
                None,
                "The size was 4 bytes.",
            ),
            (
                ChangeKind::Modified,
                Some(&small),
                Some(&large),
                "The size changed from 4 bytes to 5 MB.",
            ),
            (
                ChangeKind::Modified,
                Some(&large),
                Some(&file(5_000_001)),
                "The content changed. The size is 5 MB.",
            ),
            (
                ChangeKind::Modified,
                None,
                Some(&small),
                "The previous version is not in Git LFS. The size of the current one is 4 bytes.",
            ),
            (
                ChangeKind::Modified,
                Some(&small),
                None,
                "The current version is not in Git LFS. The size of the previous one was 4 bytes.",
            ),
        ] {
            assert_eq!(lfs_explanation(kind, from, to), text);
        }
    }

    #[test]
    fn a_name_has_no_special_characters() {
        let file = FileDiff {
            path: "a\n\"b\".rs".into(),
            ..two_hunks()
        };
        assert_eq!(safe_name(&file), "a__b_.rs");
        let patch = patch(&file, &safe_name(&file)).unwrap();
        assert_eq!(DiffFile::parse(&patch).unwrap()[0].language(), "rust");
    }

    #[test]
    fn a_range_on_one_side_has_lines_of_this_side() {
        let file = two_hunks();
        let lines = |range: DiffLineRange| texts(&file, &lines_in_range(hunks(&file), &range));
        let new = DiffLineRange::new("a.rs", DiffSide::Modified, 1, 5);
        assert_eq!(lines(new), ["+changed 2", "+added 3"]);
        let old = DiffLineRange::new("a.rs", DiffSide::Original, 5, 1);
        assert_eq!(lines(old), ["-line 2"]);
        let context = DiffLineRange::new("a.rs", DiffSide::Modified, 4, 5);
        assert!(lines(context).is_empty());
    }

    #[test]
    fn a_range_over_both_sides_follows_the_patch() {
        let file = two_hunks();
        let range =
            DiffLineRange::new("a.rs", DiffSide::Original, 2, 2).with_end_side(DiffSide::Modified);
        assert_eq!(
            texts(&file, &lines_in_range(hunks(&file), &range)),
            ["-line 2", "+changed 2"]
        );
    }

    #[test]
    fn a_hunk_has_all_its_changed_lines() {
        let file = two_hunks();
        let hunks = hunks(&file);
        assert_eq!(hunks.len(), 2);
        assert_eq!(
            texts(&file, &hunk_lines(0, &hunks[0])),
            ["-line 2", "+changed 2", "+added 3"]
        );
        assert_eq!(texts(&file, &hunk_lines(1, &hunks[1])), ["-line 28"]);
        assert_eq!(annotations(hunks, &"a.rs".into()).len(), 2);
    }

    #[test]
    fn the_position_names_the_new_lines() {
        let hunk = |old, new, heading: &str| Hunk {
            old,
            new,
            heading: heading.to_owned(),
            lines: Vec::new(),
        };
        assert_eq!(position(&hunk((1, 3), (1, 4), "")), "Lines 1–4");
        assert_eq!(
            position(&hunk((8, 1), (9, 1), " fn a() ")),
            "Line 9, fn a()"
        );
        assert_eq!(position(&hunk((5, 2), (4, 0), "")), "Lines 5–6");
        assert_eq!(position(&hunk((0, 0), (0, 0), "")), "Line 1");
    }

    #[gpui_kit::test]
    fn a_refresh_keeps_the_selection(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            Settings::temporary(Values::default(), cx);
        });
        let file = two_hunks();
        let view = cx.new(|cx| DiffView::new("Select a file", cx));
        view.update(cx, |view, cx| {
            view.set_file(file.clone(), vec![PatchTarget::Stage], cx);
            let range = DiffLineRange::new("a.rs", DiffSide::Modified, 2, 3);
            view.state
                .update(cx, |state, cx| state.set_selected_lines(Some(range), cx));
            assert_eq!(view.selected_lines(cx).len(), 2);
            view.set_file(file, vec![PatchTarget::Stage], cx);
            assert_eq!(view.selected_lines(cx).len(), 2);
        });
    }
}
