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
    fs::{File, TryLockError},
    io, mem,
    path::{Path, PathBuf},
    process::{self, Command},
    thread,
    time::{Duration, Instant},
};

use objc2::rc::Retained;
use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication};
use objc2_foundation::{NSBundle, NSComparisonResult, NSDate, NSString};

/// The longest time between the lock of another process and its entry in the list of
/// the running apps.
const START_LIMIT: Duration = Duration::from_secs(10);
const CHECK_INTERVAL: Duration = Duration::from_millis(50);

/// Shows the window of an instance that started before this process, and passes
/// `folders` on to it.
///
/// Returns whether such an instance exists. The caller must then quit. Otherwise,
/// this process locks the file of `open_lock` until its end.
///
/// An executable outside an app bundle has no identifier and always returns
/// `false`, so developers can run it next to the installed app.
pub fn show_earlier_instance(
    folders: &[PathBuf],
    open_lock: impl FnOnce() -> io::Result<File>,
) -> bool {
    let Some(identifier) = NSBundle::mainBundle().bundleIdentifier() else {
        return false;
    };
    let earlier = find_earlier_instance(&identifier).or_else(|| {
        open_lock()
            .and_then(|lock| {
                lock_or_find(lock, START_LIMIT, || find_instance(&identifier, |_| true))
            })
            .unwrap_or_else(|error| {
                log::warn!("The app cannot check whether it runs already: {error}");
                None
            })
    });
    let Some(earlier) = earlier else {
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

fn find_earlier_instance(identifier: &NSString) -> Option<Retained<NSRunningApplication>> {
    let own_launch = NSRunningApplication::currentApplication().launchDate();
    find_instance(identifier, |app| {
        is_earlier(app.launchDate().as_deref(), own_launch.as_deref())
    })
}

/// Finds another process of the app that `accepts` returns `true` for.
///
/// A question of Git runs in a process of its own and can outlive a crash of the app.
/// The process has no window for a repository, so it is not an instance.
fn find_instance(
    identifier: &NSString,
    accepts: impl Fn(&NSRunningApplication) -> bool,
) -> Option<Retained<NSRunningApplication>> {
    let own_id = i32::try_from(process::id()).ok()?;
    NSRunningApplication::runningApplicationsWithBundleIdentifier(identifier)
        .iter()
        .find(|app| {
            app.processIdentifier() != own_id
                && app.activationPolicy() != NSApplicationActivationPolicy::Accessory
                && accepts(app)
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

/// Locks the file until the end of this process, and returns `None`.
///
/// Two processes that a shell starts at the same time are not in the list of macOS
/// when they search for each other. Only one of them gets the lock. The other one waits
/// until `find` returns the app, or until the first process ends.
///
/// # Errors
///
/// The function fails if the disk does not support locks, or if `find` returns nothing
/// until the limit.
fn lock_or_find<T>(
    lock: File,
    limit: Duration,
    find: impl Fn() -> Option<T>,
) -> io::Result<Option<T>> {
    let start = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => {
                // The lock ends when the file closes. macOS closes the file at the end
                // of the process, also after a crash.
                mem::forget(lock);
                return Ok(None);
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(error)) => return Err(error),
        }
        if let Some(app) = find() {
            return Ok(Some(app));
        }
        if start.elapsed() >= limit {
            return Err(io::ErrorKind::TimedOut.into());
        }
        thread::sleep(CHECK_INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn an_executable_outside_a_bundle_has_no_earlier_instance() {
        let open_lock = || panic!("a development build must not lock the file of the app");
        assert!(!show_earlier_instance(&[], open_lock));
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

    /// Returns two open files for the same lock, like in two processes.
    fn two_files() -> (File, File) {
        let file = tempfile::NamedTempFile::new().unwrap();
        (file.reopen().unwrap(), file.reopen().unwrap())
    }

    #[test]
    fn only_one_of_two_starts_at_the_same_time_gets_the_lock() {
        let (first, second) = two_files();
        let nothing = || None::<&str>;
        assert_eq!(lock_or_find(first, START_LIMIT, nothing).unwrap(), None);
        // The second process waits until macOS lists the first one.
        let checks = Cell::new(0);
        let find = || {
            checks.set(checks.get() + 1);
            (checks.get() == 3).then_some("first")
        };
        let found = lock_or_find(second, START_LIMIT, find).unwrap();
        assert_eq!((found, checks.get()), (Some("first"), 3));
    }

    #[test]
    fn a_process_starts_after_the_end_of_the_first_one() {
        let (first, second) = two_files();
        first.try_lock().unwrap();
        let first = Cell::new(Some(first));
        let find = || {
            drop(first.take());
            None::<&str>
        };
        assert_eq!(lock_or_find(second, START_LIMIT, find).unwrap(), None);
    }

    #[test]
    fn a_process_does_not_wait_longer_than_the_limit() {
        let (first, second) = two_files();
        first.try_lock().unwrap();
        let error = lock_or_find(second, Duration::ZERO, || None::<&str>).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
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
