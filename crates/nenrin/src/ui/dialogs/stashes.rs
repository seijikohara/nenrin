//! The dialog for a new stash.

use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, IntoElement, Render,
    SharedString, Window,
    component::{
        checkbox::Checkbox,
        input::{Input, InputState},
    },
};
use nenrin_git::{ChangeKind, Operation};

use super::{Form, Style, explain, field, fields, open_form, unlabeled};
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
        let message = Input::new(&self.message).aria_label("Message");
        let includes_untracked = Checkbox::new("untracked")
            .label("Include untracked files")
            .checked(self.includes_untracked)
            .on_change(cx.listener(|this, is_checked, _, cx| {
                this.includes_untracked = *is_checked;
                cx.notify();
            }));
        let files = format::count(self.untracked, "file");
        fields().child(field("Message", message)).child(
            explain(
                unlabeled(includes_untracked),
                format!("Git does not track {files}."),
            )
            .visible(self.untracked > 0),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use nenrin_git::testing::TestRepository;

    use super::*;
    use crate::ui::dialogs::testing::TestWindow;

    #[gpui_kit::test]
    fn the_dialog_starts_at_the_message(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Add a file");
        test.write("a.txt", "two\n");
        let mut window = TestWindow::new(test.repository(), cx);
        window.open(save);
        assert_eq!(window.is_focused("Message"), Some(true));
        assert!(!window.has("Include untracked files"));
        window.press("escape");

        test.write("b.txt", "one\n");
        let mut window = TestWindow::new(test.repository(), cx);
        window.open(save);
        window.press("tab");
        assert_eq!(window.is_focused("Include untracked files"), Some(true));
        window.write_to("Message", "Try a value");
        window.press("enter");
        let list = test.git(&["stash", "list"]);
        assert!(list.contains("Try a value"), "{list}");
    }
}
