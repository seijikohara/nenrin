//! The page with all operations.

use std::ops::Range;

use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, PathBuilder, Rems, Render, Role, ScrollStrategy,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    UniformListScrollHandle, Window, canvas,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::Button,
        h_flex,
        menu::{ContextMenuExt as _, PopupMenuItem},
        scroll::Scrollbar,
        tag::Tag,
        tooltip::Tooltip,
        v_flex,
    },
    div, point,
    prelude::FluentBuilder as _,
    px, rems, uniform_list,
};
use nenrin_git::JournalEntry;

use crate::{
    actions::{
        Confirm, CopyRow, LIST_CONTEXT, SelectFirst, SelectLast, SelectNext, SelectPrevious,
        ShowChanges, dispatch,
    },
    assets::IconName,
    format,
    model::{Report, RepositoryEvent, RepositoryModel, Request},
    theme::{BODY, CAPTION},
    ui::{
        dialogs,
        elements::{
            banner, button_caption, button_line, caption, copy, explained, header, icon_button,
            item_row, list_item, reading, state_tag,
        },
        notices,
        selection::Selection,
    },
};

/// Two lines of text with space around them.
const ROW_HEIGHT: Rems = rems(3.5);
/// The name for the elements that appear while the pointer is over a row.
const ROW_GROUP: &str = "operation";
/// The width of the rings at the left side.
const RING_WIDTH: f32 = 36.;
/// The distance between the highest and the lowest point of a ring.
const RING_DEPTH: f32 = 10.;
/// The lengths of the dashes and the gaps in the ring of an undone operation.
const RING_DASHES: [f32; 2] = [3., 3.];

/// The text of an operation without a Git command.
const NO_COMMAND: &str = "Nenrin changed the repository without a command";
const EXPLANATION: &str = "⌘Z reverses the newest operation, and ⇧⌘Z repeats it. \
                           Nenrin keeps the last 100 operations. It can reverse each of them \
                           for 14 days.";

/// What the button of a row does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Undo,
    Redo,
    /// Reverses a number of operations. The last one is the operation of the row.
    UndoUntil(usize),
    /// Shows what the undo of an operation changes that ended together with the app, and
    /// asks whether to continue.
    Restore,
}

/// Several undos after each other.
#[derive(Clone, Debug)]
struct Series {
    /// The operations in the window at the start. Every undo reverses the next one.
    ids: Vec<u64>,
    done: usize,
}

pub struct UndoPage {
    model: Entity<RepositoryModel>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    entries: Vec<JournalEntry>,
    selection: Selection<u64>,
    series: Option<Series>,
    _subscriptions: [Subscription; 2],
}

impl Focusable for UndoPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Returns what a row can do. Nenrin reverses the operations only in their order, so an
/// operation without a way back blocks all older ones.
fn step(entries: &[JournalEntry], index: usize) -> Option<Step> {
    let entry = entries.get(index)?;
    if entry.obstacle.is_some() {
        return None;
    }
    if entry.is_undone {
        // The operation that the last undo reversed is the oldest undone one.
        let is_last = entries.get(index + 1).is_none_or(|next| !next.is_undone);
        return is_last.then_some(Step::Redo);
    }
    let first = entries.iter().position(|entry| !entry.is_undone)?;
    if index == first {
        return Some(if entry.is_unfinished {
            Step::Restore
        } else {
            Step::Undo
        });
    }
    // Each undo of an unfinished operation needs a question.
    let mut all = entries[first..=index].iter();
    let is_blocked = all.any(|entry| entry.obstacle.is_some() || entry.is_unfinished);
    (!is_blocked).then_some(Step::UndoUntil(index - first + 1))
}

fn ids(entries: &[JournalEntry]) -> Vec<u64> {
    entries.iter().map(|entry| entry.id).collect()
}

impl Step {
    const fn label(self) -> &'static str {
        match self {
            Self::Undo => "Undo",
            Self::Redo => "Redo",
            Self::UndoUntil(_) => "Undo until here",
            Self::Restore => "Restore…",
        }
    }

    const fn icon(self) -> IconName {
        match self {
            Self::Undo | Self::UndoUntil(_) | Self::Restore => IconName::Undo2,
            Self::Redo => IconName::Redo2,
        }
    }

    fn explanation(self) -> String {
        match self {
            Self::Undo => "Reverse this operation".to_owned(),
            Self::Redo => "Repeat this operation".to_owned(),
            Self::UndoUntil(count) => {
                format!("Reverse this operation and the {} newer ones", count - 1)
            }
            Self::Restore => "Return to the state before this operation".to_owned(),
        }
    }
}

