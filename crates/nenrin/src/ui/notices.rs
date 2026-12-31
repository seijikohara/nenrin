//! Messages about finished operations.

use std::{io, time::Duration};

use gpui_kit::{
    App, Entity, ParentElement as _, SharedString, Styled as _, Window,
    component::{
        Sizable as _, WindowExt as _,
        button::Button,
        notification::{Notification, NotificationType},
    },
    div, px,
};
use nenrin_git::{Error, JournalEntry, Operation, Outcome};

use super::{dialogs, elements::copy};
use crate::model::{Destination, Page, Report, RepositoryModel, Request};

/// The time that a message with the button Undo stays visible.
const UNDO_TIME: Duration = Duration::from_secs(8);
/// The part of a message of Git that a notification shows.
const MESSAGE_LIMIT: usize = 240;
const DETAILS_WIDTH: f32 = 640.;

/// The identity of the messages. A new message replaces the previous one.
struct OperationNotice;

/// The identity of a message with the button Undo. The button applies to the repository
/// in the window.
struct UndoNotice;

/// Informs the user about a finished request. `repository` is the name of a
/// repository that the window does not show any more. The message then has no button
/// Undo, because the window could not show the result.
pub fn show(
    report: &Report,
    repository: Option<&str>,
    model: &Entity<RepositoryModel>,
    window: &mut Window,
    cx: &mut App,
) {
    let title = match repository {
        Some(name) => format!("{name}: {}", report.request.title()),
        None => report.request.title(),
    };
    let entry = report.entry.as_ref().filter(|_| repository.is_none());
    let undoable = entry.filter(|entry| entry.obstacle.is_none());
    match &report.result {
        Ok(Outcome::Done(message)) => {
            if is_quiet(&report.request) {
                remove(window, cx);
                return;
            }
            let title = match &report.request {
                Request::Undo { .. } => format!("Undone: {message}"),
                Request::Redo { .. } => format!("Repeated: {message}"),
                Request::Perform(_) => title,
            };
            let message = match &report.request {
                Request::Perform(Operation::Fetch | Operation::FetchRemote { .. })
                    if message.trim().is_empty() =>
                {
                    "There are no new commits".to_owned()
                }
                Request::Perform(_) => excerpt(message),
                Request::Undo { .. } | Request::Redo { .. } => String::new(),
            };
            let notice = notice(NotificationType::Success, title, message);
            let notice = match undoable {
                Some(entry) => with_undo(notice, entry.id, model.clone()).timeout(Some(UNDO_TIME)),
                None => notice,
            };
            push(notice, window, cx);
        }
        Ok(Outcome::Interrupted(message)) => {
            push(
                notice(
                    NotificationType::Warning,
                    format!("{title} needs a decision"),
                    excerpt(message),
                ),
                window,
                cx,
            );
            model.update(cx, |model, cx| {
                model.show(Destination::Page(Page::Changes), cx);
            });
        }
        Err(Error::Canceled) => remove(window, cx),
        Err(Error::Stopped(remains)) => {
            let title = format!("{title} stopped");
            let notice = notice(NotificationType::Warning, title, remains.clone());
            // The user has to read where the uncommitted changes are.
            let notice = match undoable {
                Some(entry) => with_undo(notice, entry.id, model.clone()),
                None => notice,
            };
            push(notice.autohide(false), window, cx);
        }
        Err(error) => {
            push(failure(format!("{title} failed"), error), window, cx);
        }
    }
}

/// Informs the user about an error outside an operation.
pub fn show_error(
    title: impl Into<SharedString>,
    error: &Error,
    window: &mut Window,
    cx: &mut App,
) {
    push(failure(title, error), window, cx);
}

/// Explains why the app does not quit: it cannot save the message of the next commit.
/// The user can copy the message, or quit again.
pub fn refuse_to_quit(error: io::Error, window: &mut Window, cx: &mut App) {
    let reason = sentence(&error.to_string());
    let message = format!("{reason}. Copy the message, or quit again to discard it.");
    let notice = notice(
        NotificationType::Error,
        "Nenrin cannot save your message",
        message,
    );
    push(notice.autohide(false), window, cx);
}

/// Informs the user about something that is not an error of Git.
pub fn inform(
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    push(notice(NotificationType::Info, title, message), window, cx);
}

