//! The layout of the details.

use std::{ops::Range, path::Path};

use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, Rems, Render, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        description_list::DescriptionList,
        h_flex,
        menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem},
        resizable::{resizable_panel, v_resizable},
        scroll::{ScrollableElement as _, Scrollbar},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, relative, rems, text, uniform_list,
};
use nenrin_git::{ChangeKind, Commit, CommitDetails, FileSummary, Person};

use super::{Content, Details, Subject};
use crate::{
    actions::{
        Confirm, CopyRow, LIST_CONTEXT, SelectFirst, SelectLast, SelectNext, SelectPrevious,
    },
    assets::IconName,
    format,
    model::{Destination, RepositoryModel},
    theme::{BODY, CAPTION, TITLE},
    ui::{
        elements::{
            caption, copy, empty, explained, icon_button, list_item, one_line, one_line_caption,
            reading,
        },
        pages::history::{files, labels::label, message::message},
    },
};

const FILE_HEIGHT: f32 = 28.;
/// The largest part of the panel that the message can take.
const MESSAGE_SHARE: f32 = 0.45;
const FILES_HEIGHT: f32 = 168.;
const FILES_HEIGHTS: (f32, f32) = (72., 600.);
/// The width of the names in the lists of facts.
const NAME_WIDTH: Rems = rems(5.5);

