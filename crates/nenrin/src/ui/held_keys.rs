//! Keys that the user still holds when a dialog appears.
//!
//! The Return key can open a dialog and still be down when the dialog has the focus.
//! macOS then repeats the key. A repeat must not start an operation that the user
//! has not read.
//!
//! A key binding does not know whether a key repeats. The fields in a dialog
//! therefore have no binding for the Return key, and the event reaches listeners.

use gpui_kit::{
    App, Div, InteractiveElement, IntoElement, KeyBinding, KeyDownEvent, NoAction,
    ParentElement as _, component::button::Button, div,
};

/// The key context of the content of a dialog.
const DIALOG_CONTEXT: &str = "NenrinDialog";
/// The key context of a field in which the Return key starts a new line.
const LONG_TEXT_CONTEXT: &str = "NenrinLongText";
/// The context in which the library draws the list of a menu with a search field.
const LIST_CONTEXT: &str = "List";

/// Removes the Return key from the fields in a dialog. The library must have
/// registered its keys before, because the last binding wins.
pub fn init(cx: &mut App) {
    let fields = format!("({DIALOG_CONTEXT} > Input) && !{LONG_TEXT_CONTEXT} && !{LIST_CONTEXT}");
    cx.bind_keys([KeyBinding::new("enter", NoAction, Some(&fields))]);
}

/// Keeps the repeats of the Return key from a dialog. `content` must contain all
/// elements of the dialog that can have the focus, except the buttons.
pub fn ignore_in_dialog<E: InteractiveElement>(content: E) -> E {
    content
        .key_context(DIALOG_CONTEXT)
        .capture_key_down(|event, _, cx| {
            if event.is_held && is_return(event) {
                cx.stop_propagation();
            }
        })
}

/// Keeps the repeats of the Return key and the Space key from a button.
pub fn ignore_in_button(button: Button) -> Button {
    button.capture_key_down(|event, window, _| {
        if event.is_held && (is_return(event) || event.keystroke.key == "space") {
            window.prevent_default();
        }
    })
}

/// Shows a field with several lines in a dialog.
pub fn long_text(field: impl IntoElement) -> Div {
    div().key_context(LONG_TEXT_CONTEXT).child(field)
}

/// Returns whether the event is the Return key without other keys.
pub fn is_return(event: &KeyDownEvent) -> bool {
    event.keystroke.key == "enter" && !event.keystroke.modifiers.modified()
}