impl UndoPage {
    pub fn new(
        model: Entity<RepositoryModel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = [
            cx.subscribe_in(&model, window, |this, _, event, window, cx| match event {
                RepositoryEvent::Refreshed => this.synchronize(window, cx),
                RepositoryEvent::Performed(report) => this.continue_series(report, window, cx),
                RepositoryEvent::Show(_) => {}
            }),
            cx.observe(&model, |_, _, cx| cx.notify()),
        ];
        let mut page = Self {
            model,
            focus: cx.focus_handle().tab_stop(true),
            scroll: UniformListScrollHandle::new(),
            entries: Vec::new(),
            selection: Selection::default(),
            series: None,
            _subscriptions: subscriptions,
        };
        page.synchronize(window, cx);
        page
    }

    /// Shows the latest operations, and selects the next one to undo after an empty list.
    fn synchronize(&mut self, window: &Window, cx: &mut Context<Self>) {
        let was_empty = self.entries.is_empty();
        self.update_entries(cx);
        if was_empty && self.selection.is_free(&self.focus, window) {
            let mut entries = self.entries.iter();
            let newest = entries.find(|entry| !entry.is_undone);
            if let Some(entry) = newest.or(self.entries.first()) {
                self.selection.select(entry.id);
            }
        }
    }

    fn update_entries(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.model.read(cx).snapshot();
        let entries = snapshot.map(|snapshot| snapshot.journal.clone());
        let entries = entries.unwrap_or_default();
        let previous = ids(&self.entries);
        self.entries = entries;
        self.selection.update(&previous, &ids(&self.entries));
        cx.notify();
    }

    fn selected(&self) -> Option<usize> {
        let cursor = self.selection.cursor()?;
        self.entries.iter().position(|entry| entry.id == *cursor)
    }

    fn move_selection(&mut self, distance: isize, cx: &mut Context<Self>) {
        self.selection.step(distance, false, &ids(&self.entries));
        if let Some(index) = self.selected() {
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    /// Returns whether an undo or a redo runs.
    fn is_busy(&self, cx: &App) -> bool {
        let model = self.model.read(cx);
        self.series.is_some()
            || model.is_performing(|request| {
                matches!(request, Request::Undo { .. } | Request::Redo { .. })
            })
    }

    /// Does what the button of a row says. `drawn` is the step that the user sees.
    fn perform(&mut self, id: u64, drawn: Step, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.entries.iter().position(|entry| entry.id == id);
        let step = index.and_then(|index| step(&self.entries, index));
        // Another operation changed the meaning of the row, but the window did not show it yet.
        if step != Some(drawn) {
            return;
        }
        // The list changes after every step, so a second click has to wait.
        if self.is_busy(cx) {
            return;
        }
        let first = match step {
            Some(Step::Undo) => id,
            Some(Step::Redo) => {
                self.model.update(cx, |model, cx| model.redo(id, cx));
                return;
            }
            Some(Step::UndoUntil(count)) => {
                let entries = self.entries.iter().filter(|entry| !entry.is_undone);
                let ids: Vec<u64> = entries.take(count).map(|entry| entry.id).collect();
                let first = ids[0];
                self.series = Some(Series { ids, done: 0 });
                first
            }
            Some(Step::Restore) => {
                if let Some(entry) = index.and_then(|index| self.entries.get(index)) {
                    dialogs::recovery::restore(entry, &self.model, window, cx);
                }
                return;
            }
            None => return,
        };
        self.model.update(cx, |model, cx| model.undo(first, cx));
        cx.notify();
    }

    /// Reverses the next operation after the previous undo. An error ends the
    /// series, and so does another operation of the user, because the user did not
    /// select it.
    fn continue_series(&mut self, report: &Report, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Series { ids, done }) = &mut self.series else {
            return;
        };
        let current = ids[*done];
        let is_undo = matches!(report.request, Request::Undo { id, .. } if id == current);
        let title = |done: usize| {
            let total = format::count(ids.len(), "operation");
            format!("Nenrin undid {done} of {total}")
        };
        match (&report.result, &report.head) {
            (Err(error), _) if is_undo => {
                notices::show_error(title(*done), error, window, cx);
                self.series = None;
            }
            (Ok(_), Some(head)) if is_undo => {
                *done += 1;
                if let Some(&id) = ids.get(*done) {
                    // The window does not show the result of the previous undo yet.
                    let head = head.clone();
                    self.model.update(cx, |model, cx| {
                        model.perform(Request::Undo { id, head }, cx);
                    });
                } else {
                    let title = format!("Undid {}", format::count(*done, "operation"));
                    notices::inform(title, "⇧⌘Z repeats them one by one.", window, cx);
                    self.series = None;
                }
            }
            (Ok(_), _) if report.entry.is_some() => {
                let text = "Another operation started, so Nenrin stopped.";
                notices::inform(title(*done), text, window, cx);
                self.series = None;
            }
            _ => {}
        }
        cx.notify();
    }

    fn copy_commands(&self, window: &mut Window, cx: &mut App) {
        if let Some(index) = self.selected() {
            copy_commands(&self.entries[index].commands, window, cx);
        }
    }
}

/// Copies the commands with one in each line.
fn copy_commands(commands: &[String], window: &mut Window, cx: &mut App) {
    if !commands.is_empty() {
        let name = if commands.len() == 1 {
            "the command"
        } else {
            "the commands"
        };
        copy(commands.join("\n"), name, window, cx);
    }
}

/// The part of a tree that a row shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ring {
    /// An undone operation. The ring does not exist any more.
    Missing,
    /// The newest operation, at the outside of the trunk.
    Outermost,
    Inner,
}

