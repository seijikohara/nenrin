//! The dialog that moves the current branch to a commit.

use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window,
    component::{
        radio::{Radio, RadioGroup},
        v_flex,
    },
    div, relative, text,
};
use nenrin_git::{Commit, Head, Operation, ResetMode};

use crate::{
    model::RepositoryModel,
    theme::BODY,
    ui::dialogs::{Form, Style, button_hint, open_form},
};

const MODES: [ResetMode; 3] = [ResetMode::Soft, ResetMode::Mixed, ResetMode::Hard];

/// Returns the name of a mode, and what it does.
const fn words(mode: ResetMode) -> (&'static str, &'static str) {
    match mode {
        ResetMode::Soft => (
            "Soft",
            "Keep the files. The changes of the removed commits are staged.",
        ),
        ResetMode::Mixed => (
            "Mixed",
            "Keep the files. The changes of the removed commits are not staged.",
        ),
        ResetMode::Hard => (
            "Hard",
            "Change the files too. All uncommitted changes of tracked files disappear.",
        ),
    }
}

/// Asks what a reset of the branch in `head` does with the changes. `head` is the
/// position that the menu showed. `waiting` is the name of an interrupted operation.
pub fn open(
    model: &Entity<RepositoryModel>,
    head: Head,
    waiting: Option<&str>,
    commit: &Commit,
    window: &mut Window,
    cx: &mut App,
) {
    let name = head.branch().unwrap_or("HEAD").to_owned();
    let mut explanation = format!(
        "{name} moves to the commit {}, “{}”.",
        commit.id.short(),
        commit.subject
    );
    let mut style = Style::new(format!("Reset {name}"), "Reset");
    if let Some(waiting) = waiting {
        // The list of operations contains the interrupted operation only as a whole.
        explanation.push_str(&format!(
            " The {waiting} is not complete, so an undo cannot restore the current state."
        ));
        style = style.dangerous();
    }
    let form = cx.new(|cx| Reset {
        explanation: explanation.into(),
        target: commit.id.to_string(),
        mode: ResetMode::Mixed,
        head,
        without_undo: waiting.is_some(),
        focus: cx.focus_handle(),
    });
    open_form(style, form, model, window, cx);
}

struct Reset {
    explanation: SharedString,
    target: String,
    mode: ResetMode,
    head: Head,
    without_undo: bool,
    focus: FocusHandle,
}

impl Focusable for Reset {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Form for Reset {
    fn operation(&self, _: &App) -> Result<Operation, SharedString> {
        Ok(Operation::Reset {
            target: self.target.clone(),
            mode: self.mode,
            head: self.head.clone(),
            without_undo: self.without_undo,
        })
    }
}

impl Render for Reset {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let modes = MODES.map(|mode| {
            let (label, explanation) = words(mode);
            Radio::new(label)
                .aria_description(explanation)
                .label(label) // The text continues in the next line only in a block. The library does
                // not subtract the width of the circle.
                .child(button_hint(explanation, cx).block().pr_6())
        });
        v_flex()
            .track_focus(&self.focus)
            .gap_4()
            .child(
                div()
                    .text_size(BODY)
                    .line_height(relative(1.5))
                    .child(text!(self.explanation.clone())),
            )
            .child(
                RadioGroup::vertical("mode")
                    .gap_3()
                    .children(modes)
                    .selected_index(MODES.iter().position(|mode| *mode == self.mode))
                    .on_change(cx.listener(|this, index: &usize, _, cx| {
                        this.mode = MODES[*index];
                        cx.notify();
                    })),
            )
    }
}