impl Details {
    fn render_commit(&self, details: &CommitDetails, cx: &mut Context<Self>) -> Div {
        let commit = &details.commit;
        let id = commit.id;
        let author = person("Author", &commit.author, commit.authored_at, cx);
        let committer = (*commit.author != details.committer)
            .then(|| person("Committer", &details.committer, commit.committed_at, cx));
        let hash = h_flex()
            .gap_2()
            .child(
                one_line("id", id.to_string())
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(CAPTION),
            )
            .child(
                icon_button("copy-id", IconName::Copy, "Copy the ID")
                    .xsmall()
                    .on_click(move |_, window, cx| copy(id.to_string(), "the ID", window, cx)),
            );
        let parents = commit.parents.iter().enumerate().map(|(index, parent)| {
            let parent = *parent;
            Button::new(("parent", index))
                .link()
                .xsmall()
                .h_6()
                .px_0()
                .font_family(cx.theme().mono_font_family.clone())
                .label(parent.short())
                .accessibility_label(format!("Show the parent {}", parent.short()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.show_page(Destination::Commit(parent), cx);
                }))
        });
        let parents = h_flex().flex_wrap().gap_x_3().children(parents);
        let name = if commit.parents.len() > 1 {
            "Parents"
        } else {
            "Parent"
        };
        v_flex()
            .gap_3()
            .child(title(&commit.subject))
            .when(!self.labels.is_empty(), |this| {
                let labels = self.labels.iter();
                let labels =
                    labels.map(|name| label(name).role(Role::Label).aria_value(name.spoken()));
                this.child(h_flex().flex_wrap().gap_1().children(labels))
            })
            .when(!details.body.is_empty(), |this| {
                this.child(
                    div()
                        .text_size(BODY)
                        .line_height(relative(1.5))
                        .child(message(&details.body, cx)),
                )
            })
            .child(facts(
                std::iter::once(author)
                    .chain(committer)
                    .chain([("Commit", hash)])
                    .chain((!commit.parents.is_empty()).then_some((name, parents))),
            ))
    }

    fn render_range(&self, from: &Commit, to: &Commit, cx: &mut Context<Self>) -> Div {
        let side = |name: &'static str, commit: &Commit, cx: &mut Context<Self>| {
            let id = commit.id;
            let value = h_flex()
                .gap_2()
                .child(
                    Button::new(name)
                        .link()
                        .xsmall()
                        .h_6()
                        .px_0()
                        .font_family(cx.theme().mono_font_family.clone())
                        .label(id.short())
                        .accessibility_label(format!("Show the commit {}", id.short()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.show_page(Destination::Commit(id), cx);
                        })),
                )
                .child(one_line(
                    "subject",
                    SharedString::from(commit.subject.clone()),
                ));
            (name, value)
        };
        v_flex()
            .gap_3()
            .child(title("Compare two commits"))
            .child(facts([side("From", from, cx), side("To", to, cx)]))
    }

    fn show_page(&self, destination: Destination, cx: &mut Context<Self>) {
        self.model
            .update(cx, |model, cx| model.show(destination, cx));
    }

    fn render_files(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = self.files.len();
        let heading = h_flex()
            .flex_none()
            .h_8()
            .px_4()
            .gap_2()
            .justify_between()
            .child(caption(
                match count {
                    0 => "No file changed".to_owned(),
                    _ => format!("{} changed", format::count(count, "file")),
                },
                cx,
            ))
            .when(count > 0, |this| {
                this.child(files::changed_lines(files::total(&self.files), cx))
            });
        let list = div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                uniform_list("files", count, cx.processor(Self::render_file_rows))
                    .size_full()
                    .track_scroll(&self.scroll),
            )
            .child(Scrollbar::vertical(&self.scroll));
        self.focusable(cx)
            .size_full()
            .flex()
            .flex_col()
            .role(Role::List)
            .aria_label("Changed files")
            .child(heading)
            .when(count > 0, |this| this.child(list))
            .into_any_element()
    }

    /// Returns the container that receives the keys of the list.
    fn focusable(&self, cx: &mut Context<Self>) -> gpui_kit::Stateful<Div> {
        div()
            .id("details")
            .track_focus(&self.focus)
            .key_context(LIST_CONTEXT)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &SelectFirst, _, cx| this.select(0, cx)))
            .on_action(cx.listener(|this, _: &SelectLast, _, cx| {
                this.select(this.files.len().saturating_sub(1), cx);
            }))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                this.set_expanded(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &CopyRow, window, cx| {
                if let Some(file) = this.selected.and_then(|index| this.files.get(index)) {
                    copy_path(&file.path, window, cx);
                }
            }))
    }

    /// Shows the changed files. A uniform list draws only the visible rows of a large commit.
    fn render_file_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        range
            .map(|index| {
                let file = &self.files[index];
                let menu = self.file_menu(file);
                let is_selected = self.selected == Some(index);
                let is_current = self.focus.is_focused(window) && is_selected;
                list_item(("file", index), files::description(file), is_selected)
                    .when(is_current, |this| this.aria_active_descendant())
                    // The element with the menu does not stretch the row.
                    .w_full()
                    .h(px(FILE_HEIGHT))
                    .py_0()
                    .px_4()
                    .child(div().h(px(FILE_HEIGHT)).child(files::row(file, cx)))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        this.focus.focus(window, cx);
                        this.select(index, cx);
                        if event.click_count() > 1 {
                            this.set_expanded(true, window, cx);
                        }
                    }))
                    .context_menu(move |popup, _, _| menu(popup))
                    .into_any_element()
            })
            .collect()
    }

    /// Returns a function that fills the menu of a file.
    fn file_menu(&self, file: &FileSummary) -> impl Fn(PopupMenu) -> PopupMenu + use<> {
        let model = self.model.clone();
        let path = file.path.clone();
        // A deleted file has no lines in the commit.
        let revision = match self.subject {
            Subject::Commit(id) | Subject::Range { to: id, .. } => Some(id),
            _ => None,
        };
        let has_lines = file.kind != ChangeKind::Deleted && file.lines.is_some();
        move |menu| {
            let show = |label: &'static str, destination: Destination| {
                let model = model.clone();
                PopupMenuItem::new(label).on_click(move |_, _, cx| {
                    show_page(&model, destination.clone(), cx);
                })
            };
            let blame = Destination::Blame(path.clone(), revision);
            let path = path.clone();
            menu.item(show(
                "Show file history",
                Destination::FileHistory(path.clone()),
            ))
            .item(show("Blame", blame).disabled(!has_lines))
            .separator()
            .item(
                PopupMenuItem::new("Copy path")
                    .on_click(move |_, window, cx| copy_path(&path, window, cx)),
            )
        }
    }

    fn render_diff(&self, cx: &mut Context<Self>) -> AnyElement {
        let file = self.selected.and_then(|index| self.files.get(index));
        let Some(file) = file else {
            return div()
                .size_full()
                .child(self.diff.clone())
                .into_any_element();
        };
        let expand = icon_button(
            "expand",
            IconName::Maximize2,
            "Expand the difference (Return)",
        )
        .on_click(cx.listener(|this, _, window, cx| this.set_expanded(true, window, cx)));
        v_flex()
            .size_full()
            .child(
                bar()
                    .pl_4()
                    .pr_2()
                    .child(path_text(&file.path).flex_1())
                    .child(expand),
            )
            .child(div().flex_1().min_h_0().child(self.diff.clone()))
            .into_any_element()
    }

    /// Shows the difference in the whole page.
    fn render_expanded(&self, index: usize, file: &FileSummary, cx: &mut Context<Self>) -> Div {
        let count = self.files.len();
        let subject = match &self.content {
            Some(Content::Commit(details)) => details.commit.subject.clone(),
            Some(Content::Range { from, to }) => {
                format!("{} to {}", from.id.short(), to.id.short())
            }
            None => String::new(),
        };
        let position = format!("{} of {count}", index + 1);
        v_flex()
            .size_full()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.set_expanded(false, window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                bar()
                    .px_2()
                    .child(
                        icon_button("collapse", IconName::ArrowLeft, "Back to the commits (Esc)")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.set_expanded(false, window, cx);
                            })),
                    )
                    .child(path_text(&file.path).flex_none().max_w(relative(0.5)))
                    .children(file.lines.map(|lines| files::changed_lines(lines, cx)))
                    .child(one_line_caption("subject", subject, cx).flex_1())
                    .child(caption(position, cx).flex_none())
                    .child(
                        icon_button("previous-file", IconName::ChevronUp, "Previous file")
                            .disabled(index == 0)
                            .on_click(cx.listener(|this, _, _, cx| this.step(-1, cx))),
                    )
                    .child(
                        icon_button("next-file", IconName::ChevronDown, "Next file")
                            .disabled(index + 1 == count)
                            .on_click(cx.listener(|this, _, _, cx| this.step(1, cx))),
                    ),
            )
            .child(div().flex_1().min_h_0().child(self.diff.clone()))
    }

    fn render_empty(&self, cx: &App) -> AnyElement {
        if let Some(error) = &self.error {
            let title = "Git cannot show the commit";
            return explained(IconName::CircleAlert, title, error.clone()).into_any_element();
        }
        match self.subject {
            Subject::Nothing => {
                empty(IconName::GitCommitHorizontal, "No commit is selected").into_any_element()
            }
            Subject::Many(count) => explained(
                IconName::GitCommitHorizontal,
                format!("{} are selected", format::count(count, "commit")),
                "Select one commit to see its changes, or two commits to compare them.",
            )
            .into_any_element(),
            Subject::Commit(_) | Subject::Range { .. } => {
                reading("Reading the commit…", cx).into_any_element()
            }
        }
    }
}

