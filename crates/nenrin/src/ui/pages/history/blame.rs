//! The lines of a file with the commits that wrote them.

use std::{collections::HashSet, ops::Range, path::PathBuf, rc::Rc, sync::Arc};

use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, EventEmitter, FocusHandle,
    Focusable, HighlightStyle, InteractiveElement as _, IntoElement, KeyDownEvent,
    ListHorizontalSizingBehavior, ParentElement as _, Pixels, Rems, Render, Role, ScrollStrategy,
    SharedString, StatefulInteractiveElement as _, Styled as _, StyledText, Subscription, Task,
    UniformListScrollHandle, Window,
    base::TestSupportExt as _,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, button::Button, h_flex,
        scroll::Scrollbar, v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, relative, rems, text, uniform_list,
};
use nenrin_git::{BlameLine, Commit, Error, FileVersion, Oid, Repository};

use super::syntax::{self, Highlights};
use crate::{
    actions::{CopyRow, LIST_CONTEXT, SelectFirst, SelectLast, SelectNext, SelectPrevious},
    assets::IconName,
    format,
    model::{Destination, RepositoryEvent, RepositoryModel},
    theme::{BODY, CAPTION},
    ui::{
        elements::{
            button_caption, button_line, button_line_caption, copy, empty, explained, icon_button,
            one_line, one_line_caption, reading,
        },
        notices,
    },
};

const LINE_HEIGHT: Rems = rems(1.375);
/// The width of the column with the commits in a narrow page, in a page of
/// medium width, and in a page with space for the authors.
const COMMIT_WIDTHS: [Rems; 3] = [rems(10.), rems(19.), rems(26.)];
/// The width from which the page is no longer narrow.
const WIDTH_FOR_CODE: Rems = rems(34.);
const AUTHOR_WIDTH: Rems = rems(6.5);
/// The width for a date, such as "25 Nov 2026".
const AGE_WIDTH: Rems = rems(4.5);
/// The smallest width of the path. A narrow page moves the buttons to another line.
const PATH_WIDTH: Rems = rems(6.);
/// The width of the bar that shows the age.
const AGE_BAR_WIDTH: f32 = 3.;
/// The width of the page from which the column has space for the authors.
const WIDTH_FOR_AUTHOR: Rems = rems(56.);
/// The number of letters that a line shows. A longer line belongs to a file that
/// no person writes, and it makes the page slow.
const LINE_LIMIT: usize = 2_000;
const TAB: &str = "    ";
/// The opacity of the bar beside the oldest and the newest commit.
const OPACITIES: (f32, f32) = (0.12, 1.);

/// What the user did in the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlameEvent {
    /// Another commit is selected.
    Selected(Option<Oid>),
    /// The user wants to return to the commits.
    Closed,
}

/// A file with an optional commit. Without a commit, the file is in the working
/// tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub path: PathBuf,
    pub id: Option<Oid>,
}

struct Line {
    text: SharedString,
    highlights: Highlights,
    commit: Option<Arc<Commit>>,
    previous: Option<Arc<FileVersion>>,
}

/// The lines of a version, and the values that every line needs.
#[derive(Default)]
struct Lines {
    lines: Vec<Line>,
    /// The position of the longest line.
    longest: usize,
    /// The times of the commits, the oldest first.
    times: Vec<i64>,
}

pub struct Blame {
    model: Entity<RepositoryModel>,
    /// The versions that the user visited. The last one is visible.
    targets: Vec<Target>,
    lines: Result<Rc<Lines>, SharedString>,
    is_reading: bool,
    selected: Option<usize>,
    reading: Task<()>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _refresh: Subscription,
}

impl EventEmitter<BlameEvent> for Blame {}

impl Focusable for Blame {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Blame {
    pub fn new(model: Entity<RepositoryModel>, target: Target, cx: &mut Context<Self>) -> Self {
        let refresh = cx.subscribe(&model, |this, _, event, cx| {
            // A commit never changes, but the working tree does.
            if matches!(event, RepositoryEvent::Refreshed) && this.target().id.is_none() {
                this.read(cx);
            }
        });
        let mut this = Self {
            model,
            targets: vec![target],
            lines: Ok(Rc::default()),
            is_reading: false,
            selected: None,
            reading: Task::ready(()),
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
            _refresh: refresh,
        };
        this.read(cx);
        this
    }

    pub fn target(&self) -> &Target {
        &self.targets[self.targets.len() - 1]
    }

    /// Returns the commit of the selected line.
    pub fn commit(&self) -> Option<Oid> {
        self.line(self.selected?).and_then(Line::id)
    }

    /// Removes the selection, which hides the details.
    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        cx.emit(BlameEvent::Selected(None));
        cx.notify();
    }

