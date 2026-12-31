//! The keys that must not reach the element with the keyboard focus: the repeats of a key
//! that the user holds, and the commands for the rows behind an open menu.

use gpui_kit::{
    App, Global, Keystroke, KeystrokeEvent, Modifiers, WeakFocusHandle, Window,
    component::{WindowExt as _, input::AnyInputState},
};

/// The key context of a menu in the library.
const MENU_CONTEXT: &str = "PopupMenu";
/// The keys that move the selection, the focus, or the visible part of a list.
const MOVEMENT_KEYS: [&str; 10] = [
    "up", "down", "left", "right", "home", "end", "pageup", "pagedown", "j", "k",
];
/// The keys that change the size of the text one step.
const SIZE_KEYS: [&str; 3] = ["=", "+", "-"];
/// The keys that change a text together with the Command key: undo, paste, and delete.
const TEXT_COMMAND_KEYS: [&str; 4] = ["z", "v", "backspace", "delete"];

/// Tells whether the present key event is a repeat. A binding does not get the answer from
/// GPUI, so the answer comes from macOS. Tests use another function.
pub struct HeldKey(pub fn() -> bool);

impl Global for HeldKey {}

impl Default for HeldKey {
    fn default() -> Self {
        Self(nenrin_macos::repeats_key)
    }
}

/// The latest key that the user pressed, and the element that had the keyboard focus.
/// A strong handle would keep a closed menu alive, and a dialog would return the focus
/// to the menu.
#[derive(Default)]
struct Press(Option<(Keystroke, Option<WeakFocusHandle>)>);

impl Global for Press {}

/// Ends the repeats of a key that would start a second operation, and the keys that do not
/// belong to an open menu.
///
/// A key can also open a field or a question. The repeats of the key would then change a
/// text, or answer the question before the user reads it.
pub fn init(cx: &mut App) {
    cx.intercept_keystrokes(on_key).detach();
}

/// Returns whether macOS sends the present key again because the user holds it.
pub fn is_repeat(cx: &mut App) -> bool {
    (cx.default_global::<HeldKey>().0)()
}

fn on_key(event: &KeystrokeEvent, window: &mut Window, cx: &mut App) {
    let key = &event.keystroke;
    let focus = window.focused(cx).map(|focus| focus.downgrade());
    let has_menu = (event.context_stack.iter()).any(|context| context.contains(MENU_CONTEXT));
    if has_menu && !is_for_menu(key) {
        cx.stop_propagation();
        return;
    }
    if !is_repeat(cx) {
        cx.set_global(Press(Some((key.clone(), focus))));
        return;
    }
    let start = match &cx.default_global::<Press>().0 {
        Some((pressed, _)) if pressed.key != key.key => Start::Unknown,
        Some((pressed, place)) if *place == focus && has_same_commands(pressed, key) => Start::Here,
        Some(_) => Start::Elsewhere,
        None => Start::Unknown,
    };
    let can_repeat = match window.focused_input(cx) {
        Some(input) => can_repeat_in_text(key, start, &input),
        None => can_repeat_in_window(key),
    };
    if !can_repeat {
        cx.stop_propagation();
    }
}

/// Returns whether an open menu can use a key. A menu is an element of its row, so the other
/// keys would change the selected rows. The menus of macOS ignore the same keys.
fn is_for_menu(key: &Keystroke) -> bool {
    let has_command = key.modifiers.platform || key.modifiers.control || key.modifiers.alt;
    let is_shifted = key.modifiers.shift && key.key.chars().count() > 1;
    let is_for_rows = matches!(
        key.key.as_str(),
        "backspace" | "delete" | "pageup" | "pagedown"
    );
    !(has_command || is_shifted || is_for_rows)
}

/// Where the user pressed the key that repeats.
#[derive(Clone, Copy, PartialEq)]
enum Start {
    /// In the element with the keyboard focus, with the same modifiers.
    Here,
    /// In another element, or with other modifiers.
    Elsewhere,
    /// The app did not get the first event, for example because an input method used it.
    Unknown,
}

/// Compares the modifiers that turn a key into a command. The user can release the
/// Command key before the letter.
fn has_same_commands(one: &Keystroke, other: &Keystroke) -> bool {
    let commands = |modifiers: Modifiers| (modifiers.platform, modifiers.control);
    commands(one.modifiers) == commands(other.modifiers)
}

/// Returns whether a key can repeat outside of a text. All other keys start operations.
fn can_repeat_in_window(key: &Keystroke) -> bool {
    let name = key.key.as_str();
    name == "tab"
        || MOVEMENT_KEYS.contains(&name)
        || key.modifiers.platform && SIZE_KEYS.contains(&name)
}

/// Returns whether a key can repeat in the field with the keyboard focus.
fn can_repeat_in_text(key: &Keystroke, start: Start, input: &AnyInputState) -> bool {
    let name = key.key.as_str();
    let has_lines = matches!(input, AnyInputState::Textarea(_) | AnyInputState::Editor(_));
    match name {
        // The key also confirms a dialog with the field.
        "enter" => start == Start::Here && has_lines && !key.modifiers.platform,
        // The first press leaves the field, and the next one closes the dialog.
        "escape" => false,
        // The keys for a movement take the focus with them.
        "up" | "down" | "left" | "right" => true,
        // The key adds a space to a text with several lines.
        "tab" => !has_lines || start == Start::Here,
        _ if key.modifiers.platform => {
            start != Start::Elsewhere
                && (TEXT_COMMAND_KEYS.contains(&name) || SIZE_KEYS.contains(&name))
        }
        _ => start != Start::Elsewhere,
    }
}

#[cfg(test)]
mod menu_tests;
#[cfg(test)]
mod tests;
