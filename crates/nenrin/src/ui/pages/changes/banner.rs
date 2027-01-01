//! The state above the page while an operation waits for the user.

use std::path::PathBuf;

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

use super::{
    ChangesPage,
    stop::{Progress, Stop},
};
use crate::{
    assets::IconName,
    format,
    model::{Request, Snapshot},
    ui::{
        dialogs::{self, Style},
        elements::{banner, button_caption, button_line},
    },
};

impl ChangesPage {
    /// Returns the reason for a stop without a conflict. `None` means that the page still
    /// reads it, or that the operation has no such stop.
    fn stop(&self, snapshot: &Snapshot) -> Option<Stop> {
        self.progress(snapshot)?.stop
    }

    /// Returns the state of the operation if it belongs to the step in the snapshot.
    fn progress(&self, snapshot: &Snapshot) -> Option<&Progress> {
        let progress = self.progress.as_ref();
        progress.filter(|progress| progress.step == snapshot.status.step)
    }

    /// Describes the state of an operation, and what the user can do.
    pub(super) fn explanation(&self, snapshot: &Snapshot) -> String {
        let status = &snapshot.status;
        let conflicts = snapshot.conflicts();
        let explanation = if conflicts > 0 {
            format!(
                "Resolve the conflicts in {} to continue.",
                format::count(conflicts, "file")
            )
        } else if status.in_progress == Some(InProgress::Bisect) {
            "Use git bisect in a terminal to continue.".to_owned()
        } else if let Some(stop) = self.stop(snapshot) {
            let reason = self.reason.as_ref();
            let reason = reason.filter(|(step, _)| Some(*step) == status.step);
            stop.explanation(reason.map(|(_, reason)| &**reason))
        } else {
            "All conflicts are resolved.".to_owned()
        };
        if self.progress(snapshot).is_none_or(|it| it.knows_start) {
            return explanation;
        }
        format!(
            "{explanation} You cannot undo the patches, because Nenrin does not know the commit \
             before the first patch."
        )
    }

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
        let is_patch = matches!(in_progress, InProgress::Patches { .. });
        let can_skip = is_patch
            || matches!(
                in_progress,
                InProgress::Rebase { .. } | InProgress::CherryPick
            );
        let stop = self.stop(snapshot);
        let is_blocked = conflicts > 0 || stop.is_some_and(Stop::prevents_continue);
        let needs_changes = is_blocked || stop.is_some_and(Stop::is_refusal);
        let is_running = self.model.read(cx).is_performing(|request| {
            matches!(
                request,
                Request::Perform(
                    Operation::Continue { .. } | Operation::Skip { .. } | Operation::Abort { .. }
                )
            )
        });
        let icon = if needs_changes {
            IconName::GitMergeConflict
        } else {
            IconName::GitMerge
        };
        let explanation = self.explanation(snapshot);
        let label = match &title {
            Some(title) => format!("{title}. {explanation}"),
            None => explanation.clone(),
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
                        .tooltip(if is_patch {
                            "Leave out this patch"
                        } else {
                            "Leave out this commit"
                        })
                        .disabled(is_running)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let part = if is_patch { "patch" } else { "commit" };
                            this.confirm_skip(part, Operation::Skip { step }, window, cx);
                        })),
                )
            })
            .when(!is_search, |this| {
                this.child(
                    Button::new("continue")
                        .primary()
                        .small()
                        .label("Continue")
                        .disabled(is_running || is_blocked)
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
                    .children(title.map(|title| button_line("title", title)))
                    .child(button_caption(explanation, cx)),
            )
            .child(buttons);
        let color = if needs_changes {
            cx.theme().red
        } else {
            cx.theme().yellow
        };
        Some(banner("operation", icon, color, label.into(), content, cx))
    }

    /// Asks before the abort, because no undo can restore the resolved conflicts.
    fn confirm_abort(&self, abort: Operation, window: &mut Window, cx: &mut Context<Self>) {
        let knows_start = self.progress.as_ref().is_none_or(|it| it.knows_start);
        self.confirm(
            Style::new("Abort the operation?", "Abort"),
            &effect_of_abort(&self.unsaved_results(cx), knows_start),
            abort,
            window,
            cx,
        );
    }

    /// Asks before Git leaves out a commit or a patch, for the same reason.
    fn confirm_skip(
        &self,
        part: &str,
        skip: Operation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let effect = format!(
            "Git leaves out the changes of this {part}. The conflicts that you resolved for it \
             are lost."
        );
        self.confirm(
            Style::new(format!("Skip this {part}?"), "Skip"),
            &effect,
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

/// Describes what an abort changes. `unsaved` are the files with an edited text that the
/// user did not save. `knows_start` is `false` if Git can keep some of the patches.
fn effect_of_abort(unsaved: &[PathBuf], knows_start: bool) -> String {
    let result = if knows_start {
        "Git restores the state before the operation."
    } else {
        "The commit before the first patch is unknown, so Git can keep the applied patches."
    };
    let texts = match unsaved {
        [] => String::new(),
        [path] => format!(" Your unsaved text for {} is also lost.", path.display()),
        paths => format!(
            " Your unsaved texts for {} are also lost.",
            format::count(paths.len(), "file")
        ),
    };
    format!("{result} The conflicts that you resolved are lost.{texts}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_abort_names_the_texts_that_it_discards() {
        let end = |paths: &[&str]| {
            let paths: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
            let effect = effect_of_abort(&paths, true);
            effect.split_once("are lost.").unwrap().1.to_owned()
        };
        assert_eq!(end(&[]), "");
        assert_eq!(
            end(&["a.txt"]),
            " Your unsaved text for a.txt is also lost."
        );
        assert_eq!(
            end(&["a.txt", "b.txt"]),
            " Your unsaved texts for 2 files are also lost."
        );
    }

    #[test]
    fn an_abort_can_keep_patches() {
        assert!(effect_of_abort(&[], true).starts_with("Git restores"));
        assert!(effect_of_abort(&[], false).contains("can keep the applied patches"));
    }
}
