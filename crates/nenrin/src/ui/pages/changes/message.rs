//! The field for the message of the next commit.

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Window,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex,
        input::{InputEvent, Textarea, TextareaState},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    relative, text,
};
use nenrin_git::{Change, CommitDetails, Error, Head, InProgress, Oid, Operation, Status};

use crate::{
    actions::{Commit, WINDOW_CONTEXT},
    assets::IconName,
    drafts::{AmendedMessage, Draft},
    model::{Report, RepositoryEvent, RepositoryModel, Request, Snapshot},
    theme::{BODY, CAPTION},
    ui::{
        elements::{code, copy, icon_button, one_line_caption},
        notices,
    },
};

use super::rows::{Section, paths, rows};

/// Longer first lines do not fit into the lists of most Git clients.
const SUBJECT_LENGTH: usize = 72;
/// The smallest and the largest number of visible lines.
const LINES: (usize, usize) = (3, 8);
const IDENTITY_COMMANDS: &str = "git config --global user.name \"Your Name\"\n\
                                 git config --global user.email \"you@example.com\"";

/// The message, the options, and the button of the next commit.
pub struct CommitForm {
    model: Entity<RepositoryModel>,
    message: Entity<TextareaState>,
    /// Whether the user changed the text after the app had set it.
    is_edited: bool,
    /// `None` means that the next commit is a new one.
    amend: Option<Amend>,
    /// The latest text that the user wrote for an existing commit. It returns if the
    /// user amends the same commit again.
    amended: Option<AmendedMessage>,
    /// The message of the running commit.
    sent: Option<String>,
    _subscriptions: [Subscription; 3],
}

/// The change of the latest commit.
struct Amend {
    /// The commit that the user selected. Another commit must not get its message.
    id: Oid,
    /// The text for the next new commit.
    draft: SharedString,
    /// The message of the commit. `None` means that Git still reads it.
    original: Option<SharedString>,
}

/// What the button does.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Plan {
    /// Commits the staged changes.
    Commit,
    /// Stages all changes before the commit.
    StageAndCommit,
    /// Replaces the latest commit.
    Amend,
    /// The user must do something else first. An empty text needs no explanation.
    Blocked(&'static str),
}

impl Focusable for CommitForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.message.focus_handle(cx)
    }
}

