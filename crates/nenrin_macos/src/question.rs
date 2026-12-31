//! A dialog that asks for a password or a confirmation.
//!
//! Git and SSH start another program if they need an answer from the user. The
//! program receives the question as an argument and prints the answer. The app is
//! this program itself, so the dialog runs in a separate process.

use objc2::{MainThreadMarker, MainThreadOnly as _};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSApplication, NSApplicationActivationPolicy,
    NSSecureTextField, NSTextField,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

/// The size of the input field.
const FIELD_SIZE: NSSize = NSSize::new(320., 24.);

/// The kind of answer to a question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    /// A text that the dialog hides.
    Secret,
    /// A text that the dialog shows.
    Text,
    /// Yes or no.
    Confirmation,
}

impl Answer {
    /// Finds the kind of answer from the words of Git and SSH.
    fn of(question: &str) -> Self {
        let question = question.trim_start().to_lowercase();
        if question.contains("(yes/no") {
            Self::Confirmation
        } else if question.starts_with("username") {
            // The question for a password can contain the word in an address.
            Self::Text
        } else {
            Self::Secret
        }
    }
}

/// Shows a question of Git or SSH, and waits for the answer.
///
/// Returns `None` if the user cancels the dialog or if the current thread is not
/// the main thread.
pub fn ask(question: &str) -> Option<String> {
    let main_thread = MainThreadMarker::new()?;
    let app = NSApplication::sharedApplication(main_thread);
    // The dialog needs no icon in the Dock.
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let kind = Answer::of(question);
    let alert = NSAlert::new(main_thread);
    alert.setMessageText(&NSString::from_str(match kind {
        Answer::Confirmation => "Do you trust this server?",
        Answer::Text => "Git needs your user name",
        Answer::Secret => "Git needs your password",
    }));
    alert.setInformativeText(&NSString::from_str(question.trim()));
    let accept = match kind {
        Answer::Confirmation => "Trust",
        Answer::Text | Answer::Secret => "Continue",
    };
    alert.addButtonWithTitle(&NSString::from_str(accept));
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));

    let frame = NSRect::new(NSPoint::ZERO, FIELD_SIZE);
    let field = match kind {
        Answer::Confirmation => None,
        Answer::Text => Some(NSTextField::initWithFrame(
            NSTextField::alloc(main_thread),
            frame,
        )),
        Answer::Secret => Some(
            NSSecureTextField::initWithFrame(NSSecureTextField::alloc(main_thread), frame)
                .into_super(),
        ),
    };
    if let Some(field) = &field {
        alert.setAccessoryView(Some(field));
        alert.window().setInitialFirstResponder(Some(field));
    }

    app.activate();
    if alert.runModal() != NSAlertFirstButtonReturn {
        return None;
    }
    Some(field.map_or_else(|| "yes".to_owned(), |field| field.stringValue().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_of_a_question_select_the_kind_of_answer() {
        for (question, answer) in [
            ("Username for 'https://github.com': ", Answer::Text),
            ("  USERNAME for 'https://github.com': ", Answer::Text),
            ("Password for 'https://me@github.com': ", Answer::Secret),
            ("Password for 'https://username@host': ", Answer::Secret),
            ("Your username is known. Password: ", Answer::Secret),
            (
                "Enter passphrase for key '/Users/me/.ssh/id_ed25519': ",
                Answer::Secret,
            ),
            (
                "Are you sure you want to continue connecting (yes/no/[fingerprint])? ",
                Answer::Confirmation,
            ),
        ] {
            assert_eq!(Answer::of(question), answer, "{question}");
        }
    }
}