    fn line(&self, index: usize) -> Option<&Line> {
        self.lines.as_ref().ok()?.lines.get(index)
    }

    fn count(&self) -> usize {
        self.lines.as_ref().map_or(0, |lines| lines.lines.len())
    }

    /// Reads the visible version, and keeps the previous lines until then.
    fn read(&mut self, cx: &mut Context<Self>) {
        self.is_reading = true;
        let repository = self.model.read(cx).repository().clone();
        let target = self.target().clone();
        let work = cx.background_spawn(async move { read(&repository, &target) });
        self.reading = cx.spawn(async move |this, cx| {
            let result = work.await;
            // The page can be closed.
            let _ = this.update(cx, |this, cx| {
                this.is_reading = false;
                this.lines = result
                    .map(Rc::new)
                    .map_err(|error| error.to_string().into());
                if this.selected.is_some_and(|index| index >= this.count()) {
                    this.clear_selection(cx);
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Shows the version before the commit of the selected line.
    fn go_before(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(line) = self.selected.and_then(|index| self.line(index)) else {
            return;
        };
        match &line.previous {
            Some(version) => {
                let target = Target {
                    path: version.path.clone(),
                    id: Some(version.id),
                };
                self.targets.push(target);
                self.show_target(cx);
            }
            None => notices::inform(
                "There is no version before this commit",
                "The commit added the file.",
                window,
                cx,
            ),
        }
    }

    /// Returns to the previous version, or to the commits.
    fn go_back(&mut self, cx: &mut Context<Self>) {
        if self.targets.len() > 1 {
            self.targets.pop();
            self.show_target(cx);
        } else {
            cx.emit(BlameEvent::Closed);
        }
    }

    fn show_target(&mut self, cx: &mut Context<Self>) {
        self.lines = Ok(Rc::default());
        self.clear_selection(cx);
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.read(cx);
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.count() {
            return;
        }
        self.selected = Some(index);
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        cx.emit(BlameEvent::Selected(self.commit()));
        cx.notify();
    }

    fn step(&mut self, distance: isize, cx: &mut Context<Self>) {
        let index = match self.selected {
            Some(index) => index.saturating_add_signed(distance),
            None => 0,
        };
        self.select(index.min(self.count().saturating_sub(1)), cx);
    }

    fn escape(&mut self, cx: &mut Context<Self>) {
        if self.selected.is_some() {
            self.clear_selection(cx);
        } else {
            self.go_back(cx);
        }
    }
}

impl Line {
    fn id(&self) -> Option<Oid> {
        self.commit.as_ref().map(|commit| commit.id)
    }
}

impl Lines {
    fn new(target: &Target, blame: Vec<BlameLine>) -> Self {
        let texts: Vec<String> = blame.iter().map(|line| visible_text(&line.text)).collect();
        let highlights = syntax::highlight(&target.path, &texts);
        let longest = texts.iter().enumerate().max_by_key(|(_, text)| text.len());
        let longest = longest.map_or(0, |(index, _)| index);
        let commits = blame.iter().filter_map(|line| line.commit.as_ref());
        let times: HashSet<i64> = commits.map(|commit| commit.committed_at).collect();
        let mut times: Vec<i64> = times.into_iter().collect();
        times.sort_unstable();
        let lines = blame
            .into_iter()
            .zip(texts)
            .zip(highlights)
            .map(|((line, text), highlights)| Line {
                text: text.into(),
                highlights,
                commit: line.commit,
                previous: line.previous,
            })
            .collect();
        Self {
            lines,
            longest,
            times,
        }
    }

    /// Returns the opacity of the bar. The rank of the commit counts, not its
    /// time. One very old commit would otherwise make all others equal.
    fn opacity(&self, line: &Line) -> f32 {
        let (oldest, newest) = OPACITIES;
        let Some(commit) = &line.commit else {
            return newest;
        };
        let rank = self
            .times
            .partition_point(|time| *time < commit.committed_at);
        let last = self.times.len().saturating_sub(1).max(1);
        oldest + (newest - oldest) * rank as f32 / last as f32
    }
}

fn read(repository: &Repository, target: &Target) -> Result<Lines, Error> {
    let blame = repository.blame(&target.path, target.id)?;
    Ok(Lines::new(target, blame))
}

/// Replaces tabs, and limits the length.
fn visible_text(text: &str) -> String {
    match text.char_indices().nth(LINE_LIMIT) {
        Some((end, _)) => format!("{}…", text[..end].replace('\t', TAB)),
        None => text.replace('\t', TAB),
    }
}

impl Blame {
    fn size(&self, window: &Window) -> PageSize {
        let width = self.scroll.0.borrow().base_handle.bounds().size.width;
        let has_space = |limit: Rems| width >= limit.to_pixels(window.rem_size());
        if has_space(WIDTH_FOR_AUTHOR) {
            PageSize::Wide
        } else if has_space(WIDTH_FOR_CODE) {
            PageSize::Medium
        } else {
            PageSize::Narrow
        }
    }

    fn render_header(&self, is_narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let target = self.target();
        let version = match target.id {
            Some(id) => format!("in {}", id.short()),
            None => "in the working tree".to_owned(),
        };
        let line = self.selected.and_then(|index| self.line(index));
        let path = target.path.clone();
        h_flex()
            .flex_none()
            .flex_wrap()
            .min_h_10()
            .gap_x_2()
            .gap_y_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .text_size(BODY)
            .child(
                icon_button("back", IconName::ArrowLeft, "Back (Esc)")
                    .on_click(cx.listener(|this, _, _, cx| this.go_back(cx))),
            )
            .when(!is_narrow, |this| {
                this.child(div().flex_none().child(text!("Blame of")))
            })
            .child(
                one_line("path", target.path.display().to_string())
                    .when(is_narrow, |this| this.min_w(PATH_WIDTH))
                    .font_medium(),
            )
            .child(one_line_caption("version", version, cx).flex_1())
            .child(
                Button::new("before")
                    .outline()
                    .small()
                    .label(if is_narrow {
                        "Blame before"
                    } else {
                        "Blame before this commit"
                    })
                    .tooltip("Show the lines before the commit of the selected line")
                    .disabled(line.is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.go_before(window, cx))),
            )
            .child(
                icon_button(
                    "file-history",
                    IconName::RotateCcwClock,
                    "Show the history of the file",
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let destination = Destination::FileHistory(path.clone());
                    this.model
                        .update(cx, |model, cx| model.show(destination, cx));
                })),
            )
            .into_any_element()
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Ok(lines) = self.lines.clone() else {
            return Vec::new();
        };
        let state = self.scroll.0.borrow().base_handle.clone();
        let layout = RowLayout {
            offset: -state.offset().x,
            size: self.size(window),
            digits: lines.lines.len().to_string().len(),
            first: range.start,
            now: format::now(),
        };
        range
            .map(|index| self.render_row(index, &lines, layout, cx))
            .collect()
    }

    fn render_row(
        &self,
        index: usize,
        lines: &Lines,
        layout: RowLayout,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let line = &lines.lines[index];
        let theme = cx.theme();
        let is_selected = self.selected == Some(index);
        let selected = self.selected.and_then(|index| lines.lines.get(index));
        let is_related = selected.is_some_and(|selected| selected.id() == line.id());
        let is_first = index
            .checked_sub(1)
            .is_none_or(|previous| lines.lines[previous].id() != line.id());
        let background = if is_selected {
            theme.list_active
        } else if is_related {
            theme.list_active.opacity(0.4)
        } else {
            theme.transparent
        };
        let colors = &theme.highlight_theme;
        let highlights: Vec<(Range<usize>, HighlightStyle)> = line
            .highlights
            .iter()
            .filter_map(|(range, name)| Some((range.clone(), colors.style(name)?)))
            .collect();
        let author = line
            .commit
            .as_ref()
            .map_or("", |commit| &commit.author.name);
        let subject = line
            .commit
            .as_ref()
            .map_or("Uncommitted changes", |commit| &commit.subject);
        let label = format!("Line {}, {}, {subject}, {author}", index + 1, line.text);
        // The first visible line also names its commit, so a long part of a file
        // never appears without a name.
        let shows_commit = is_first || index == layout.first;
        let commit = shows_commit.then(|| render_commit(line, subject.to_owned(), layout, cx));
        let age = line.commit.as_ref().filter(|_| shows_commit);
        let age = age.map(|commit| format::age(commit.authored_at, layout.now));
        let column = h_flex()
            .absolute()
            .top_0()
            // The column stays in its place while the code moves.
            .left(layout.offset)
            .h_full()
            .w(layout.commit_width())
            .bg(theme.background)
            .child(
                h_flex()
                    .size_full()
                    .bg(background)
                    .border_r_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex_none()
                            .h_full()
                            .w(px(AGE_BAR_WIDTH))
                            .bg(theme.primary.opacity(lines.opacity(line))),
                    )
                    .children(commit),
            );
        h_flex()
            .id(("blamed-line", index))
            .test_support()
            .role(Role::ListItem)
            .aria_label(label)
            .when_some(age, |this, age| this.aria_description(age))
            .relative()
            .min_w_full()
            .h(LINE_HEIGHT)
            .bg(background)
            .when(is_first && index > 0, |this| {
                this.border_t_1().border_color(theme.border.opacity(0.6))
            })
            .pl(layout.commit_width())
            .child(
                div()
                    .flex_none()
                    .px_3()
                    .text_color(theme.muted_foreground.opacity(0.7))
                    .child(format!("{:>width$}", index + 1, width = layout.digits)),
            )
            .child(
                div()
                    .flex_none()
                    .pr_4()
                    .whitespace_nowrap()
                    .child(StyledText::new(line.text.clone()).with_highlights(highlights)),
            )
            .child(column)
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.focus.focus(window, cx);
                if this.selected == Some(index) {
                    this.clear_selection(cx);
                } else {
                    this.select(index, cx);
                }
            }))
            .into_any_element()
    }

    fn render_content(&self, cx: &mut Context<Self>) -> AnyElement {
        let lines = match &self.lines {
            Ok(lines) if !lines.lines.is_empty() => lines,
            Ok(_) if self.is_reading => return reading("Reading the file…", cx).into_any_element(),
            Ok(_) => {
                return empty(IconName::File, "The file is empty").into_any_element();
            }
            Err(error) => {
                let title = "Git cannot show the lines";
                return explained(IconName::CircleAlert, title, error.clone()).into_any_element();
            }
        };
        div()
            .relative()
            .size_full()
            .font_family(cx.theme().mono_font_family.clone())
            .text_size(BODY)
            .line_height(relative(1.4))
            .child(
                uniform_list("lines", lines.lines.len(), cx.processor(Self::render_rows))
                    .size_full()
                    .with_width_from_item(Some(lines.longest))
                    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                    .track_scroll(&self.scroll),
            )
            .child(Scrollbar::new(&self.scroll))
            .into_any_element()
    }
}

