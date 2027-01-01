//! Dialogs that ask for the options of an operation.
//!
//! An operation that the user can undo starts without a question. A dialog
//! appears only if the operation needs options, or if no undo is possible. It
//! shows the exact Git commands before they run.

mod branch_picker;
pub mod branches;
pub mod commits;
mod divergence;
mod merges;
pub mod recovery;
pub mod remotes;
pub mod repositories;
pub mod settings;
pub mod stashes;
pub mod tags;
#[cfg(test)]
pub(crate) mod testing;
pub mod worktrees;

use std::{
    cell::{Cell, OnceCell},
    panic::Location,
    rc::Rc,
};

use gpui_kit::{
    App, Div, ElementId, Entity, FocusHandle, Focusable, IntoElement, ParentElement as _, Render,
    RenderOnce, SharedString, StatefulInteractiveElement as _, Styled as _, Text, Window,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::{Dialog, DialogEntrance, DialogFooter},
        form::{self, Field},
        radio::Radio,
        v_flex,
    },
    div, px, relative, text,
};
use nenrin_git::Operation;

use super::elements::code;
use crate::{
    model::RepositoryModel,
    theme::{BODY, CAPTION},
};

/// The width of a dialog without an own width.
const WIDTH: f32 = 480.;

/// Reads the operations of a dialog from its fields.
type ReadOperations = Rc<dyn Fn(&App) -> Result<Vec<Operation>, SharedString>>;
/// Reads the words of a dialog. They can depend on its fields.
type ReadStyle = Rc<dyn Fn(&App) -> Style>;

/// The fields of a dialog that performs an operation.
pub trait Form: Render + Focusable {
    /// Returns the operation for the current values.
    ///
    /// # Errors
    ///
    /// The text explains why no operation can run. It disables the button. An
    /// empty text means that the user has not filled a required field yet.
    fn operation(&self, cx: &App) -> Result<Operation, SharedString>;

    /// Returns the words and the importance if they depend on the values.
    fn style(&self, _: &App) -> Option<Style> {
        None
    }

    /// Returns whether the app opens the dialog on its own, for example after a
    /// server refused a push. The user can write a text at that moment. The first
    /// focus is therefore the button Cancel.
    fn is_unexpected(&self) -> bool {
        false
    }
}

/// The control that has the focus when a dialog appears.
enum FirstFocus {
    Content(FocusHandle),
    /// The button that performs the operation.
    Perform,
    Cancel,
}

/// The words and the importance of a dialog.
#[derive(Clone, Debug)]
pub struct Style {
    title: SharedString,
    button: SharedString,
    is_dangerous: bool,
    width: f32,
}

impl Style {
    /// `button` is the verb on the button that performs the operation.
    pub fn new(title: impl Into<SharedString>, button: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            button: button.into(),
            is_dangerous: false,
            width: WIDTH,
        }
    }

    /// Gives a dialog with a list more space.
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// Marks an operation that no undo can reverse.
    pub fn dangerous(mut self) -> Self {
        self.is_dangerous = true;
        self
    }
}

/// Opens a dialog with fields. The Return key performs the operation.
pub fn open_form<F: Form>(
    style: Style,
    form: Entity<F>,
    model: &Entity<RepositoryModel>,
    window: &mut Window,
    cx: &mut App,
) {
    let read = {
        let form = form.clone();
        Rc::new(move |cx: &App| form.read(cx).operation(cx).map(|operation| vec![operation]))
    };
    let style = {
        let form = form.clone();
        Rc::new(move |cx: &App| form.read(cx).style(cx).unwrap_or_else(|| style.clone()))
    };
    let focus = if form.read(cx).is_unexpected() {
        FirstFocus::Cancel
    } else {
        FirstFocus::Content(form.focus_handle(cx))
    };
    let perform = perform_in(model);
    open(style, form, read, focus, perform, window, cx);
}

/// Opens a dialog that explains an operation without options.
pub fn confirm(
    style: Style,
    explanation: impl Into<SharedString>,
    operation: Operation,
    model: &Entity<RepositoryModel>,
    window: &mut Window,
    cx: &mut App,
) {
    let perform = perform_in(model);
    confirm_all(style, explanation, vec![operation], perform, window, cx);
}