fn title(text: &str) -> Div {
    div()
        .text_size(TITLE)
        .line_height(relative(1.35))
        .font_semibold()
        .child(text!(text.to_owned()))
}

/// Shows names with their values in two columns.
fn facts(facts: impl IntoIterator<Item = (&'static str, Div)>) -> DescriptionList {
    let list = DescriptionList::horizontal()
        .small()
        .columns(1)
        .bordered(false)
        .label_width(NAME_WIDTH);
    facts.into_iter().fold(list, |list, (name, value)| {
        // Both columns start at the same line.
        let id = ElementId::from(name);
        let value = value
            .id((id.clone(), "value"))
            .min_h_6()
            .min_w_0()
            .text_size(BODY);
        let name = text!(id = (id, "name"), name);
        let name = h_flex().h_6().text_size(CAPTION).child(name);
        list.item(name.into_any_element(), value.into_any_element(), 1)
    })
}

/// Shows a person, and below the time of the work.
fn person(name: &'static str, person: &Person, time: i64, cx: &App) -> (&'static str, Div) {
    let email = one_line_caption(name, person.email.clone(), cx);
    let person = div().flex_none().child(text!(person.name.clone()));
    let value = v_flex()
        .child(h_flex().min_h_6().gap_2().child(person).child(email))
        .child(caption(format::date_time(time), cx));
    (name, value)
}

/// Returns the bar above a difference. The difference has its own border.
fn bar() -> Div {
    h_flex().flex_none().h_10().gap_2()
}

fn path_text(path: &Path) -> Stateful<Div> {
    one_line("path", path.display().to_string())
        .text_size(BODY)
        .font_medium()
}

fn copy_path(path: &Path, window: &mut Window, cx: &mut App) {
    copy(path.display().to_string(), "the path", window, cx);
}

fn show_page(model: &gpui_kit::Entity<RepositoryModel>, destination: Destination, cx: &mut App) {
    model.update(cx, |model, cx| model.show(destination, cx));
}

impl Render for Details {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self
            .selected
            .and_then(|index| Some((index, self.files.get(index)?)));
        if let Some((index, file)) = selected.filter(|_| self.is_expanded) {
            return self.render_expanded(index, file, cx).into_any_element();
        }
        let message = match &self.content {
            Some(Content::Commit(details)) => self.render_commit(details, cx),
            Some(Content::Range { from, to }) => self.render_range(from, to, cx),
            None => {
                let content = self.render_empty(cx);
                return self
                    .focusable(cx)
                    .size_full()
                    .child(content)
                    .into_any_element();
            }
        };
        let files = resizable_panel()
            .size(px(FILES_HEIGHT))
            .size_range(px(FILES_HEIGHTS.0)..px(FILES_HEIGHTS.1))
            .child(self.render_files(cx));
        v_flex()
            .size_full()
            .child(
                div()
                    .id("message-area")
                    .flex_none()
                    .max_h(relative(MESSAGE_SHARE))
                    .overflow_y_scroll()
                    .track_scroll(&self.message_scroll)
                    .p_4()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(message)
                    .vertical_scrollbar(&self.message_scroll),
            )
            .child(
                div().flex_1().min_h_0().child(
                    v_resizable("commit")
                        .child(files)
                        .child(resizable_panel().child(self.render_diff(cx))),
                ),
            )
            .into_any_element()
    }
}