impl CommitForm {
    pub fn new(
        model: Entity<RepositoryModel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let message = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(LINES.0, LINES.1)
                .placeholder("Describe the change")
        });
        let subscriptions = [
            // The field reports only the changes of the user.
            cx.subscribe(&message, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.is_edited = true;
                    cx.notify();
                }
            }),
            cx.observe_in(&model, window, |this, _, window, cx| {
                this.check_amend(window, cx);
                cx.notify();
            }),
            cx.subscribe_in(&model, window, |this, _, event, window, cx| {
                if let RepositoryEvent::Performed(report) = event {
                    this.finish(report, window, cx);
                }
            }),
        ];
        Self {
            model,
            message,
            is_edited: false,
            amend: None,
            amended: None,
            sent: None,
            _subscriptions: subscriptions,
        }
    }

    /// Creates the commit, or moves the focus to the missing message.
    pub fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snapshot) = self.model.read(cx).snapshot().cloned() else {
            return;
        };
        let plan = self.plan(&snapshot);
        let message = self.message.read(cx).value().trim().to_owned();
        if message.is_empty() {
            self.focus_handle(cx).focus(window, cx);
        }
        if message.is_empty() || self.is_committing(cx) || matches!(plan, Plan::Blocked(_)) {
            return;
        }
        self.sent = Some(message.clone());
        let amends = plan == Plan::Amend;
        let commit = Operation::Commit {
            message,
            amends,
            head: snapshot.status.head.clone(),
        };
        self.model.update(cx, |model, cx| {
            if plan == Plan::StageAndCommit {
                let rows = rows(&snapshot.status.changes, "");
                let files = rows.iter().filter_map(|row| row.file());
                let paths = paths(files, Section::Unstaged);
                model.perform_all([Operation::Stage { paths }, commit], cx);
            } else {
                model.perform(commit, cx);
            }
        });
        cx.notify();
    }

    /// Clears the field after a successful commit. The message of a failed commit
    /// stays, so the user can try again.
    fn finish(&mut self, report: &Report, window: &mut Window, cx: &mut Context<Self>) {
        let Request::Perform(Operation::Commit { message, .. }) = &report.request else {
            return;
        };
        if self.sent.take_if(|sent| sent == message).is_none() || report.result.is_err() {
            return;
        }
        let draft = match self.amend.take() {
            Some(amend) => {
                self.amended.take_if(|text| text.id == amend.id);
                amend.draft
            }
            None => SharedString::default(),
        };
        // The user can write the next message while a hook of Git runs.
        if self.message.read(cx).value().trim() == message {
            self.set_message(draft, window, cx);
        }
        cx.notify();
    }

    /// Returns the texts that no commit contains yet.
    pub fn draft(&self, cx: &App) -> Draft {
        let text = || self.message.read(cx).value();
        let message = self.amend.as_ref().map(|amend| amend.draft.clone());
        Draft {
            message: message.unwrap_or_else(text).to_string(),
            amended: self.amended_message(cx),
            ..Draft::default()
        }
    }

    /// Returns the latest text that the user wrote for an existing commit.
    fn amended_message(&self, cx: &App) -> Option<AmendedMessage> {
        let Some(amend) = &self.amend else {
            return self.amended.clone();
        };
        let text = self.message.read(cx).value();
        // Until Git returns the message, the field still shows the draft.
        let shown = amend.original.as_ref().unwrap_or(&amend.draft);
        if text != *shown && !text.trim().is_empty() {
            return Some(AmendedMessage {
                id: amend.id,
                message: text.to_string(),
            });
        }
        let previous = self.amended.as_ref();
        previous
            .filter(|previous| previous.id != amend.id || amend.original.is_none())
            .cloned()
    }

    /// Shows the texts that the user wrote before the window showed another
    /// repository.
    pub fn restore(&mut self, draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_committing(cx) {
            self.sent = Some(draft.message.trim().to_owned());
        }
        self.amended = draft.amended;
        self.set_message(draft.message, window, cx);
    }

    /// Returns to the draft if the commit is not the latest one any more. The next
    /// commit would otherwise replace another commit.
    fn check_amend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(amend) = &self.amend else { return };
        let snapshot = self.model.read(cx).snapshot();
        let latest = snapshot.and_then(|snapshot| snapshot.status.head.commit());
        // The amended commit itself also changes the position.
        if latest != Some(amend.id) && !self.is_committing(cx) {
            self.set_amends(false, window, cx);
        }
    }

    /// Returns whether the user changed the text after the app had set it. An undo of
    /// all changes also counts as a change.
    pub fn is_edited(&self) -> bool {
        self.is_edited
    }

    /// Returns the text in the field.
    #[cfg(test)]
    pub fn text(&self, cx: &App) -> SharedString {
        self.message.read(cx).value()
    }

    fn set_message(
        &mut self,
        text: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = text.into();
        self.message
            .update(cx, |message, cx| message.set_value(text, window, cx));
        self.is_edited = false;
    }

    /// Shows the message of the latest commit, or returns to the draft.
    fn set_amends(&mut self, amends: bool, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if !amends {
            self.amended = self.amended_message(cx);
            if let Some(amend) = self.amend.take() {
                self.set_message(amend.draft, window, cx);
            }
            return;
        }
        let model = self.model.read(cx);
        let id = model
            .snapshot()
            .and_then(|snapshot| snapshot.status.head.commit());
        let Some(id) = id else { return };
        self.amend = Some(Amend {
            id,
            draft: self.message.read(cx).value(),
            original: None,
        });
        let reading = cx.background_spawn({
            let repository = model.repository().clone();
            async move { repository.details(id) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = reading.await;
            // The window can be closed.
            let _ = this.update_in(cx, |this, window, cx| {
                this.install_latest_message(id, result, window, cx);
            });
        })
        .detach();
    }

    /// Shows the message of the commit `id`, or the text that the user wrote for this
    /// commit before.
    fn install_latest_message(
        &mut self,
        id: Oid,
        result: Result<CommitDetails, Error>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The user can clear the option or write a text in the meantime.
        let Some(amend) = self.amend.as_mut().filter(|amend| amend.id == id) else {
            return;
        };
        let is_unchanged = self.message.read(cx).value() == amend.draft;
        match result {
            Ok(details) => {
                let text = [details.commit.subject, details.body].join("\n\n");
                let original = SharedString::from(text.trim_end().to_owned());
                amend.original = Some(original.clone());
                if is_unchanged {
                    let written = self.amended.as_ref().filter(|text| text.id == id);
                    let text = written.map_or(original, |text| text.message.clone().into());
                    self.set_message(text, window, cx);
                }
            }
            Err(error) if is_unchanged => {
                self.amend = None;
                notices::show_error("Nenrin cannot read the latest message", &error, window, cx);
            }
            Err(error) => log::warn!("the message of the commit {id} is not readable: {error}"),
        }
        cx.notify();
    }

    fn is_committing(&self, cx: &App) -> bool {
        self.model
            .read(cx)
            .is_performing(|request| matches!(request, Request::Perform(Operation::Commit { .. })))
    }

    fn plan(&self, snapshot: &Snapshot) -> Plan {
        let status = &snapshot.status;
        if snapshot.identity.is_none() {
            return Plan::Blocked("");
        }
        if snapshot.conflicts() > 0 {
            return Plan::Blocked("Resolve the conflicts before you commit.");
        }
        if self.amend.is_some() {
            return Plan::Amend;
        }
        // Every drawing calls this function, so it does not build the rows.
        let has = |is_part: fn(&Change) -> bool| status.changes.iter().any(is_part);
        // A merge needs a commit, even if it changes no file.
        if has(|change| change.staged.is_some()) || status.in_progress == Some(InProgress::Merge) {
            Plan::Commit
        } else if has(|change| change.unstaged.is_some()) {
            Plan::StageAndCommit
        } else {
            Plan::Blocked("")
        }
    }

    fn render_button(
        &self,
        snapshot: &Snapshot,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let plan = self.plan(snapshot);
        let label = button_label(&plan, &snapshot.status);
        let has_message = !self.message.read(cx).value().trim().is_empty();
        Button::new("commit")
            .primary()
            .small()
            .w_full()
            .loading(self.is_committing(cx))
            .disabled(!has_message || matches!(plan, Plan::Blocked(_)))
            .tooltip_with_action(label.clone(), &Commit, Some(WINDOW_CONTEXT))
            .child(div().min_w_0().truncate().child(label))
            .on_click(cx.listener(|this, _, window, cx| this.commit(window, cx)))
    }

    /// Explains the state below the field.
    fn render_notes(&self, snapshot: &Snapshot, cx: &App) -> Vec<AnyElement> {
        let theme = cx.theme();
        let mut notes = Vec::new();
        let length = subject_length(&self.message.read(cx).value());
        if length > SUBJECT_LENGTH {
            notes.push((
                format!(
                    "The first line has {length} characters. Most lists show only {SUBJECT_LENGTH}."
                ),
                theme.yellow,
            ));
        }
        if let Plan::Blocked(reason) = self.plan(snapshot)
            && !reason.is_empty()
        {
            notes.push((reason.to_owned(), theme.red));
        }
        if let Some(upstream) = &snapshot.status.upstream
            && self.amend.is_some()
            && !upstream.is_gone
            && upstream.ahead == 0
        {
            notes.push((
                format!(
                    "{} already has this commit. The next push must replace it.",
                    upstream.name
                ),
                theme.yellow,
            ));
        }
        let notes = notes.into_iter().enumerate().map(|(index, (text, color))| {
            div()
                .text_size(CAPTION)
                .line_height(relative(1.4))
                .text_color(color)
                .child(text!(id = ("note", index), text))
                .into_any_element()
        });
        notes.collect()
    }
}