/// Opens a dialog that explains several operations. `perform` starts them after
/// the user agrees.
pub fn confirm_all(
    style: Style,
    explanation: impl Into<SharedString>,
    operations: Vec<Operation>,
    perform: impl Fn(Vec<Operation>, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let explanation = Explanation(explanation.into());
    let read = Rc::new(move |_: &App| Ok(operations.clone()));
    let focus = if style.is_dangerous {
        FirstFocus::Cancel
    } else {
        FirstFocus::Perform
    };
    let style = Rc::new(move |_: &App| style.clone());
    open(style, explanation, read, focus, perform, window, cx);
}

/// Returns a function that adds operations to the requests of a repository.
fn perform_in(model: &Entity<RepositoryModel>) -> impl Fn(Vec<Operation>, &mut App) + 'static {
    let model = model.clone();
    move |operations, cx| {
        model.update(cx, |model, cx| {
            for operation in operations {
                model.perform(operation, cx);
            }
        });
    }
}

/// A paragraph in a dialog.
#[derive(Clone, IntoElement)]
struct Explanation(SharedString);

impl RenderOnce for Explanation {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .text_size(BODY)
            .line_height(relative(1.5))
            .child(text!(self.0))
    }
}

/// Opens a dialog.
fn open(
    style: ReadStyle,
    content: impl IntoElement + Clone + 'static,
    read: ReadOperations,
    focus: FirstFocus,
    perform: impl Fn(Vec<Operation>, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let perform = Rc::new(perform);
    let (cancel_focus, perform_focus) = (cx.focus_handle(), cx.focus_handle());
    let focus = match focus {
        FirstFocus::Content(focus) => focus,
        FirstFocus::Perform => perform_focus.clone(),
        FirstFocus::Cancel => cancel_focus.clone(),
    };
    let is_first = Cell::new(true);
    let dialog_focus: Rc<OnceCell<FocusHandle>> = Rc::default();
    let own_focus = dialog_focus.clone();
    let build = move |dialog: Dialog, window: &mut Window, cx: &mut App| {
        if is_first.replace(false) {
            focus.focus(window, cx);
        }
        let operations = read(cx);
        let style = style(cx);
        let perform = {
            let (read, perform) = (read.clone(), perform.clone());
            move |cx: &mut App| match read(cx) {
                Ok(operations) => {
                    perform(operations, cx);
                    true
                }
                Err(_) => false,
            }
        };
        let on_key = perform.clone();
        let own_focus = own_focus.clone();
        let is_dangerous = style.is_dangerous;
        let button = Button::new("perform")
            .label(style.button)
            .track_focus(&perform_focus)
            .disabled(operations.is_err())
            .on_click(move |_, window, cx| {
                if perform(cx) {
                    window.close_dialog(cx);
                }
            });
        let button = if is_dangerous {
            button.danger()
        } else {
            button.primary()
        };
        dialog
            .title(style.title)
            .w(px(style.width))
            .entrance(DialogEntrance::FadeSlide)
            .child(
                v_flex()
                    .gap_4()
                    .child(content.clone())
                    .children(outcome(&operations, cx)),
            )
            // The library calls this for the Return key while no button has the focus.
            // An operation without an undo needs its button. The dialog itself has the
            // focus after its focused element disappeared. The user then sees no focus.
            .on_ok(move |_, window, cx| {
                let is_lost = own_focus
                    .get()
                    .is_some_and(|focus| focus.is_focused(window));
                !is_dangerous && !is_lost && on_key(cx)
            })
            .footer(
                DialogFooter::new()
                    .child(
                        close_button("cancel", "Cancel")
                            .outline()
                            .track_focus(&cancel_focus),
                    )
                    .child(button),
            )
    };
    // A dialog returns the focus to the element that had it before. A menu keeps
    // the focus until its command ends, and disappears then. The keys would have
    // no target after the dialog.
    window.defer(cx, move |window, cx| {
        window.open_dialog(cx, build);
        // The library gives the focus to the new dialog itself.
        if let Some(focus) = window.focused(cx) {
            let _ = dialog_focus.set(focus);
        }
    });
}

/// Returns a button that closes the dialog. The wrappers of the library ignore the
/// keyboard, so the Return key on Cancel would perform the operation.
fn close_button(id: &'static str, label: &'static str) -> Button {
    Button::new(id)
        .label(label)
        .on_click(|_, window, cx| window.close_dialog(cx))
}

/// Shows the commands that will run, or the reason why no command can run.
/// A reason can concern several fields, so the error of one `Field` does not fit.
fn outcome(
    operations: &Result<Vec<Operation>, SharedString>,
    cx: &App,
) -> Option<impl IntoElement + use<>> {
    let theme = cx.theme();
    match operations {
        Ok(operations) => {
            let commands: Vec<String> = operations.iter().flat_map(Operation::commands).collect();
            (!commands.is_empty()).then(|| {
                div()
                    .w_full()
                    .px_3()
                    .py_2()
                    .rounded(theme.radius)
                    .bg(theme.muted)
                    .text_size(CAPTION)
                    .line_height(relative(1.5))
                    .child(code(commands.join("\n"), cx))
            })
        }
        Err(problem) if problem.is_empty() => None,
        Err(problem) => Some(
            div()
                .text_size(CAPTION)
                .text_color(theme.red)
                .child(text!(problem.clone())),
        ),
    }
}

/// Returns the container for the fields of a dialog.
pub fn fields() -> form::Form {
    // The size sets only the space between a field, its label, and its description.
    form::Form::vertical().large().gap_4().label_text_size(BODY)
}

/// Returns a field with its label.
pub fn field(label: impl Into<SharedString>, input: impl IntoElement) -> Field {
    let label = label.into();
    Field::new()
        .label_fn(move |_, _| text!(id = label.clone(), label.clone()))
        .child(input)
}

/// Adds the explanation of a field below its control. VoiceOver does not read the text of
/// [`Field::description`].
pub fn explain(field: Field, explanation: impl Into<SharedString>) -> Field {
    let explanation = explanation.into();
    field.description_fn(move |_, _| text!(explanation.clone()))
}

/// Returns a field for a control that shows its own label.
pub fn unlabeled(input: impl IntoElement) -> Field {
    Field::new().label_indent(false).child(input)
}

/// Shows an explanation in small letters.
///
/// The place of the call identifies the text for VoiceOver.
#[track_caller]
pub fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    let id = ElementId::CodeLocation(*Location::caller());
    button_hint(Text::new(id, text.into()), cx)
}

