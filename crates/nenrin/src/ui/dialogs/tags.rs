//! The commands for tags.

use std::sync::Arc;

use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement as _,
    Render, SharedString, Styled as _, Window,
    component::{
        input::{Input, InputState, Textarea, TextareaState},
        menu::{PopupMenu, PopupMenuItem},
        v_flex,
    },
};
use nenrin_git::Operation;

use super::{
    Form, Style,
    branches::{copy_item, create_item, perform, read_revision},
    check_name, field, hint, open_form,
};
use crate::{
    assets::IconName,
    model::{RepositoryModel, Snapshot},
    ui::held_keys,
};

/// The rows of the message without text, and the most rows before it scrolls.
const MESSAGE_ROWS: (usize, usize) = (3, 8);

/// Adds the commands for a tag.
pub fn tag_menu(
    menu: PopupMenu,
    model: &Entity<RepositoryModel>,
    snapshot: &Arc<Snapshot>,
    index: usize,
) -> PopupMenu {
    let Some(tag) = snapshot.refs.tags.get(index) else {
        return menu;
    };
    let name = &tag.name;
    // A branch can have the same name as the tag.
    let full_name = tag.full_name();
    let switch = Operation::SwitchCommit {
        target: full_name.clone(),
    };
    let delete = Operation::DeleteTag { name: name.clone() };
    let menu = menu
        .item(
            PopupMenuItem::new("Switch to this tag")
                .icon(IconName::Check)
                .on_click(perform(model, switch)),
        )
        .item(create_item(model, &full_name))
        .separator();
    let menu = snapshot.remotes.iter().fold(menu, |menu, remote| {
        let push = Operation::PushTag {
            remote: remote.name.clone(),
            name: name.clone(),
        };
        menu.item(
            PopupMenuItem::new(format!("Push to {}", remote.name))
                .icon(IconName::ArrowUpFromLine)
                .on_click(perform(model, push)),
        )
    });
    let menu = if snapshot.remotes.is_empty() {
        menu
    } else {
        menu.separator()
    };
    menu.item(copy_item(name)).item(
        PopupMenuItem::new("Delete")
            .icon(IconName::Trash)
            .danger()
            .on_click(perform(model, delete)),
    )
}

/// Asks for the name and the message of a new tag for the commit `target`.
pub fn create(model: &Entity<RepositoryModel>, target: &str, window: &mut Window, cx: &mut App) {
    let snapshot = model.read(cx).snapshot().cloned();
    let target = target.to_owned();
    let form = cx.new(|cx| CreateTag {
        snapshot,
        name: cx.new(|cx| InputState::new(window, cx).placeholder("v1.0")),
        target: cx.new(|cx| InputState::new(window, cx).default_value(target)),
        message: cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(MESSAGE_ROWS.0, MESSAGE_ROWS.1)
                .placeholder("Optional")
        }),
    });
    let style = Style::new("New tag", "Create tag");
    open_form(style, form, model, window, cx);
}

struct CreateTag {
    snapshot: Option<Arc<Snapshot>>,
    name: Entity<InputState>,
    target: Entity<InputState>,
    message: Entity<TextareaState>,
}

