//! The state above the page while an operation waits for the user.

use gpui_kit::{
    Context, IntoElement, ParentElement as _, Styled as _, Window,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use nenrin_git::{InProgress, Operation};

use super::ChangesPage;
use crate::{
    assets::IconName,
    format,
    model::{Request, Snapshot},
    ui::{
        dialogs::{self, Style},
        elements::{banner, caption},
    },
};

impl ChangesPage {
    pub(super) fn render_banner(
        &self,
        snapshot: &Snapshot,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let in_progress = snapshot.status.in_progress.clone()?;
        let step = snapshot.status.step;
        let title = self.versions.as_ref().and_then(|versions| versions.title());
        let conflicts = snapshot.conflicts();
        let is_search = in_progress == InProgress::Bisect;
        let can_skip = matches!(
            in_progress,
            InProgress::Rebase { .. } | InProgress::CherryPick
        );
        let is_running = self.model.read(cx).is_performing(|request| {
            matches!(
                request,
                Request::Perform(
                    Operation::Continue { .. } | Operation::Skip { .. } | Operation::Abort { .. }
                )
            )
        });
        let icon = if conflicts > 0 {
            IconName::GitMergeConflict
        } else {
            IconName::GitMerge
        };
        let explanation = if conflicts > 0 {
            format!(
                "Resolve the conflicts in {} to continue.",
                format::count(conflicts, "file")
            )
        } else if is_search {
            "Use git bisect in a terminal to continue.".to_owned()
        } else {
            "All conflicts are resolved.".to_owned()
        };
        let buttons = h_flex()
            .flex_none()
            .gap_2()
            .child(
                Button::new("abort")
                    .outline()
                    .small()
                    .label(if is_search { "End the search" } else { "Abort" })
                    .disabled(is_running)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let operation = Operation::Abort { step };
                        if is_search {
                            this.perform(operation, cx);
                        } else {
                            this.confirm_abort(operation, window, cx);
                        }
                    })),
            )
            .when(can_skip, |this| {
                this.child(
                    Button::new("skip")
                        .outline()
                        .small()
                        .label("Skip")
                        .tooltip("Leave out this commit")
                        .disabled(is_running)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.confirm_skip(Operation::Skip { step }, window, cx);
                        })),
                )
            })
            .when(!is_search, |this| {
                this.child(
                    Button::new("continue")
                        .primary()
                        .small()
                        .label("Continue")
                        .disabled(is_running || conflicts > 0)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.perform(Operation::Continue { step }, cx);
                        })),
                )
            });
        let content = h_flex()
            .flex_1()
            .min_w_0()
            .gap_6()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().children(title))
                    .child(caption(explanation, cx).truncate()),
            )
            .child(buttons);
        let color = if conflicts > 0 {
            cx.theme().red
        } else {
            cx.theme().yellow
        };
        Some(banner(icon, color, content, cx))
    }

    /// Asks before the abort, because no undo can restore the resolved conflicts.
    fn confirm_abort(&self, abort: Operation, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm(
            Style::new("Abort the operation?", "Abort"),
            "Git restores the state before the operation. The conflicts that you resolved are \
             lost.",
            abort,
            window,
            cx,
        );
    }

    /// Asks before Git leaves out a commit, for the same reason.
    fn confirm_skip(&self, skip: Operation, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm(
            Style::new("Skip this commit?", "Skip"),
            "Git leaves out the changes of this commit. The conflicts that you resolved for it \
             are lost.",
            skip,
            window,
            cx,
        );
    }

    fn confirm(
        &self,
        style: Style,
        effect: &str,
        operation: Operation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = self
            .versions
            .as_ref()
            .and_then(|versions| versions.title())
            .unwrap_or_default();
        dialogs::confirm(
            style.dangerous(),
            format!("{title}. {effect}"),
            operation,
            &self.model,
            window,
            cx,
        );
    }
}