/// The space for the columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PageSize {
    Narrow,
    Medium,
    Wide,
}

/// The values that all rows of a frame share.
#[derive(Clone, Copy)]
struct RowLayout {
    /// The distance that the code moved to the left.
    offset: Pixels,
    size: PageSize,
    /// The number of digits of the last line.
    digits: usize,
    /// The first visible line.
    first: usize,
    now: i64,
}

impl RowLayout {
    const fn commit_width(self) -> Rems {
        COMMIT_WIDTHS[self.size as usize]
    }
}

fn render_commit(line: &Line, subject: String, layout: RowLayout, cx: &App) -> AnyElement {
    let author = line
        .commit
        .as_ref()
        .filter(|_| layout.size == PageSize::Wide);
    let author = author.map(|commit| commit.author.name.clone());
    let age = line.commit.as_ref();
    let age = age.map(|commit| format::age(commit.authored_at, layout.now));
    h_flex()
        .flex_1()
        .min_w_0()
        .px_2()
        .gap_2()
        .font_family(cx.theme().font_family.clone())
        .text_size(CAPTION)
        .child(button_line("subject", subject).flex_1())
        .children(author.map(|name| {
            button_line_caption("author", name, cx)
                .flex_none()
                .w(AUTHOR_WIDTH)
        }))
        .children(age.map(|age| {
            button_caption(age, cx)
                .flex_none()
                .w(AGE_WIDTH)
                .whitespace_nowrap()
                .text_right()
        }))
        .into_any_element()
}

