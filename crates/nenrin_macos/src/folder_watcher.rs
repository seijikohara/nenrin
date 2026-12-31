//! Reports changes of files.

use std::path::{Path, PathBuf};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

/// Reports the changed files of some folders until the value is dropped.
#[derive(Debug)]
pub struct FolderWatcher {
    _watcher: RecommendedWatcher,
}

impl FolderWatcher {
    /// Calls `on_change` from another thread with the changed files. The calls
    /// also contain files in subfolders.
    ///
    /// # Errors
    ///
    /// Returns an error if a folder does not exist.
    pub fn new(
        folders: &[&Path],
        on_change: impl Fn(Vec<PathBuf>) + Send + 'static,
    ) -> Result<Self, notify::Error> {
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| match event {
                Ok(event) if matches!(event.kind, EventKind::Access(_)) => {}
                Ok(event) => on_change(event.paths),
                Err(error) => log::warn!("Cannot read the changes of files: {error}"),
            })?;
        for folder in folders {
            watcher.watch(folder, RecursiveMode::Recursive)?;
        }
        Ok(Self { _watcher: watcher })
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, sync::mpsc, time::Duration};

    use super::*;

    /// macOS reports a change with a delay.
    const TIMEOUT: Duration = Duration::from_secs(10);

    #[test]
    fn reports_a_new_file_in_a_subfolder() {
        let folder = tempfile::tempdir().unwrap();
        // The path of a temporary folder contains a link.
        let root = folder.path().canonicalize().unwrap();
        fs::create_dir(root.join("source")).unwrap();
        let (sender, changes) = mpsc::channel();
        let _watcher = FolderWatcher::new(&[&root], move |paths| drop(sender.send(paths))).unwrap();
        let file = root.join("source/main.rs");
        fs::write(&file, "fn main() {}").unwrap();
        loop {
            let paths = changes.recv_timeout(TIMEOUT).expect("no change reported");
            if paths.contains(&file) {
                break;
            }
        }
    }

    #[test]
    fn a_missing_folder_is_an_error() {
        let folder = tempfile::tempdir().unwrap();
        assert!(FolderWatcher::new(&[&folder.path().join("missing")], |_| {}).is_err());
    }
}