impl Render for CommitForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.model.read(cx).snapshot().cloned();
        let theme = cx.theme();
        let form = v_flex()
            .id("commit-form")
            .flex_none()
            .gap_2()
            .px_2()
            .py_3()
            .border_t_1()
            .border_color(theme.border)
            // The focus stays in the field if the message is missing.
            .on_action(cx.listener(|this, _: &Commit, window, cx| this.commit(window, cx)))
            .child(
                Textarea::new(&self.message)
                    .small()
                    .text_size(BODY)
                    .aria_label("Commit message"),
            );
        let Some(snapshot) = snapshot else {
            return form;
        };
        let author = match &snapshot.identity {
            Some(person) => {
                one_line_caption("author", format!("{} <{}>", person.name, person.email), cx)
                    .flex_1()
            }
            None => div().id("author").flex_1(),
        };
        let can_amend = snapshot.status.head.commit().is_some()
            && snapshot.conflicts() == 0
            && snapshot.status.in_progress != Some(InProgress::Merge);
        form.children(self.render_notes(&snapshot, cx))
            .when(snapshot.identity.is_none(), |this| {
                this.child(missing_identity(cx))
            })
            .child(
                h_flex().gap_2().child(author).child(
                    Checkbox::new("amend")
                        .small()
                        .label("Amend")
                        .tooltip("Change the latest commit")
                        .checked(self.amend.is_some())
                        .disabled(!can_amend || self.is_committing(cx))
                        .on_change(cx.listener(|this, amends, window, cx| {
                            this.set_amends(*amends, window, cx);
                        })),
                ),
            )
            .child(self.render_button(&snapshot, cx))
    }
}

