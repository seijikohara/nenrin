//! The dialog for a new stash.

use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement as _,
    Render, SharedString, Styled as _, Window,
    component::{
        checkbox::Checkbox,
        input::{Input, InputState},
        v_flex,
    },
    prelude::FluentBuilder as _,
};
use nenrin_git::{ChangeKind, Operation};

use super::{Form, Style, field, hint, open_form};
use crate::{
    format,
    model::{RepositoryModel, Snapshot},
};

/// Asks for a message, and saves the changes for later.
pub fn save(model: &Entity<RepositoryModel>, window: &mut Window, cx: &mut App) {
    let Some(snapshot) = model.read(cx).snapshot().cloned() else {
        return;
    };
    let form = cx.new(|cx| SaveStash::new(&snapshot, window, cx));
    let style = Style::new("Stash the changes", "Stash changes");
    open_form(style, form, model, window, cx);
}

struct SaveStash {
    message: Entity<InputState>,
    includes_untracked: bool,
    /// The numbers of files.
    tracked: usize,
    untracked: usize,
    conflicts: usize,
}

impl SaveStash {
    fn new(snapshot: &Snapshot, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let changes = &snapshot.status.changes;
        let untracked = changes
            .iter()
            .filter(|change| change.unstaged == Some(ChangeKind::Untracked))
            .count();
        let tracked = changes.len() - untracked;
        Self {
            message: cx.new(|cx| InputState::new(window, cx).placeholder("What the changes do")),
            // Without the untracked files, the stash would be empty.
            includes_untracked: tracked == 0 && untracked > 0,
            tracked,
            untracked,
            conflicts: snapshot.conflicts(),
        }
    }
}

impl Focusable for SaveStash {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.message.focus_handle(cx)
    }
}

impl Form for SaveStash {
    fn operation(&self, cx: &App) -> Result<Operation, SharedString> {
        if self.conflicts > 0 {
            return Err("Resolve the conflicts first. Git cannot stash them".into());
        }
        if self.tracked + self.untracked == 0 {
            return Err("There are no changes to stash".into());
        }
        if self.tracked == 0 && !self.includes_untracked {
            return Err("All changed files are untracked. Include them in the stash".into());
        }
        Ok(Operation::SaveStash {
            message: self.message.read(cx).value().trim().to_owned(),
            includes_untracked: self.includes_untracked,
        })
    }
}

impl Render for SaveStash {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_4()
            .child(field("Message", Input::new(&self.message)))
            .when(self.untracked > 0, |this| {
                this.child(
                    v_flex()
                        .gap_1p5()
                        .child(
                            Checkbox::new("untracked")
                                .label("Include untracked files")
                                .checked(self.includes_untracked)
                                .on_change(cx.listener(|this, is_checked, _, cx| {
                                    this.includes_untracked = *is_checked;
                                    cx.notify();
                                })),
                        )
                        .child(hint(
                            format!(
                                "Git does not track {}.",
                                format::count(self.untracked, "file")
                            ),
                            cx,
                        )),
                )
            })
    }
}