/// Shows the explanation of an option below it. The explanation is also the description of
/// the option for VoiceOver.
pub fn explained_option(option: Radio, explanation: impl Into<SharedString>, cx: &App) -> Radio {
    let explanation = explanation.into();
    option
        .aria_description(explanation.clone())
        .child(button_hint(explanation, cx))
}

/// Shows an explanation in small letters, in an element with a description for VoiceOver.
pub fn button_hint(text: impl IntoElement, cx: &App) -> Div {
    // The width of the text must not widen the parent. A long text wraps.
    div()
        .w_0()
        .min_w_full()
        .text_size(CAPTION)
        .line_height(relative(1.4))
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

/// Checks the name of a branch or a tag by the rules of Git.
///
/// # Errors
///
/// Returns the problem, or an empty text for an empty name.
pub fn check_name(name: &str) -> Result<(), SharedString> {
    if name.is_empty() {
        return Err(SharedString::default());
    }
    let has_forbidden_character = name
        .chars()
        .any(|letter| letter.is_control() || " ~^:?*[\\".contains(letter));
    let problem = if name.contains(' ') {
        "The name must not contain spaces"
    } else if has_forbidden_character {
        "The name must not contain the characters ~ ^ : ? * [ \\"
    } else if name.starts_with('-') {
        "The name must not start with a hyphen"
    } else if name.starts_with('/') || name.ends_with('/') || name.contains("//") {
        "The name must have text on both sides of a slash"
    } else if name.contains("..") || name.contains("@{") || name == "@" {
        "The name must not contain .. or @{"
    } else if name.ends_with('.') || name.split('/').any(|part| part.starts_with('.')) {
        "No part of the name must start or end with a dot"
    } else if name.split('/').any(|part| part.ends_with(".lock")) {
        "No part of the name must end with .lock"
    } else {
        return Ok(());
    };
    Err(problem.into())
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use nenrin_git::testing::TestRepository;

    use super::{testing::TestWindow, *};

    #[gpui_kit::test]
    fn the_keyboard_uses_the_button_with_the_focus(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        let mut window = TestWindow::new(test.repository(), cx);
        for key in ["enter", "space"] {
            window.open(|model, window, cx| tags::create(model, "HEAD", window, cx));
            window.write("v1.0");
            window.move_focus_to("Cancel");
            window.press(key);
            assert!(!window.has("Create tag"), "{key} closes the dialog");
            assert_eq!(test.git(&["tag", "--list"]), "", "{key} creates no tag");
        }
        for (key, tag) in [("enter", "v1.0"), ("space", "v2.0")] {
            window.open(|model, window, cx| tags::create(model, "HEAD", window, cx));
            window.write(tag);
            window.move_focus_to("Create tag");
            window.press(key);
            assert!(!window.has("Create tag"), "{key} closes the dialog");
            assert_eq!(test.git(&["tag", "--list", tag]).trim(), tag);
        }
    }

    #[gpui_kit::test]
    fn an_operation_without_undo_needs_its_button(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        test.git(&["tag", "v1.0"]);
        let mut window = TestWindow::new(test.repository(), cx);
        let open = |model: &Entity<RepositoryModel>, window: &mut Window, cx: &mut App| {
            let style = Style::new("Delete v1.0?", "Delete the tag").dangerous();
            let name = "v1.0".to_owned();
            confirm(style, "", Operation::DeleteTag { name }, model, window, cx);
        };
        window.open(open);
        assert_eq!(window.is_focused("Cancel"), Some(true));
        window.press("enter");
        assert!(!window.has("Delete the tag"));
        assert_eq!(test.git(&["tag", "--list"]).trim(), "v1.0");

        window.open(open);
        window.move_focus_to("Delete the tag");
        window.press("enter");
        assert_eq!(test.git(&["tag", "--list"]), "");
    }

    #[gpui_kit::test]
    fn a_held_key_performs_no_operation(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        test.git(&["checkout", "--quiet", "-b", "topic"]);
        test.commit("Topic");
        test.git(&["checkout", "--quiet", "main"]);
        test.write("new.txt", "text");
        let mut window = TestWindow::new(test.repository(), cx);
        // The first focus is the content, a field, or a button.
        let merge = |model: &Entity<RepositoryModel>, window: &mut Window, cx: &mut App| {
            merges::merge_from(model, "topic", window, cx);
        };
        let confirm = |model: &Entity<RepositoryModel>, window: &mut Window, cx: &mut App| {
            let (style, names) = (Style::new("Delete?", "Delete"), vec!["topic".to_owned()]);
            confirm(
                style,
                "",
                Operation::DeleteBranches { names },
                model,
                window,
                cx,
            );
        };
        type Open = fn(&Entity<RepositoryModel>, &mut Window, &mut App);
        for (open, button) in [
            (merge as Open, "Merge"),
            (stashes::save as Open, "Stash changes"),
            (confirm as Open, "Delete"),
        ] {
            for key in ["enter", "space"] {
                window.open(open);
                window.repeat(key);
                assert!(window.has("Cancel"), "{key} keeps the dialog with {button}");
                assert!(window.snapshot().journal.is_empty(), "{key} runs {button}");
                window.click("Cancel");
            }
        }
        window.open(merge);
        window.press("enter");
        assert_eq!(window.snapshot().journal.len(), 1);
    }

    #[gpui_kit::test]
    fn the_return_key_needs_a_visible_focus(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        test.git(&["checkout", "--quiet", "-b", "topic"]);
        test.commit("Topic");
        test.git(&["checkout", "--quiet", "main"]);
        let mut window = TestWindow::new(test.repository(), cx);
        window.open(|model, window, cx| merges::merge_from(model, "topic", window, cx));
        assert!(window.is_enabled("Merge"));
        // The focused element disappears, and the dialog itself gets the focus.
        window.update(|window, cx| window.blur(cx));
        window.settle();
        window.repeat("enter");
        window.press("enter");
        assert!(window.has("Cancel"));
        assert!(window.snapshot().journal.is_empty());
        window.press("escape");
        assert!(!window.has("Cancel"));
    }

    #[gpui_kit::test]
    fn return_starts_a_new_line_in_a_long_text(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        let mut window = TestWindow::new(test.repository(), cx);
        window.open(|model, window, cx| tags::create(model, "HEAD", window, cx));
        window.write("v1.0");
        window.write_to("Message", "First");
        window.press("enter");
        window.insert("Second");
        window.click("Create tag");
        let message = test.git(&["tag", "--list", "--format=%(contents)", "v1.0"]);
        assert_eq!(message.trim(), "First\nSecond");
    }

    #[test]
    fn names_follow_the_rules_of_git() {
        for name in ["main", "feat/login", "v1.0", "日本", "a-b_c", "x@y"] {
            assert_eq!(check_name(name), Ok(()), "{name}");
        }
        for name in [
            "", " ", "a b", "a~b", "-a", "/a", "a/", "a//b", "a..b", "a@{b", "@", "a.", ".a",
            "a/.b", "a.lock", "a.lock/b", "a\u{7}",
        ] {
            assert!(check_name(name).is_err(), "{name}");
        }
    }
}
