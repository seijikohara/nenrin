//! Limits the app to one running instance for each user.
//!
//! The Finder and the Dock already return to the running app. The following starts
//! create a second process:
//!
//! - A copy of the app in another folder
//! - The command `open -n`
//! - The executable of the bundle in a shell
//!
//! The key `LSMultipleInstancesProhibited` does not fit, because it prevents
//! that two users run the app at the same time.

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    process::{self, Command},
};

use objc2::rc::Retained;
use objc2_app_kit::NSRunningApplication;
use objc2_foundation::{NSBundle, NSComparisonResult, NSDate};

/// Shows the window of an instance that started before this process, and passes
/// `folders` on to it.
///
/// Returns whether such an instance exists. The caller must then quit. An
/// executable outside an app bundle has no identifier and always returns
/// `false`, so developers can run it next to the installed app.
pub fn show_earlier_instance(folders: &[PathBuf]) -> bool {
    let Some(earlier) = find_earlier_instance() else {
        return false;
    };
    // To open a running app moves its window to the front and restores it from
    // the Dock. `NSWorkspace` would open this process instead of the earlier one
    // if both use the same bundle. The command opens the bundle after this
    // process ends.
    let shown = earlier
        .bundleURL()
        .and_then(|url| url.path())
        .map(|bundle| open_in(Path::new(&bundle.to_string()), folders).spawn());
    if let Some(Err(error)) = shown {
        log::warn!("Cannot show the window of the running app: {error}");
    }
    true
}

/// Returns the command that opens the folders in the app. Without a folder, the
/// command shows the window of the app.
fn open_in(bundle: &Path, folders: &[PathBuf]) -> Command {
    let mut command = Command::new("/usr/bin/open");
    command
        .args([OsStr::new("-a"), bundle.as_os_str()])
        .args(folders);
    command
}

fn find_earlier_instance() -> Option<Retained<NSRunningApplication>> {
    let identifier = NSBundle::mainBundle().bundleIdentifier()?;
    let own_id = i32::try_from(process::id()).ok()?;
    let own_launch = NSRunningApplication::currentApplication().launchDate();
    NSRunningApplication::runningApplicationsWithBundleIdentifier(&identifier)
        .iter()
        .find(|app| {
            app.processIdentifier() != own_id
                && is_earlier(app.launchDate().as_deref(), own_launch.as_deref())
        })
}

/// Returns whether another instance started before this process.
///
/// macOS has no launch date for a process that a shell started, and does not list
/// the process before `NSApplication` exists. An instance in the list is therefore
/// earlier than this process if one of the two dates is missing.
fn is_earlier(launch: Option<&NSDate>, own_launch: Option<&NSDate>) -> bool {
    match (launch, own_launch) {
        (Some(launch), Some(own_launch)) => {
            launch.compare(own_launch) == NSComparisonResult::Ascending
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_executable_outside_a_bundle_has_no_earlier_instance() {
        assert!(!show_earlier_instance(&[]));
    }

    #[test]
    fn only_one_of_two_instances_is_earlier() {
        let first = NSDate::dateWithTimeIntervalSince1970(1.0);
        let second = NSDate::dateWithTimeIntervalSince1970(2.0);
        assert!(is_earlier(Some(&first), Some(&second)));
        assert!(!is_earlier(Some(&second), Some(&first)));
    }

    #[test]
    fn a_start_in_a_shell_finds_the_running_instance() {
        let date = NSDate::dateWithTimeIntervalSince1970(1.0);
        assert!(is_earlier(Some(&date), None));
        assert!(is_earlier(None, Some(&date)));
        assert!(is_earlier(None, None));
    }

    #[test]
    fn the_command_contains_the_app_and_the_folders() {
        let bundle = Path::new("/Applications/Nenrin.app");
        let arguments = |folders: &[PathBuf]| -> Vec<_> {
            let command = open_in(bundle, folders);
            command.get_args().map(OsStr::to_owned).collect()
        };
        assert_eq!(arguments(&[]), ["-a", "/Applications/Nenrin.app"]);
        assert_eq!(
            arguments(&["/tmp/one two".into(), "/tmp/three".into()]),
            [
                "-a",
                "/Applications/Nenrin.app",
                "/tmp/one two",
                "/tmp/three"
            ]
        );
    }
}