/// Draws one ring of a slice of a trunk. Each operation is a ring, and the
/// newest one is at the outside.
fn draw_ring(ring: Ring, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let wood = theme.primary.opacity(0.1);
    let (color, width) = match ring {
        Ring::Missing => (theme.muted_foreground.opacity(0.6), 1.),
        Ring::Outermost => (theme.primary, 2.),
        Ring::Inner => (theme.primary.opacity(0.5), 1.),
    };
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let top = bounds.center().y - px(RING_DEPTH / 2.);
            let (left, right) = (
                point(bounds.left(), top + px(RING_DEPTH)),
                point(bounds.right(), top + px(RING_DEPTH)),
            );
            // A curve reaches half of the height of its control point.
            let control = point(bounds.center().x, top - px(RING_DEPTH));
            let mut paint = |path: PathBuilder, color| {
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            };
            if ring == Ring::Outermost {
                let mut end = PathBuilder::fill();
                end.move_to(left);
                end.curve_to(right, control);
                end.line_to(bounds.bottom_right());
                end.line_to(bounds.bottom_left());
                end.close();
                paint(end, wood);
            }
            let mut line = PathBuilder::stroke(px(width));
            if ring == Ring::Missing {
                line = line.dash_array(&RING_DASHES.map(px));
            }
            line.move_to(left);
            line.curve_to(right, control);
            paint(line, color);
        },
    )
    .flex_none()
    .w(px(RING_WIDTH))
    .h_full()
    .when(ring == Ring::Inner, |this| this.bg(wood))
}

impl UndoPage {
    /// Returns why no operation can be reversed now, if this is the case.
    fn interruption(&self, cx: &App) -> Option<SharedString> {
        let snapshot = self.model.read(cx).snapshot()?;
        snapshot.status.in_progress.as_ref()?;
        let obstacle = self.entries.first()?.obstacle.as_ref()?;
        let is_common = |entry: &JournalEntry| entry.obstacle.as_ref() == Some(obstacle);
        self.entries
            .iter()
            .all(is_common)
            .then(|| obstacle.clone().into())
    }

