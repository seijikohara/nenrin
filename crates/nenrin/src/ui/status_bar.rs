//! The bar with the latest Git command and the running operations.

use gpui_kit::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    component::{
        ActiveTheme as _, Sizable as _, h_flex, progress::Progress, spinner::Spinner,
        status_bar::StatusBar, tooltip::Tooltip,
    },
    div, text,
};

use super::{
    Shell,
    elements::{button_code, copy, icon_button, one_line, quiet_icon},
};
use crate::{
    assets::IconName,
    model::{Destination, Page, RepositoryModel},
    theme::STATUS_BAR_HEIGHT,
};

/// The hint for a repository whose changes macOS does not report.
const NO_WATCHER: &str = "No automatic refresh. Press ⌘R to refresh.";

impl Shell {
    pub(super) fn render_status_bar(
        &self,
        model: &Entity<RepositoryModel>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        StatusBar::new()
            .h(STATUS_BAR_HEIGHT)
            .flex_none()
            .bg(cx.theme().sidebar)
            .left(self.render_commands(model, cx))
            .right(self.render_activities(model, cx))
    }

    /// Shows the commands of the latest operation. A user can repeat them in a
    /// terminal or in a script.
    fn render_commands(
        &self,
        model: &Entity<RepositoryModel>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let latest = model.read(cx).latest();
        let line = h_flex()
            .min_w_0()
            .gap_1p5()
            .px_1()
            .child(quiet_icon(IconName::SquareTerminal, cx));
        let Some(latest) = latest else {
            return line
                .child(text!("The Git command of each operation appears here"))
                .into_any_element();
        };
        let commands = latest.commands;
        let Some(first) = commands.first() else {
            return line.child(text!(latest.title)).into_any_element();
        };
        let text = match commands.len() {
            1 => first.clone(),
            count => format!("{first} (+{} more)", count - 1),
        };
        let all = commands.join("\n");
        let whole = all.clone();
        let model = model.clone();
        line.child(
            div()
                .id("commands")
                .role(Role::Button)
                .aria_label(text.clone())
                .min_w_0()
                .cursor_pointer()
                .hover(|this| this.text_color(cx.theme().foreground))
                .child(button_code(text, cx).truncate())
                .tooltip(move |window, cx| Tooltip::new(whole.clone()).build(window, cx))
                .on_click(move |_, _, cx| {
                    model.update(cx, |model, cx| {
                        model.show(Destination::Page(Page::Undo), cx);
                    });
                }),
        )
        .child(
            icon_button("copy-commands", IconName::Copy, "Copy the command")
                .xsmall()
                .on_click(move |_, window, cx| copy(all.clone(), "the command", window, cx)),
        )
        .into_any_element()
    }

    /// Shows the operations that run now, with a button that stops them.
    fn render_activities(
        &self,
        model: &Entity<RepositoryModel>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = model.read(cx);
        let activities = state.activities().iter();
        let hint = (!state.follows_files()).then(|| {
            h_flex()
                .id("no-watcher")
                .test_support()
                .role(Role::Status)
                .aria_label(NO_WATCHER)
                .gap_1p5()
                .child(quiet_icon(IconName::TriangleAlert, cx))
                .child(NO_WATCHER)
        });
        h_flex()
            .flex_none()
            .gap_3()
            .children(hint)
            .children(activities.map(|activity| {
                let id = activity.id();
                let progress = activity.progress.as_ref();
                let phase = progress.map(|progress| progress.phase.clone());
                let percent = progress.and_then(|progress| progress.percent);
                let title = if activity.is_canceled() {
                    "Stopping…".to_owned()
                } else {
                    phase.unwrap_or_else(|| activity.request.title())
                };
                let cancel = cx.listener({
                    let model = model.clone();
                    move |_, _, _, cx| {
                        model.read(cx).cancel(id);
                        cx.notify();
                    }
                });
                h_flex()
                    .gap_1p5()
                    .child(Spinner::new().xsmall())
                    .child(one_line(("title", id), title).max_w_64())
                    .children(percent.map(|percent| {
                        Progress::new(("progress", id))
                            .w_20()
                            .value(f32::from(percent))
                    }))
                    .child(
                        icon_button(("cancel", id), IconName::X, "Stop the operation")
                            .xsmall()
                            .on_click(cancel),
                    )
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use gpui_kit::TestAppContext;
    use nenrin_git::testing::TestRepository;

    use super::*;
    use crate::ui::dialogs::testing::TestWindow;

    #[gpui_kit::test]
    fn the_bar_tells_that_the_window_does_not_follow_the_files(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        let mut window = TestWindow::new(test.repository(), cx);
        assert!(!window.has(NO_WATCHER));

        // macOS cannot watch a missing folder.
        let mut window = TestWindow::empty(cx);
        let (root, moved) = (test.repository().root(), test.beside("moved"));
        fs::rename(root, &moved).unwrap();
        let (shell, repository) = (window.shell.clone(), test.repository().clone());
        window.update(|window, cx| {
            shell.update(cx, |shell, cx| shell.install(repository, window, cx));
        });
        fs::rename(&moved, root).unwrap();
        assert!(window.has(NO_WATCHER));
        window.press("cmd-r");
        let model = window.model();
        assert!(model.read_with(&window.cx, |model, _| model.snapshot().is_some()));
        assert!(window.has(NO_WATCHER), "a refresh starts no watcher");
    }
}