/// Informs the user about an operation that ended together with the app. The button opens
/// a question, because the way back can also replace later changes.
pub fn offer_recovery(
    entry: &JournalEntry,
    model: &Entity<RepositoryModel>,
    window: &mut Window,
    cx: &mut App,
) {
    let notice = notice(
        NotificationType::Warning,
        format!("Nenrin stopped during “{}”", entry.title),
        "You can return to the state before the operation.",
    );
    let (entry, model) = (entry.clone(), model.clone());
    let notice = notice.id::<UndoNotice>().action(move |_, _, cx| {
        let (entry, model) = (entry.clone(), model.clone());
        Button::new("restore")
            .outline()
            .small()
            .label("Restore…")
            .on_click(cx.listener(move |notice, _, window, cx| {
                notice.dismiss(window, cx);
                dialogs::recovery::restore(&entry, &model, window, cx);
            }))
    });
    push(notice.autohide(false), window, cx);
}

/// Removes the message with the button Undo before the window shows another repository.
pub fn forget_undo(window: &mut Window, cx: &mut App) {
    window.remove_notification::<UndoNotice>(cx);
}

fn remove(window: &mut Window, cx: &mut App) {
    window.remove_notification::<OperationNotice>(cx);
    forget_undo(window, cx);
}

/// Shows a message in the place of the previous one.
fn push(notice: Notification, window: &mut Window, cx: &mut App) {
    remove(window, cx);
    window.push_notification(notice, cx);
}

/// Returns whether the page already shows the result of the request.
fn is_quiet(request: &Request) -> bool {
    matches!(
        request,
        Request::Perform(
            Operation::Stage { .. }
                | Operation::Unstage { .. }
                | Operation::ApplyLines {
                    target: nenrin_git::PatchTarget::Stage | nenrin_git::PatchTarget::Unstage,
                    ..
                }
        )
    )
}

fn notice(
    kind: NotificationType,
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
) -> Notification {
    let message = message.into();
    let notice = Notification::new()
        .id::<OperationNotice>()
        .with_type(kind)
        .title(title);
    if message.is_empty() {
        notice
    } else {
        notice.message(message)
    }
}

/// Adds the button Undo to the message about the operation with the number `id`.
fn with_undo(notice: Notification, id: u64, model: Entity<RepositoryModel>) -> Notification {
    notice.id::<UndoNotice>().action(move |_, _, cx| {
        let model = model.clone();
        Button::new("undo-operation")
            .outline()
            .small()
            .label("Undo")
            .on_click(cx.listener(move |notice, _, window, cx| {
                model.update(cx, |model, cx| model.undo(id, cx));
                notice.dismiss(window, cx);
            }))
    })
}

/// Creates a message that stays until the user closes it.
fn failure(title: impl Into<SharedString>, error: &Error) -> Notification {
    let title = title.into();
    let (command, message) = match error {
        Error::Command {
            command, message, ..
        } => (command.clone(), message.clone()),
        other => (String::new(), sentence(&other.to_string())),
    };
    let is_complete = message.len() <= MESSAGE_LIMIT && message.lines().count() <= 3;
    let mut summary = excerpt(&message);
    // The excerpt must not hide where the uncommitted changes are.
    if let Error::Command {
        remains: Some(remains),
        ..
    } = error
    {
        summary = format!("{summary}\n{remains}");
    }
    let notice = notice(NotificationType::Error, title.clone(), summary);
    if is_complete && command.is_empty() {
        return notice.autohide(false);
    }
    notice.action(move |_, _, cx| {
        let (title, command, message) = (title.clone(), command.clone(), message.clone());
        Button::new("details")
            .outline()
            .small()
            .label("Show details")
            .on_click(cx.listener(move |notice, _, window, cx| {
                notice.dismiss(window, cx);
                show_details(title.clone(), &command, &message, window, cx);
            }))
    })
}

/// Shows the complete message of Git.
fn show_details(
    title: SharedString,
    command: &str,
    message: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let text = if command.is_empty() {
        message.to_owned()
    } else {
        format!("$ {command}\n\n{message}")
    };
    window.open_dialog(cx, move |dialog, _, cx| {
        let copied = text.clone();
        dialog
            .title(title.clone())
            .w(px(DETAILS_WIDTH))
            .child(super::elements::code(text.clone(), cx).text_size(crate::theme::CAPTION))
            .footer(
                div().flex().justify_end().child(
                    Button::new("copy-details")
                        .outline()
                        .label("Copy")
                        .on_click(move |_, window, cx| {
                            copy(copied.clone(), "the message", window, cx);
                        }),
                ),
            )
    });
}