    /// Shows an operation. The list of GPUI Kit knows its selected row only by its position, so a
    /// uniform list draws only the visible rows, and [`Selection`] keeps the selected operation.
    fn render_row(
        &self,
        index: usize,
        is_interrupted: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(entry) = self.entries.get(index) else {
            return div().into_any_element();
        };
        let id = entry.id;
        let step = step(&self.entries, index);
        let is_selected = self.selection.contains(&id);
        let is_current = self.focus.is_focused(window) && is_selected;
        // The banner explains the obstacle of all rows.
        let obstacle = entry.obstacle.clone().filter(|_| !is_interrupted);
        let command = entry.commands.first().map(|command| {
            let line = command.lines().next().unwrap_or_default().to_owned();
            match entry.commands.len() - 1 {
                0 => (line, None),
                more => (line, Some(format!("+{more} more"))),
            }
        });
        let time = entry.performed_at;
        let states = [
            (entry.is_undone, "undone"),
            (entry.is_unfinished, "unfinished"),
        ];
        let states = states.into_iter().filter(|(applies, _)| *applies);
        let label: Vec<String> = [entry.title.clone(), format::age(time, format::now())]
            .into_iter()
            .chain(states.map(|(_, state)| state.to_owned()))
            .chain(obstacle.clone())
            .collect();

        let theme = cx.theme();
        let ring = if entry.is_undone {
            Ring::Missing
        } else if self.entries[..index].iter().all(|entry| entry.is_undone) {
            Ring::Outermost
        } else {
            Ring::Inner
        };
        let title = h_flex()
            .min_w_0()
            .gap_2()
            .child(
                button_line("title", entry.title.clone()).when(entry.is_undone, |this| {
                    this.text_color(theme.muted_foreground)
                }),
            )
            .when(entry.is_undone, |this| {
                this.child(state_tag(Tag::secondary().outline(), "Undone"))
            })
            .when(entry.is_unfinished, |this| {
                this.child(state_tag(Tag::warning().outline(), "Unfinished"))
            })
            .child(
                button_caption(format::age(time, format::now()), cx)
                    .id("age")
                    .flex_none()
                    .tooltip(move |window, cx| {
                        Tooltip::new(format::date_time(time)).build(window, cx)
                    }),
            );
        let description = match &command {
            Some((command, Some(more))) => format!("{command}, {more}"),
            Some((command, None)) => command.clone(),
            None => NO_COMMAND.to_owned(),
        };
        let details = h_flex()
            .min_w_0()
            .gap_2()
            .text_size(CAPTION)
            .text_color(theme.muted_foreground)
            .map(|this| match command {
                Some((command, more)) => this
                    .child(
                        button_line("command", command).font_family(theme.mono_font_family.clone()),
                    )
                    .children(more.map(|more| div().flex_none().child(more))),
                None => this.child(NO_COMMAND),
            });
        let row = list_item(("operation", index), label.join(", "), is_selected)
            .aria_description(description)
            .when(is_current, |this| this.aria_active_descendant())
            .group(ROW_GROUP)
            .w_full()
            .h(ROW_HEIGHT)
            .px_4()
            .py_0()
            .text_size(BODY)
            .child(
                h_flex()
                    // The rings of all rows touch each other.
                    .h(ROW_HEIGHT)
                    .w_full()
                    .gap_4()
                    .child(draw_ring(ring, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(title)
                            .child(details),
                    )
                    .children(obstacle.map(|text| {
                        // The row has no space for a long reason.
                        let whole = text.clone();
                        button_caption(text, cx)
                            .id("obstacle")
                            .max_w_1_3()
                            .truncate()
                            .tooltip(move |window, cx| {
                                Tooltip::new(whole.clone()).build(window, cx)
                            })
                    }))
                    .child(self.render_commands(index, step, is_selected, cx)),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.focus.focus(window, cx);
                this.selection.select(id);
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.selection.select(id);
                    cx.notify();
                }),
            );
        item_row(index, id, row)
            .context_menu({
                let page = cx.weak_entity();
                let commands = entry.commands.clone();
                move |menu, _, _| {
                    let menu = match step {
                        Some(step) => {
                            let page = page.clone();
                            menu.item(PopupMenuItem::new(step.label()).icon(step.icon()).on_click(
                                move |_, window, cx| {
                                    // The window can show another repository.
                                    let _ = page.update(cx, |page, cx| {
                                        page.perform(id, step, window, cx);
                                    });
                                },
                            ))
                        }
                        None => menu,
                    };
                    let commands = commands.clone();
                    menu.item(
                        PopupMenuItem::new("Copy command")
                            .icon(IconName::Copy)
                            .disabled(commands.is_empty())
                            .on_click(move |_, window, cx| copy_commands(&commands, window, cx)),
                    )
                }
            })
            .into_any_element()
    }

    /// Shows the next undo and the next redo always, and the other commands
    /// while the pointer is over the row or the row is selected.
    fn render_commands(
        &self,
        index: usize,
        step: Option<Step>,
        is_selected: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let entry = &self.entries[index];
        let (id, commands) = (entry.id, entry.commands.clone());
        let is_busy = self.is_busy(cx);
        let on_demand = |element: gpui_kit::Div| {
            element.when(!is_selected, |this| {
                this.invisible()
                    .group_hover(ROW_GROUP, |style| style.visible())
            })
        };
        let button = step.map(|step| {
            Button::new("step")
                .outline()
                .small()
                .icon(step.icon())
                .label(step.label())
                .tooltip(step.explanation())
                .tab_stop(false)
                .disabled(is_busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.perform(id, step, window, cx);
                }))
        });
        h_flex()
            .id("commands")
            .flex_none()
            .gap_1()
            // A click on a button must not select the row.
            .on_click(|_, _, cx| cx.stop_propagation())
            .when(!commands.is_empty(), |this| {
                let button = icon_button("copy", IconName::Copy, "Copy command")
                    .tab_stop(false)
                    .on_click(move |_, window, cx| copy_commands(&commands, window, cx));
                this.child(on_demand(div()).child(button))
            })
            .children(button.map(|button| {
                let is_quiet = matches!(step, Some(Step::UndoUntil(_)));
                let place = if is_quiet { on_demand(div()) } else { div() };
                place.child(button)
            }))
    }

    fn render_list(&self, is_interrupted: bool, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("operations")
            .relative()
            .flex_1()
            .min_h_0()
            .track_focus(&self.focus)
            .key_context(LIST_CONTEXT)
            .role(Role::List)
            .aria_label("Operations")
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.move_selection(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.move_selection(-1, cx)))
            .on_action(cx.listener(|this, _: &SelectFirst, _, cx| {
                this.move_selection(isize::MIN, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectLast, _, cx| {
                this.move_selection(isize::MAX, cx);
            }))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                // GPUI draws the latest state before it handles a key.
                let index = this.selected();
                if let Some((index, step)) = index.zip(index.and_then(|it| step(&this.entries, it)))
                {
                    this.perform(this.entries[index].id, step, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CopyRow, window, cx| {
                this.copy_commands(window, cx);
            }))
            .child(
                uniform_list(
                    "rows",
                    self.entries.len(),
                    cx.processor(move |this, range: Range<usize>, window, cx| {
                        range
                            .map(|index| this.render_row(index, is_interrupted, window, cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .size_full()
                .track_scroll(&self.scroll),
            )
            .child(Scrollbar::vertical(&self.scroll))
            .into_any_element()
    }
}

impl Render for UndoPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let interruption = self.interruption(cx);
        let is_empty = self.entries.is_empty();
        let content = if !is_empty {
            self.render_list(interruption.is_some(), cx)
        } else if self.model.read(cx).snapshot().is_none() {
            reading("Reading the operations…", cx).into_any_element()
        } else {
            explained(
                IconName::RotateCcwClock,
                "There are no operations",
                "Each change that you make with Nenrin appears here, and you can undo it. \
                 A push is not in the list, because it changes the server.",
            )
            .into_any_element()
        };
        v_flex()
            .size_full()
            // The list has the focus if the page shows one.
            .when(is_empty, |this| this.track_focus(&self.focus))
            .child(header("Undo history", cx))
            .children(interruption.map(|text| {
                let label = text.clone();
                let content = h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(text))
                    .child(
                        Button::new("show-changes")
                            .outline()
                            .small()
                            .label("Show changes")
                            .on_click(dispatch(ShowChanges)),
                    );
                banner(
                    "interruption",
                    IconName::TriangleAlert,
                    cx.theme().warning,
                    label,
                    content,
                    cx,
                )
            }))
            .when(!is_empty, |this| {
                this.child(
                    caption(EXPLANATION, cx)
                        .flex_none()
                        .px_4()
                        .py_2()
                        .border_b_1()
                        .border_color(cx.theme().border),
                )
            })
            .child(content)
    }
}

#[cfg(test)]
mod tests;