/// Shows how the user tells Git the name for new commits.
fn missing_identity(cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    v_flex()
        .gap_1p5()
        .text_size(CAPTION)
        .child(text!(
            "Git needs your name for commits. Run these commands in a terminal."
        ))
        .child(
            h_flex()
                .items_start()
                .gap_1()
                .p_2()
                .rounded(theme.radius)
                .bg(theme.muted)
                .child(code(IDENTITY_COMMANDS, cx).flex_1().min_w_0())
                .child(
                    icon_button("copy-identity", IconName::Copy, "Copy the commands").on_click(
                        |_, window, cx| {
                            copy(IDENTITY_COMMANDS, "the commands", window, cx);
                        },
                    ),
                ),
        )
}

fn button_label(plan: &Plan, status: &Status) -> String {
    match (plan, &status.head) {
        (Plan::Amend, _) => "Amend the latest commit".to_owned(),
        (Plan::StageAndCommit, _) => "Stage all and commit".to_owned(),
        (Plan::Commit | Plan::Blocked(_), Head::Branch { name, .. }) => format!("Commit to {name}"),
        // A rebase returns to the branch after the last step.
        (Plan::Commit | Plan::Blocked(_), Head::Detached(_)) if status.in_progress.is_some() => {
            "Commit".to_owned()
        }
        (Plan::Commit | Plan::Blocked(_), Head::Detached(_)) => {
            "Commit without a branch".to_owned()
        }
    }
}

/// Returns the number of characters in the first line.
fn subject_length(message: &str) -> usize {
    message
        .trim_start()
        .lines()
        .next()
        .map_or(0, |line| line.trim_end().chars().count())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_line_has_a_limit() {
        assert_eq!(subject_length(""), 0);
        assert_eq!(subject_length("\n Fix é  \n\nA much longer line"), 5);
    }

    #[test]
    fn the_button_names_the_destination() {
        let status = |head| Status {
            head,
            upstream: None,
            changes: Vec::new(),
            in_progress: None,
            step: None,
        };
        let branch = status(Head::Branch {
            name: "main".to_owned(),
            tip: None,
        });
        let detached = status(Head::Detached("a".repeat(40).parse().unwrap()));
        let rebase = Status {
            in_progress: Some(InProgress::CherryPick),
            ..status(detached.head.clone())
        };
        for (plan, status, label) in [
            (Plan::Commit, &branch, "Commit to main"),
            (Plan::Commit, &detached, "Commit without a branch"),
            (Plan::Commit, &rebase, "Commit"),
            (Plan::StageAndCommit, &branch, "Stage all and commit"),
            (Plan::Amend, &branch, "Amend the latest commit"),
        ] {
            assert_eq!(button_label(&plan, status), label);
        }
    }
}
