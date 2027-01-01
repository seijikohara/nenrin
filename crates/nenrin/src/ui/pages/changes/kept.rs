//! The edited texts whose conflicts ended without them.
//!
//! Another app can resolve a conflict while the user writes a text for it. A skipped
//! commit also ends its conflicts. The page keeps each text until the user discards it.

use std::path::{Path, PathBuf};

use super::{ChangesPage, DraftChanged};
use crate::{
    assets::IconName,
    drafts::{self, ConflictId, EditedResult, KeptText},
    format,
    model::{Report, Request, Snapshot},
    ui::{
        dialogs::{self, Style},
        elements::{banner, button_caption, button_line, copy},
    },
};
use gpui_kit::{
    App, Context, IntoElement, ParentElement as _, Styled as _, Window,
    component::{ActiveTheme as _, Sizable as _, button::Button, h_flex},
    div,
};

/// Returns whether the file has no conflict or another one. `conflict` is `None` if the
/// app does not know the conflict of a text.
fn has_ended(path: &Path, conflict: Option<&ConflictId>, snapshot: &Snapshot) -> bool {
    let mut changes = snapshot.status.changes.iter();
    if !changes.any(|change| change.conflict.is_some() && change.path == path) {
        return true;
    }
    // A missing entry means that the conflict ended during the reading. The next reading
    // has the answer.
    let current = snapshot.conflict_ids.get(path);
    current.is_some_and(|current| Some(current) != conflict)
}

/// Returns whether the request is an abort that discards the texts.
fn is_abort(request: &Request) -> bool {
    matches!(request, Request::Perform(operation) if drafts::discards_results(operation))
}

impl ChangesPage {
    /// Drops the choices for conflicts that ended, and keeps their texts for the user.
    pub(super) fn keep_texts_without_conflict(&mut self, cx: &mut Context<Self>) {
        // The user knows that an abort discards the texts.
        if self.is_aborting(cx) {
            return;
        }
        let Some(snapshot) = self.snapshot(cx) else {
            return;
        };
        let mut ended = Vec::new();
        self.conflicts.retain(|path, (view, _)| {
            let view = view.read(cx);
            let has_ended = has_ended(path, Some(view.conflict()), &snapshot);
            if has_ended {
                ended.push((path.clone(), view.result(cx)));
            }
            !has_ended
        });
        self.results.retain(|path, result| {
            let has_ended = has_ended(path, result.conflict.as_ref(), &snapshot);
            if has_ended {
                ended.push((path.clone(), Some(result.clone())));
            }
            !has_ended
        });
        ended.sort_by(|(first, _), (second, _)| first.cmp(second));
        let mut has_text = false;
        for (path, result) in ended {
            if let Some(EditedResult { text, .. }) = result {
                self.kept.push(KeptText { path, text });
                has_text = true;
            }
        }
        if has_text {
            cx.emit(DraftChanged);
            cx.notify();
        }
    }

    fn is_aborting(&self, cx: &App) -> bool {
        self.model.read(cx).is_performing(is_abort)
    }

    /// Discards the texts for the conflicts that an abort ended. The user agreed.
    pub(super) fn finish_abort(&mut self, report: &Report, cx: &mut Context<Self>) {
        if !is_abort(&report.request) {
            return;
        }
        if report.result.is_ok() {
            self.conflicts.clear();
            self.results.clear();
            cx.emit(DraftChanged);
        } else {
            self.keep_texts_without_conflict(cx);
        }
    }

    /// Returns the files with a text that an abort discards, in the order of their paths.
    pub(super) fn unsaved_results(&self, cx: &App) -> Vec<PathBuf> {
        self.draft(cx).results.into_keys().collect()
    }

    /// Shows the first text. The other ones follow after the user discards it.
    pub(super) fn render_kept_text(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let kept = self.kept.first()?;
        let title = format!("Nenrin kept your text for {}.", kept.path.display());
        let explanation = match self.kept.len() - 1 {
            0 => "The conflict ended without the text.".to_owned(),
            1 => "The conflict ended without the text. 1 more text follows.".to_owned(),
            more => format!(
                "The conflict ended without the text. {} follow.",
                format::count(more, "more text")
            ),
        };
        let label = format!("{title} {explanation}");
        let (text, target) = (kept.text.clone(), kept.clone());
        let buttons = h_flex()
            .flex_none()
            .gap_2()
            .child(
                Button::new("copy-kept-text")
                    .outline()
                    .small()
                    .label("Copy the text")
                    .on_click(move |_, window, cx| copy(text.clone(), "the text", window, cx)),
            )
            .child(
                Button::new("discard-kept-text")
                    .outline()
                    .small()
                    .label("Discard")
                    .on_click(cx.listener(move |_, _, window, cx| {
                        confirm_discard(target.clone(), window, cx);
                    })),
            );
        let content = h_flex()
            .flex_1()
            .min_w_0()
            .gap_6()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(button_line("title", title))
                    .child(button_caption(explanation, cx)),
            )
            .child(buttons);
        let color = cx.theme().yellow;
        Some(banner(
            "kept-text",
            IconName::CircleAlert,
            color,
            label.into(),
            content,
            cx,
        ))
    }
}

/// Asks before the app forgets a text, because no undo can restore it.
fn confirm_discard(target: KeptText, window: &mut Window, cx: &mut Context<ChangesPage>) {
    let explanation = format!(
        "Nenrin removes your text for {}. Nenrin cannot undo this.",
        target.path.display()
    );
    let page = cx.weak_entity();
    let discard = move |_, cx: &mut App| {
        // The window can show another repository.
        let _ = page.update(cx, |page, cx| {
            // The list can be different after the question.
            if let Some(position) = page.kept.iter().position(|kept| *kept == target) {
                page.kept.remove(position);
                cx.emit(DraftChanged);
                cx.notify();
            }
        });
    };
    let style = Style::new("Discard your text?", "Discard text").dangerous();
    dialogs::confirm_all(style, explanation, Vec::new(), discard, window, cx);
}
