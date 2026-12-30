//! The end of the app.
//!
//! ⌘Q, the command Quit of the Dock, and a logout all lead to `terminate:` of
//! AppKit. AppKit then asks [`QuitQuestion`]. The window has the answer, because it
//! knows the running operations. The app quits on its own after its window closed.

use std::{cell::RefCell, rc::Rc};

use gpui_kit::{AnyWindowHandle, App, AsyncApp, Entity};

use crate::ui::Shell;

/// The question whether the app can quit now.
#[derive(Clone, Default)]
pub struct QuitQuestion {
    /// `None` means that the app has no window, so nothing can delay the end.
    window: Rc<RefCell<Option<Window>>>,
}

#[derive(Clone)]
struct Window {
    handle: AnyWindowHandle,
    shell: Entity<Shell>,
    app: AsyncApp,
}

impl QuitQuestion {
    /// Makes AppKit ask. The app must not run yet.
    pub fn install(&self) {
        let question = self.clone();
        if !nenrin_macos::ask_before_quit(move || question.can_quit()) {
            log::error!("the app cannot wait for its operations before it quits");
        }
    }

    /// Asks the window from now on, and quits the app after the window closed.
    pub fn follow(&self, handle: AnyWindowHandle, shell: &Entity<Shell>, cx: &mut App) {
        *self.window.borrow_mut() = Some(Window {
            handle,
            shell: shell.clone(),
            app: cx.to_async(),
        });
        let window = self.window.clone();
        cx.on_window_closed(move |cx, _| {
            *window.borrow_mut() = None;
            // No command opens the window again. AppKit asks a second time.
            cx.quit();
        })
        .detach();
    }

    fn can_quit(&self) -> bool {
        let Some(mut window) = self.window.borrow().clone() else {
            return true;
        };
        let answer = window.handle.update(&mut window.app, |_, handle, cx| {
            window
                .shell
                .update(cx, |shell, cx| shell.can_close(handle, cx))
        });
        // AppKit can ask while GPUI updates the app. No answer is a refusal, because
        // an operation can run.
        answer.unwrap_or_else(|error| {
            log::warn!("the app does not quit, because the window is busy: {error}");
            false
        })
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{TestAppContext, component::WindowExt as _};
    use nenrin_git::{Operation, testing::TestRepository};

    use super::*;
    use crate::ui::dialogs::{self, testing::TestWindow};

    fn ask(window: &mut TestWindow) -> QuitQuestion {
        let question = QuitQuestion::default();
        let (shell, follow) = (window.shell.clone(), question.clone());
        window.update(|window, cx| follow.follow(window.window_handle(), &shell, cx));
        question
    }

    /// Starts an operation, and returns before it ends.
    fn start(window: &mut TestWindow, name: &str) {
        let model = window.model();
        let operation = Operation::CreateBranch {
            name: name.to_owned(),
            start: "HEAD".to_owned(),
            switches: false,
        };
        window.cx.update(|_, cx| {
            model.update(cx, |model, cx| model.perform(operation, cx));
        });
    }

    #[test]
    fn the_delegate_of_gpui_accepts_the_question() {
        assert!(nenrin_macos::ask_before_quit(|| true));
    }

    #[gpui_kit::test]
    fn the_app_quits_at_once_without_an_operation(cx: &mut TestAppContext) {
        assert!(QuitQuestion::default().can_quit(), "there is no window");
        let test = TestRepository::new();
        test.commit("Start");
        let mut window = TestWindow::new(test.repository(), cx);
        assert!(ask(&mut window).can_quit());
    }

    #[gpui_kit::test]
    fn the_app_quits_after_the_last_operation(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        let mut window = TestWindow::new(test.repository(), cx);
        let question = ask(&mut window);
        // A dialog must not hide the reason of the delay.
        window.open(|model, window, cx| dialogs::tags::create(model, "HEAD", window, cx));
        start(&mut window, "first");
        assert!(!question.can_quit());
        let notices = |window: &mut gpui_kit::Window, cx: &mut App| window.notifications(cx).len();
        assert_eq!(window.cx.update(notices), 1);
        assert_eq!(window.cx.windows().len(), 1);
        window.cx.run_until_parked();
        assert_eq!(window.cx.windows().len(), 0);
        assert!(question.can_quit(), "the app must not ask a closed window");
        assert_eq!(test.git(&["branch", "--list", "first"]).trim(), "first");
    }

    #[gpui_kit::test]
    fn the_second_request_does_not_wait(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        let mut window = TestWindow::new(test.repository(), cx);
        let question = ask(&mut window);
        start(&mut window, "first");
        assert!(!question.can_quit());
        assert!(question.can_quit());
    }

    #[gpui_kit::test]
    fn a_question_during_an_update_is_a_refusal(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        let mut window = TestWindow::new(test.repository(), cx);
        let question = ask(&mut window);
        window.cx.update(|_, _| assert!(!question.can_quit()));
        assert!(question.can_quit());
    }

    #[gpui_kit::test]
    fn a_failure_keeps_the_window(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit("Start");
        test.git(&["branch", "first"]);
        let mut window = TestWindow::new(test.repository(), cx);
        let question = ask(&mut window);
        start(&mut window, "first");
        assert!(!question.can_quit());
        window.settle();
        assert_eq!(window.cx.windows().len(), 1);
        assert!(window.has("Show details"), "the window shows the reason");
        assert!(question.can_quit(), "no operation runs any more");
    }
}
