//! The list of changed files on the left side of the page.

use std::{ops::Range, path::Path};

use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Div, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, Window,
    component::{
        ActiveTheme as _, Icon, Selectable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::Input,
        menu::ContextMenuExt as _,
        scroll::Scrollbar,
        tooltip::Tooltip,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, uniform_list,
};

use super::{
    ChangesPage,
    commands::FileCommand,
    rows::{FileRow, Mark, Row, Section},
};
use crate::{
    actions::{
        CopyRow, ExtendNext, ExtendPrevious, LIST_CONTEXT, Remove, SelectAllRows, SelectFirst,
        SelectLast, SelectNext, SelectPrevious,
    },
    assets::IconName,
    format,
    theme::{BODY, CAPTION, change_color},
    ui::elements::{button_caption, caption, icon_button, item_row, list_item, quiet_icon},
};

const ROW_HEIGHT: f32 = 28.;
/// A narrow line hides the folder before it shortens the name of the file.
const FOLDER_SHRINK: f32 = 1_000.;

impl ChangesPage {
    pub(super) fn render_list(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let filter = h_flex()
            .flex_none()
            .h_10()
            .px_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Input::new(&self.filter)
                    .small()
                    .cleanable(true)
                    .aria_label("Filter the files")
                    .prefix(quiet_icon(IconName::Search, cx)),
            );
        v_flex()
            .flex_1()
            .min_h_0()
            .child(filter)
            .child(self.render_rows(window, cx))
    }

    fn render_rows(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let step = |distance: isize, extends: bool| {
            move |this: &mut Self, cx: &mut Context<Self>| {
                this.select(|rows, order| rows.step(distance, extends, order), cx);
            }
        };
        let (next, previous) = (step(1, false), step(-1, false));
        let (extend_next, extend_previous) = (step(1, true), step(-1, true));
        let filter = self.filter.read(cx).value();
        let is_filtered = self.rows.is_empty() && !filter.trim().is_empty();
        div()
            .id("files")
            .relative()
            .flex_1()
            .min_h_0()
            .py_1()
            .track_focus(&self.focus)
            .key_context(LIST_CONTEXT)
            .role(Role::List)
            .aria_label("Changed files")
            .on_action(cx.listener(move |this, _: &SelectNext, _, cx| next(this, cx)))
            .on_action(cx.listener(move |this, _: &SelectPrevious, _, cx| previous(this, cx)))
            .on_action(cx.listener(move |this, _: &ExtendNext, _, cx| extend_next(this, cx)))
            .on_action(cx.listener(move |this, _: &ExtendPrevious, _, cx| {
                extend_previous(this, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectFirst, _, cx| {
                this.select(
                    |rows, order| {
                        order
                            .first()
                            .cloned()
                            .into_iter()
                            .for_each(|key| rows.select(key))
                    },
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &SelectLast, _, cx| {
                this.select(
                    |rows, order| {
                        order
                            .last()
                            .cloned()
                            .into_iter()
                            .for_each(|key| rows.select(key))
                    },
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &SelectAllRows, _, cx| {
                this.select(|rows, order| rows.select_all(order), cx);
            }))
            .on_action(cx.listener(Self::toggle))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(|this, _: &Remove, window, cx| this.discard(window, cx)))
            .on_action(cx.listener(|this, _: &CopyRow, window, cx| {
                Self::copy_paths(&this.selected(), window, cx);
            }))
            .when(is_filtered, |this| {
                this.child(
                    caption(format!("No changed file matches “{}”", filter.trim()), cx)
                        .p_4()
                        .text_center(),
                )
            })
            .child(
                uniform_list(
                    "rows",
                    self.rows.len(),
                    cx.processor(|this, range: Range<usize>, window, cx| {
                        range
                            .map(|index| this.render_row(index, window, cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .size_full()
                .track_scroll(&self.scroll),
            )
            .child(Scrollbar::vertical(&self.scroll))
    }

    fn render_row(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        match &self.rows[index] {
            Row::Section { section, count } => self
                .render_section(index, *section, *count, cx)
                .into_any_element(),
            Row::File(file) => self
                .render_file_row(index, file, window, cx)
                .into_any_element(),
        }
    }

    fn render_section(
        &self,
        index: usize,
        section: Section,
        count: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let command = match section {
            Section::Conflicts => None,
            Section::Staged => Some(FileCommand::Unstage),
            Section::Unstaged => Some(FileCommand::Stage),
        };
        // The filter limits the command to the visible files.
        let scope = if self.filter.read(cx).value().trim().is_empty() {
            "all"
        } else {
            "shown"
        };
        // The button changes the files that the user sees, also after an update of the list.
        let rows = self.rows.clone();
        h_flex()
            .id(("section", index))
            .h(px(ROW_HEIGHT))
            .w_full()
            .gap_1p5()
            .pl_4()
            .pr_3()
            .when(section == Section::Conflicts, |this| {
                this.child(
                    Icon::new(IconName::TriangleAlert)
                        .xsmall()
                        .text_color(cx.theme().red),
                )
            })
            .child(caption(section.label(), cx).font_weight(FontWeight::SEMIBOLD))
            .child(caption(format::digits(count), cx).flex_1())
            .children(command.map(|command| {
                Button::new(match command {
                    FileCommand::Unstage => "unstage-all",
                    FileCommand::Stage | FileCommand::Discard => "stage-all",
                })
                .ghost()
                .xsmall()
                .h_6()
                .label(format!("{} {scope}", command.label()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let files: Vec<FileRow> = rows.iter().filter_map(Row::file).cloned().collect();
                    this.run(command, &files, window, cx);
                }))
            }))
    }

    /// Shows a changed file. The list of GPUI Kit knows its selected row only by its position, so a
    /// uniform list draws only the visible rows, and the page keeps the keys of the selected files.
    fn render_file_row(
        &self,
        index: usize,
        file: &FileRow,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let key = file.key.clone();
        let is_selected = self.selection.contains(&key);
        let is_cursor = self.focus.is_focused(window) && self.selection.cursor() == Some(&key);
        let is_neighbor_selected = |position: Option<usize>| {
            position
                .and_then(|position| self.rows.get(position)?.file())
                .is_some_and(|other| self.selection.contains(&other.key))
        };
        let is_hovered = self.hovered == Some(index);
        let item = list_item(("file", index), spoken(file), is_selected)
            .size_full()
            .px_2()
            .py_0()
            .rounded(cx.theme().radius)
            .text_size(BODY)
            .overflow_hidden()
            .secondary_selected(is_cursor)
            .when(is_cursor, |this| this.aria_active_descendant())
            .selected_neighbors(
                is_neighbor_selected(index.checked_sub(1)),
                is_neighbor_selected(index.checked_add(1)),
            )
            .child(
                h_flex()
                    .size_full()
                    .min_w_0()
                    .gap_2()
                    .child(mark(file.mark, cx))
                    .child(file_name(&key.path, cx).flex_1())
                    .when(is_hovered, |this| {
                        this.child(self.render_row_buttons(index, file, cx))
                    }),
            )
            .on_click(cx.listener({
                let key = key.clone();
                move |this, event: &ClickEvent, window, cx| {
                    this.focus.focus(window, cx);
                    // The file can be gone since the latest drawing.
                    if !this.order.contains(&key) {
                        return;
                    }
                    let modifiers = event.modifiers();
                    this.select(|rows, order| rows.click(key.clone(), modifiers, order), cx);
                }
            }));
        let description = description(file);
        let this = cx.weak_entity();
        let item_key = format!("{} {}", key.section.label(), key.path.display());
        let row = div()
            .id(("row", index))
            .h(px(ROW_HEIGHT))
            .w_full()
            .px_2()
            .child(item)
            .tooltip(move |window, cx| Tooltip::new(description.clone()).build(window, cx))
            .on_hover(cx.listener(move |this, is_hovered: &bool, _, cx| {
                if *is_hovered {
                    this.hovered = Some(index);
                } else if this.hovered == Some(index) {
                    this.hovered = None;
                }
                cx.notify();
            }));
        item_row(index, item_key, row).context_menu(move |menu, window, cx| match this.upgrade() {
            Some(this) => this.update(cx, |this, cx| this.open_menu(&key, menu, window, cx)),
            None => menu,
        })
    }

    /// Shows the commands for the row below the pointer. They ignore the other
    /// selected files.
    fn render_row_buttons(
        &self,
        index: usize,
        file: &FileRow,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let commands: &[FileCommand] = match file.key.section {
            Section::Conflicts => &[],
            Section::Staged => &[FileCommand::Unstage],
            Section::Unstaged => &[FileCommand::Discard, FileCommand::Stage],
        };
        let buttons = commands.iter().map(|&command| {
            let file = file.clone();
            icon_button(
                (command.label(), index),
                command.icon(),
                format!("{} the file", command.label()),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                // The click must not select the row.
                cx.stop_propagation();
                // The second click of a double click can hit the next file.
                if command == FileCommand::Discard && event.click_count() > 1 {
                    return;
                }
                this.run(command, std::slice::from_ref(&file), window, cx);
            }))
        });
        h_flex().flex_none().children(buttons.collect::<Vec<_>>())
    }
}

/// Describes a file for VoiceOver.
pub fn spoken(file: &FileRow) -> String {
    format!("{}, {}", file.mark.name(), file.key.path.display())
}

/// Shows how a file changed. The element around the mark has the name [`spoken`].
pub fn mark(mark: Mark, cx: &App) -> Div {
    div()
        .flex_none()
        .w_4()
        .text_center()
        .text_size(CAPTION)
        .font_weight(FontWeight::BOLD)
        .text_color(mark_color(mark, cx))
        .child(mark.letter())
}

fn mark_color(mark: Mark, cx: &App) -> Hsla {
    match mark {
        Mark::Conflict => cx.theme().red,
        Mark::Change(kind) => change_color(kind, cx),
    }
}

/// Shows the name of a file, followed by its folder. The element around the texts has the
/// name [`spoken`].
pub fn file_name(path: &Path, cx: &App) -> Div {
    let (folder, name) = format::folder_and_name(path);
    let folder = folder.trim_end_matches('/').to_owned();
    let mut folder = button_caption(folder, cx).min_w_0().truncate();
    folder.style().flex_shrink = Some(FOLDER_SHRINK);
    h_flex()
        .min_w_0()
        .gap_2()
        .child(div().min_w_0().truncate().child(name))
        .child(folder)
}

/// Returns the text of the tooltip, which contains the parts that a narrow row
/// hides.
pub fn description(file: &FileRow) -> String {
    let path = file.key.path.display();
    match &file.old_path {
        Some(old_path) => format!("{path}\nPrevious path: {}", old_path.display()),
        None => path.to_string(),
    }
}