impl Focusable for CreateTag {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl Form for CreateTag {
    fn operation(&self, cx: &App) -> Result<Operation, SharedString> {
        let name = self.name.read(cx).value().trim().to_owned();
        check_name(&name)?;
        let exists = self.snapshot.as_ref().is_some_and(|snapshot| {
            let mut tags = snapshot.refs.tags.iter();
            tags.any(|tag| tag.name == name)
        });
        if exists {
            return Err(format!("The tag {name} exists already").into());
        }
        Ok(Operation::CreateTag {
            name,
            target: read_revision(self.snapshot.as_ref(), &self.target.read(cx).value())?,
            message: self.message.read(cx).value().trim().to_owned(),
        })
    }
}

impl Render for CreateTag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_4()
            .child(field("Name", Input::new(&self.name).aria_label("Name")))
            .child(field(
                "Commit",
                Input::new(&self.target).aria_label("Commit"),
            ))
            .child(
                v_flex()
                    .gap_1p5()
                    .child(field(
                        "Message",
                        held_keys::long_text(Textarea::new(&self.message).aria_label("Message")),
                    ))
                    .child(hint(
                        "A tag with a message also records its author and its date.",
                        cx,
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use nenrin_git::testing::TestRepository;

    use super::*;
    use crate::ui::dialogs::testing::TestWindow;

    /// The first tag in the sidebar of a repository with one branch and one
    /// remote without branches. The section starts closed.
    const TAG_ROW: usize = 5;

    #[gpui_kit::test]
    fn a_tag_can_have_a_message(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        test.commit("Second");
        let mut window = TestWindow::new(test.repository(), cx);

        window.open(|model, window, cx| create(model, "HEAD", window, cx));
        assert!(!window.is_enabled("Create tag"));
        window.write("v1.0");
        window.press("enter");
        assert_eq!(test.git(&["cat-file", "-t", "v1.0"]).trim(), "commit");
        assert!(!window.has("Create tag"));

        window.open(|model, window, cx| create(model, "HEAD", window, cx));
        window.write("v1.0");
        assert!(!window.is_enabled("Create tag"), "the tag exists");
        window.write("v0.9");
        window.write_to("Commit", "HEAD~1");
        window.write_to("Message", "The first version");
        window.click("Create tag");
        assert_eq!(test.git(&["cat-file", "-t", "v0.9"]).trim(), "tag");
        assert_eq!(test.tip("v0.9"), test.tip("HEAD~1"));
        let message = test.git(&["tag", "--list", "--format=%(contents)", "v0.9"]);
        assert_eq!(message.trim(), "The first version");
    }

    #[gpui_kit::test]
    fn the_menu_pushes_and_deletes_a_tag(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        test.git(&["tag", "v1.0"]);
        let origin = test.add_origin();
        let mut window = TestWindow::new(test.repository(), cx);
        window.click_id(("row", TAG_ROW - 1));

        assert_eq!(
            window.open_menu(TAG_ROW),
            [
                "Switch to this tag",
                "New branch here…",
                "Push to origin",
                "Copy name",
                "Delete",
            ]
        );
        window.click("Push to origin");
        assert_eq!(test.git_in(&origin, &["tag"]).trim(), "v1.0");
        window.select(TAG_ROW, "Copy name");
        let copied = window.cx.read_from_clipboard();
        assert_eq!(copied.unwrap().text().unwrap(), "v1.0");
        window.select(TAG_ROW, "New branch here…");
        window.write("v1.0");
        window.click("Create branch");
        assert_eq!(window.snapshot().status.head.branch(), Some("v1.0"));
    }

    #[gpui_kit::test]
    fn a_branch_with_the_same_name_does_not_replace_a_tag(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        let first = test.commit("Start");
        let second = test.commit("Second");
        test.git(&["tag", "main", "HEAD~1"]);
        test.add_origin();
        let mut window = TestWindow::new(test.repository(), cx);
        window.click_id(("row", TAG_ROW - 1));

        window.select(TAG_ROW, "New branch here…");
        window.write("from-tag");
        window.click("Switch to the new branch");
        window.click("Create branch");
        assert_eq!(test.tip("refs/heads/from-tag"), first);
        window.open(|model, window, cx| create(model, "HEAD", window, cx));
        window.write("v1.0");
        window.write_to("Commit", "main");
        window.click("Create tag");
        assert_eq!(test.tip("v1.0"), second);
        // The new branch and the new tag are above the first tag.
        window.select(TAG_ROW + 2, "Switch to this tag");
        assert_eq!(test.tip("HEAD"), first);
        assert_eq!(window.snapshot().status.head.branch(), None);
    }

    #[gpui_kit::test]
    fn a_deleted_tag_can_return(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        test.git(&["tag", "v1.0"]);
        test.add_origin();
        let mut window = TestWindow::new(test.repository(), cx);
        window.click_id(("row", TAG_ROW - 1));
        window.select(TAG_ROW, "Delete");
        assert_eq!(test.git(&["tag"]), "");
        window.press("cmd-z");
        assert_eq!(test.git(&["tag"]).trim(), "v1.0");
    }
}