impl Render for Blame {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = self.render_content(cx);
        let is_narrow = self.count() > 0 && self.size(window) == PageSize::Narrow;
        v_flex()
            .size_full()
            .child(self.render_header(is_narrow, cx))
            .child(
                div()
                    .id("blame")
                    .flex_1()
                    .min_h_0()
                    .track_focus(&self.focus)
                    .key_context(LIST_CONTEXT)
                    .role(Role::List)
                    .aria_label("Lines")
                    .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, cx)))
                    .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(-1, cx)))
                    .on_action(cx.listener(|this, _: &SelectFirst, _, cx| this.select(0, cx)))
                    .on_action(cx.listener(|this, _: &SelectLast, _, cx| {
                        this.select(this.count().saturating_sub(1), cx);
                    }))
                    .on_action(cx.listener(|this, _: &CopyRow, window, cx| {
                        if let Some(id) = this.commit() {
                            copy(id.to_string(), "the ID", window, cx);
                        }
                    }))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        if event.keystroke.key == "escape" {
                            this.escape(cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(content),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_has_a_limited_length() {
        assert_eq!(visible_text("\ta\tb"), "    a    b");
        assert_eq!(visible_text(""), "");
        let long = "日".repeat(LINE_LIMIT);
        assert_eq!(visible_text(&long), long);
        assert_eq!(visible_text(&format!("{long}a")), format!("{long}…"));
    }
}
