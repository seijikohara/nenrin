//! The dialog that changes individual commits of the current branch.

mod plan;

use std::{collections::HashMap, ops::Range};

use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Rems, Render, Role,
    ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _, Task,
    TestSupportExt as _, UniformListScrollHandle, Window,
    component::{
        ActiveTheme as _, Sizable as _, StyledExt as _,
        alert::AlertVariant,
        button::Button,
        h_flex,
        input::{Textarea, TextareaState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::Scrollbar,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, rems, uniform_list,
};
use nenrin_git::{Commit, CommitDetails, Error, Head, Oid, Operation, RebaseStep, Repository};

use self::plan::{Choice, Plan, Step};
use crate::{
    actions::{LIST_CONTEXT, Remove, SelectFirst, SelectLast, SelectNext, SelectPrevious},
    assets::IconName,
    format,
    model::RepositoryModel,
    theme::{BODY, CAPTION},
    ui::{
        dialogs::{Form, Style, hint, open_form},
        elements::{alert, button_code, button_line, list_item, quiet_icon},
        notices,
    },
};

const WIDTH: f32 = 720.;
const ROW_HEIGHT: f32 = 34.;
/// The number of rows that the list shows without scrolling.
const VISIBLE_ROWS: usize = 9;
/// The height below the list. It contains the field, so the buttons do not move when
/// the selection changes.
const EDITOR_HEIGHT: Rems = rems(7.25);
const MESSAGE_ROWS: usize = 4;

/// The commits that a rebase can change.
struct Source {
    /// The position with the commits.
    head: Head,
    /// The commit before the first one. The first commit of the branch has none.
    base: Option<Oid>,
    commits: Vec<Commit>,
    /// The number of merges that the rebase removes.
    merges: usize,
}

/// Reads the commits after `base`, and lets the user change them. `None` starts at the
/// first commit of the branch.
pub fn open(model: &Entity<RepositoryModel>, base: Option<Oid>, window: &mut Window, cx: &mut App) {
    let read = move |repository: &Repository| Source::read(repository.head()?, base, repository);
    open_source(model, read, Vec::new(), window, cx);
}

/// Opens the dialog again after a rebase failed without a change, for example because
/// the branch had changed. The user keeps the steps, and new commits enter the list.
pub fn open_again(
    model: &Entity<RepositoryModel>,
    base: Option<Oid>,
    steps: Vec<RebaseStep>,
    head: Head,
    window: &mut Window,
    cx: &mut App,
) {
    let read = move |repository: &Repository| {
        let current = repository.head()?;
        if current.branch() == head.branch()
            && let Some(source) = Source::read(current, base, repository)?
            && !source.commits.is_empty()
        {
            return Ok(Some(source));
        }
        // The steps are valid again after the user returns to the branch.
        Source::read(head, base, repository)
    };
    open_source(model, read, steps, window, cx);
}

fn open_source(
    model: &Entity<RepositoryModel>,
    read: impl FnOnce(&Repository) -> Result<Option<Source>, Error> + Send + 'static,
    steps: Vec<RebaseStep>,
    window: &mut Window,
    cx: &mut App,
) {
    let repository = model.read(cx).repository().clone();
    let work = cx.background_spawn(async move { read(&repository) });
    let model = model.clone();
    window
        .spawn(cx, async move |cx| {
            let result = work.await;
            // The window can be closed.
            let _ = cx.update(|window, cx| match result {
                Ok(Some(source)) if !source.commits.is_empty() => {
                    let form = cx.new(|cx| Rebase::new(&model, source, steps, window, cx));
                    let style = Style::new("Edit commits", "Rebase").width(WIDTH);
                    open_form(style, form, &model, window, cx);
                }
                Ok(Some(_)) => notices::inform(
                    "There are no commits to edit",
                    "The current branch ends at this commit.",
                    window,
                    cx,
                ),
                Ok(None) => notices::inform(
                    "The commit is not in the current branch",
                    "Switch to a branch that contains the commit, and try again.",
                    window,
                    cx,
                ),
                Err(error) => {
                    notices::show_error("Git cannot read the commits", &error, window, cx);
                }
            });
        })
        .detach();
}

impl Source {
    /// Returns `None` if the commits of `head` do not contain `base`.
    fn read(head: Head, base: Option<Oid>, repository: &Repository) -> Result<Option<Self>, Error> {
        let Some(tip) = head.commit() else {
            return Ok(None);
        };
        let Some(merges) = repository.merges_to_rebase(base, tip)? else {
            return Ok(None);
        };
        Ok(Some(Self {
            commits: repository.commits_to_rebase(base, tip)?,
            head,
            base,
            merges,
        }))
    }
}

struct Rebase {
    model: Entity<RepositoryModel>,
    head: Head,
    base: Option<Oid>,
    plan: Plan,
    /// The number of merges that the rebase removes.
    merges: usize,
    selected: usize,
    messages: HashMap<Oid, Entity<TextareaState>>,
    /// The messages of combined commits. An empty text combines both messages.
    combined: HashMap<Oid, Entity<TextareaState>>,
    /// The readings of complete messages.
    reading: HashMap<Oid, Task<()>>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
}

impl Focusable for Rebase {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Form for Rebase {
    fn operation(&self, cx: &App) -> Result<Operation, SharedString> {
        if !self.plan.is_changed() {
            return Err(SharedString::default());
        }
        if let Some(problem) = self.plan.problem() {
            return Err(problem.into());
        }
        if self.base.is_none() && self.plan.result_count() == 0 {
            return Err("The branch needs at least one commit".into());
        }
        let steps = self.plan.steps().iter();
        Ok(Operation::RebaseCommits {
            base: self.base,
            steps: steps
                .map(|step| self.step(step, cx))
                .collect::<Result<_, _>>()?,
            head: self.head.clone(),
        })
    }
}

impl Rebase {
    /// Creates the list with the steps of an earlier dialog, if there was one.
    fn new(
        model: &Entity<RepositoryModel>,
        source: Source,
        steps: Vec<RebaseStep>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let Source {
            head,
            base,
            commits,
            merges,
        } = source;
        // The latest commit is the most frequent target of a change.
        let selected = commits.len() - 1;
        let plan = Plan::new(commits, &steps);
        let (mut messages, mut combined) = (HashMap::new(), HashMap::new());
        for RebaseStep { id, message, .. } in steps {
            let choice = plan.steps().iter().find(|step| step.commit.id == id);
            match (choice.map(|step| step.choice), message) {
                (Some(Choice::EditMessage), Some(message)) => {
                    messages.insert(id, message_field(message, window, cx));
                }
                (Some(Choice::Squash), message) => {
                    let message = message.unwrap_or_default();
                    combined.insert(id, combined_field(message, window, cx));
                }
                _ => {}
            }
        }
        Self {
            model: model.clone(),
            head,
            base,
            selected,
            plan,
            merges,
            messages,
            combined,
            reading: HashMap::new(),
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
        }
    }

    /// Returns the step for Git.
    fn step(&self, step: &Step, cx: &App) -> Result<RebaseStep, SharedString> {
        let id = step.commit.id;
        let text = |fields: &HashMap<Oid, Entity<TextareaState>>| {
            let text = fields.get(&id)?.read(cx).value().trim().to_owned();
            (!text.is_empty()).then_some(text)
        };
        let message = match step.choice {
            Choice::EditMessage if !self.messages.contains_key(&id) => {
                return Err(SharedString::default());
            }
            Choice::EditMessage => match text(&self.messages) {
                Some(message) => Some(message),
                None => {
                    let subject = &step.commit.subject;
                    return Err(format!("“{subject}” needs a message").into());
                }
            },
            Choice::Squash => text(&self.combined),
            _ => None,
        };
        Ok(RebaseStep {
            id,
            action: step.choice.action(),
            message,
        })
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected = index.min(self.plan.steps().len() - 1);
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn step_selection(&mut self, distance: isize, cx: &mut Context<Self>) {
        self.select(self.selected.saturating_add_signed(distance), cx);
    }

    fn choose(
        &mut self,
        index: usize,
        choice: Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.plan.choose(index, choice);
        let id = self.plan.steps()[index].commit.id;
        match choice {
            Choice::EditMessage if !self.messages.contains_key(&id) => {
                self.read_message(id, window, cx);
            }
            Choice::Squash if !self.combined.contains_key(&id) => {
                let field = combined_field(String::new(), window, cx);
                self.combined.insert(id, field);
            }
            _ => {}
        }
        self.select(index, cx);
    }

    /// Creates the field with the complete message. The list knows only its
    /// first line.
    fn read_message(&mut self, id: Oid, window: &mut Window, cx: &mut Context<Self>) {
        let repository = self.model.read(cx).repository().clone();
        let work = cx.background_spawn(async move { repository.details(id) });
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            // The dialog can be closed.
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(details) => {
                        let field = message_field(complete_message(&details), window, cx);
                        this.messages.insert(id, field);
                    }
                    Err(error) => {
                        notices::show_error("Git cannot read the message", &error, window, cx);
                    }
                }
                cx.notify();
            });
        });
        self.reading.insert(id, task);
    }

    fn move_step(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        self.plan.move_step(from, to);
        self.select(to, cx);
    }

    /// Moves the selected commit up or down.
    fn shift(&mut self, distance: isize, cx: &mut Context<Self>) {
        let last = self.plan.steps().len() - 1;
        let to = self.selected.saturating_add_signed(distance).min(last);
        self.move_step(self.selected, to, cx);
    }

    fn press(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A menu and a button in the list get their keys themselves.
        if !self.focus.is_focused(window) {
            return;
        }
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        let choice = Choice::ALL.into_iter().find(|choice| choice.key() == key);
        match (key, choice) {
            ("up", _) if modifiers.alt => self.shift(-1, cx),
            ("down", _) if modifiers.alt => self.shift(1, cx),
            (_, Some(choice)) if !modifiers.modified() => {
                self.choose(self.selected, choice, window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }
}

/// Creates the field for the new message of a commit.
fn message_field(message: String, window: &mut Window, cx: &mut App) -> Entity<TextareaState> {
    cx.new(|cx| {
        TextareaState::new(window, cx)
            .rows(MESSAGE_ROWS)
            .default_value(message)
    })
}

/// Creates the field for the message of a commit that receives other changes.
fn combined_field(message: String, window: &mut Window, cx: &mut App) -> Entity<TextareaState> {
    cx.new(|cx| {
        TextareaState::new(window, cx)
            .rows(MESSAGE_ROWS)
            .placeholder("Message of the combined commit. Empty: both messages")
            .default_value(message)
    })
}

fn complete_message(details: &CommitDetails) -> String {
    let message = [details.commit.subject.as_str(), &details.body].join("\n\n");
    message.trim_end().to_owned()
}

/// The row that the user drags.
#[derive(Clone)]
struct DraggedStep {
    index: usize,
    subject: SharedString,
}

/// The picture of a row below the pointer.
struct DragPreview(SharedString);

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .max_w(rems(24.))
            .px_3()
            .py_1()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_md()
            .text_size(BODY)
            .truncate()
            .child(self.0.clone())
    }
}