/// Returns the beginning of a message.
fn excerpt(message: &str) -> String {
    let text = message.trim();
    let lines: Vec<&str> = text.lines().take(3).collect();
    let mut excerpt = lines.join("\n");
    if let Some((end, _)) = excerpt.char_indices().nth(MESSAGE_LIMIT) {
        excerpt.truncate(end);
    }
    if excerpt.len() < text.len() {
        excerpt.push('…');
    }
    excerpt
}

/// Starts a message with a capital letter.
fn sentence(message: &str) -> String {
    let mut letters = message.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, thread, time::Duration};

    use gpui_kit::TestAppContext;
    use nenrin_git::{Control, Repository, testing::TestRepository};

    use super::*;
    use crate::ui::dialogs::testing::TestWindow;

    /// Creates a branch in the way of a second window.
    fn create_branch_elsewhere(repository: &Repository, name: &str) {
        let operation = Operation::CreateBranch {
            name: name.to_owned(),
            start: "HEAD".to_owned(),
            switches: false,
        };
        repository
            .perform(&operation, &Control::default())
            .result
            .unwrap();
    }

    #[gpui_kit::test]
    fn the_button_undoes_only_the_operation_in_the_message(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        test.write("a.txt", "a");
        test.git(&["add", "a.txt"]);
        let mut window = TestWindow::new(test.repository(), cx);
        window.write_to("Commit message", "Add a file");
        window.press("cmd-enter");
        create_branch_elsewhere(test.repository(), "second");
        window.click("Undo");
        let journal = test.repository().journal().unwrap();
        assert_eq!(journal.len(), 2);
        assert!(journal.iter().all(|entry| !entry.is_undone));
        assert_eq!(test.tip("second"), test.tip("main"));
    }

    #[gpui_kit::test]
    fn the_button_undoes_an_operation_before_the_next_reading(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        let start = test.commit("Start");
        test.write("a.txt", "a");
        test.git(&["add", "a.txt"]);
        let mut window = TestWindow::new(test.repository(), cx);
        window.write_to("Commit message", "Add a file");
        window.press("cmd-enter");
        window.click("Undo");
        assert_eq!(test.tip("main"), start);
    }

    #[gpui_kit::test]
    fn a_transfer_offers_no_undo_of_another_operation(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        test.add_origin();
        test.git(&["push", "--quiet", "--set-upstream", "origin", "main"]);
        let repository = test.repository();
        let mut window = TestWindow::new(repository, cx);
        for command in ["Fetch", "Push"] {
            // The server waits until the other operation is complete.
            let (started, done) = (test.beside("started"), test.beside("done"));
            let wait = format!(
                "touch '{}'; until test -e '{}'; do sleep 0.01; done",
                started.display(),
                done.display()
            );
            for program in ["upload-pack", "receive-pack"] {
                let key = format!("remote.origin.{}", program.replace('-', ""));
                test.git(&["config", &key, &format!("{wait}; git-{program}")]);
            }
            test.commit(command);
            thread::scope(|scope| {
                scope.spawn(|| {
                    while !started.exists() {
                        thread::sleep(Duration::from_millis(10));
                    }
                    create_branch_elsewhere(repository, command);
                    fs::write(&done, "").unwrap();
                });
                window.click(command);
            });
            assert!(!window.has("Undo"), "{command}");
            let latest = window
                .model()
                .read_with(&window.cx, |model, _| model.latest());
            let commands = latest.unwrap().commands;
            let start = format!("git {}", command.to_lowercase());
            assert!(commands[0].starts_with(&start), "{commands:?}");
            for file in [started, done] {
                fs::remove_file(file).unwrap();
            }
        }
        assert_eq!(repository.journal().unwrap().len(), 2);
    }

    #[test]
    fn an_excerpt_is_short() {
        assert_eq!(excerpt("  one\n"), "one");
        assert_eq!(excerpt("a\nb\nc\nd"), "a\nb\nc…");
        assert_eq!(
            excerpt(&"あ".repeat(300)).chars().count(),
            MESSAGE_LIMIT + 1
        );
    }

    #[test]
    fn a_message_starts_with_a_capital_letter() {
        assert_eq!(sentence("there is nothing"), "There is nothing");
        assert_eq!(sentence(""), "");
    }
}