impl Rebase {
    fn choice_menu(
        this: &Entity<Self>,
        index: usize,
        current: Choice,
        menu: PopupMenu,
    ) -> PopupMenu {
        Choice::ALL.into_iter().fold(menu, |menu, choice| {
            let this = this.clone();
            menu.item(
                PopupMenuItem::new(choice.label())
                    .checked(choice == current)
                    .on_click(move |_, window, cx| {
                        this.update(cx, |this, cx| {
                            this.choose(index, choice, window, cx);
                            this.focus.focus(window, cx);
                        });
                    }),
            )
        })
    }

    /// Shows a commit. The row has no space for the radio buttons of GPUI Kit, so a menu
    /// selects what happens with the commit.
    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let Step { commit, choice, .. } = &self.plan.steps()[index];
        let choice = *choice;
        let subject = SharedString::from(commit.subject.clone());
        let id = commit.id.short();
        let dragged = DraggedStep {
            index,
            subject: subject.clone(),
        };
        let this = cx.entity();
        let line = theme.primary;
        let button = Button::new(("choice", index))
            .outline()
            .xsmall()
            .h_6()
            .label(choice.label())
            .dropdown_caret(true)
            .accessibility_label(format!("What happens with “{subject}”: {}", choice.label()))
            .dropdown_menu(move |menu, _, _| Self::choice_menu(&this, index, choice, menu));
        let content = h_flex()
            .h(px(ROW_HEIGHT))
            .gap_2()
            .child(quiet_icon(IconName::GripVertical, cx).flex_none())
            .child(div().flex_none().w(rems(7.5)).child(button))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .overflow_hidden()
                    .when(choice.joins_previous(), |this| {
                        this.pl_3()
                            .child(quiet_icon(IconName::CornerDownRight, cx).flex_none())
                    })
                    .child(
                        button_line("subject", subject.clone())
                            .when(choice == Choice::Drop, |this| {
                                this.line_through().text_color(theme.muted_foreground)
                            }),
                    ),
            )
            .child(
                button_code(id.clone(), cx)
                    .flex_none()
                    .text_size(CAPTION)
                    .text_color(theme.muted_foreground),
            );
        let label = format!("{}: {subject}", choice.label());
        list_item(("step", index), label, self.selected == index)
            .aria_description(id)
            .w_full()
            .h(px(ROW_HEIGHT))
            .py_0()
            .px_2()
            .text_size(BODY)
            .child(content)
            .on_drag(dragged, |dragged, _, _, cx| {
                cx.new(|_| DragPreview(dragged.subject.clone()))
            })
            .drag_over::<DraggedStep>(move |style, dragged, _, _| {
                let style = style.border_color(line);
                // The line shows the side on which the row arrives.
                if dragged.index > index {
                    style.border_t_2()
                } else {
                    style.border_b_2()
                }
            })
            .on_drop(cx.listener(move |this, dragged: &DraggedStep, window, cx| {
                this.focus.focus(window, cx);
                this.move_step(dragged.index, index, cx);
            }))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.focus.focus(window, cx);
                this.select(index, cx);
            }))
            .into_any_element()
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        range.map(|index| self.render_row(index, cx)).collect()
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = self.plan.steps().len();
        let theme = cx.theme();
        let (border, radius) = (theme.border, theme.radius);
        div()
            .id("steps")
            .relative()
            .h(px(ROW_HEIGHT * count.min(VISIBLE_ROWS) as f32 + 2.))
            .rounded(radius)
            .border_1()
            .border_color(border)
            .overflow_hidden()
            .track_focus(&self.focus)
            .key_context(LIST_CONTEXT)
            .role(Role::List)
            .aria_label("Commits, the oldest first")
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step_selection(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step_selection(-1, cx)))
            .on_action(cx.listener(|this, _: &SelectFirst, _, cx| this.select(0, cx)))
            .on_action(cx.listener(|this, _: &SelectLast, _, cx| this.select(usize::MAX, cx)))
            .on_action(cx.listener(|this, _: &Remove, window, cx| {
                this.choose(this.selected, Choice::Drop, window, cx);
            }))
            .on_key_down(cx.listener(Self::press))
            .child(
                uniform_list("rows", count, cx.processor(Self::render_rows))
                    .size_full()
                    .track_scroll(&self.scroll),
            )
            .child(Scrollbar::vertical(&self.scroll))
            .into_any_element()
    }

    /// Explains the choice of the selected commit, and shows its field.
    fn render_editor(&self, cx: &App) -> AnyElement {
        let step = &self.plan.steps()[self.selected];
        let field = match step.choice {
            Choice::EditMessage => self.messages.get(&step.commit.id),
            Choice::Squash => self.combined.get(&step.commit.id),
            _ => None,
        };
        let explanation = format!("{}: {}", step.choice.label(), step.choice.explanation());
        v_flex()
            .min_h(EDITOR_HEIGHT)
            .gap_2()
            .child(hint(explanation, cx))
            .children(field.map(|field| Textarea::new(field).aria_label("Message").text_size(BODY)))
            .into_any_element()
    }

    /// Shows how many commits remain.
    fn render_result(&self) -> AnyElement {
        let before = format::count(self.plan.steps().len(), "commit");
        let after = self.plan.result_count();
        let verb = if self.plan.steps().len() == 1 {
            "becomes"
        } else {
            "become"
        };
        let stops = match self.plan.stop_count() {
            0 => String::new(),
            1 => " The rebase stops one time.".to_owned(),
            count => format!(" The rebase stops {count} times."),
        };
        let merges = (self.merges > 0).then(|| {
            let merges = format::count(self.merges, "merge");
            let text = format!("The rebase removes {merges}. All commits are then in one line.");
            alert("merges", AlertVariant::Warning, text.into())
        });
        let result = SharedString::from(format!("{before} {verb} {after}.{stops}"));
        v_flex()
            .gap_2()
            .child(
                div()
                    .id("result")
                    .test_support()
                    .role(Role::Label)
                    .aria_label(result.clone())
                    .text_size(BODY)
                    .font_medium()
                    .child(result),
            )
            .children(merges)
            .into_any_element()
    }
}

impl Render for Rebase {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let keys = Choice::ALL.map(|choice| {
            let key = choice.key().to_uppercase();
            format!("{key} {}", choice.label().to_lowercase())
        });
        v_flex()
            .gap_3()
            .child(
                v_flex()
                    .child(hint(
                        "The oldest commit is at the top. Drag a commit, or press ⌥↑ or ⌥↓, to \
                         move it.",
                        cx,
                    ))
                    .child(hint(format!("Keys: {}", keys.join(", ")), cx)),
            )
            .child(self.render_list(cx))
            .child(self.render_editor(cx))
            .child(self.render_result())
    }
}

#[cfg(test)]
mod tests;
