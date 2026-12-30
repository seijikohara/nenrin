//! The files on the disk, whether Git tracks them or not.

use std::{
    fs, io,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
};

/// The folder or the file that makes a folder a repository of its own.
const REPOSITORY_NAME: &str = ".git";

/// What is at a path in a working tree.
enum Occupant {
    Nothing,
    /// A file or a link. It is at the path itself or in place of a folder above.
    File(PathBuf),
    Folder,
}

/// Finds what is at `path`. A link in place of a folder is a file, because Git
/// does not follow it.
fn occupant(root: &Path, path: &Path) -> io::Result<Occupant> {
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        match fs::symlink_metadata(root.join(&current)) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Ok(Occupant::File(current)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Occupant::Nothing),
            Err(error) => return Err(error),
        }
    }
    Ok(Occupant::Folder)
}

/// Returns whether a file or a link is at `path`.
pub(crate) fn has_file(root: &Path, path: &Path) -> io::Result<bool> {
    Ok(matches!(occupant(root, path)?, Occupant::File(file) if file == path))
}

/// Returns the numbers that identify a file with all its names.
///
/// On most Macs, `README` and `Readme` are names of the same file.
pub(crate) fn file_id(root: &Path, path: &Path) -> Option<(u64, u64)> {
    let metadata = fs::symlink_metadata(root.join(path)).ok()?;
    Some((metadata.dev(), metadata.ino()))
}

/// Returns the files that Git would delete to write a file at `path`.
///
/// The list contains the file itself, a file in place of a folder above, or all
/// files in a folder at the path.
pub(crate) fn files_in_place_of(root: &Path, path: &Path) -> io::Result<Vec<PathBuf>> {
    match occupant(root, path)? {
        Occupant::Nothing => Ok(Vec::new()),
        Occupant::File(file) => Ok(vec![file]),
        Occupant::Folder => {
            let mut files = Vec::new();
            add_files_below(root, path, &mut files)?;
            Ok(files)
        }
    }
}

/// Adds all files in a folder. A repository in the folder counts as one file.
fn add_files_below(root: &Path, folder: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(root.join(folder))? {
        let entry = entry?;
        let path = folder.join(entry.file_name());
        if entry.file_type()?.is_dir() && entry.file_name() != REPOSITORY_NAME {
            add_files_below(root, &path, files)?;
        } else {
            files.push(path);
        }
    }
    Ok(())
}

/// Deletes a file, and the folders that are empty afterwards.
pub(crate) fn remove_file(root: &Path, path: &Path) -> io::Result<()> {
    fs::remove_file(root.join(path))?;
    for folder in path.ancestors().skip(1) {
        // The removal fails for a folder with other files, which must remain.
        if folder.as_os_str().is_empty() || fs::remove_dir(root.join(folder)).is_err() {
            break;
        }
    }
    Ok(())
}

/// Returns whether Git accepts the path in an index.
pub(crate) fn is_trackable(path: &Path) -> bool {
    path.components()
        .all(|component| !component.as_os_str().eq_ignore_ascii_case(REPOSITORY_NAME))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn write(root: &Path, path: &str) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "text").unwrap();
    }

    #[test]
    fn finds_the_files_in_place_of_a_path() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        write(root, "a/b/c");
        write(root, "a/d");
        write(root, "nested/.git/config");
        symlink("a", root.join("link")).unwrap();
        let files = |path: &str| {
            let mut files = files_in_place_of(root, Path::new(path)).unwrap();
            files.sort();
            files
        };
        assert!(files("missing/x").is_empty());
        assert_eq!(files("a/d"), [Path::new("a/d")]);
        assert_eq!(files("a/d/below"), [Path::new("a/d")]);
        assert_eq!(files("a"), [Path::new("a/b/c"), Path::new("a/d")]);
        assert_eq!(files("link/d"), [Path::new("link")]);
        assert_eq!(files("nested"), [Path::new("nested/.git")]);
        assert!(has_file(root, Path::new("a/d")).unwrap());
        assert!(!has_file(root, Path::new("link/d")).unwrap());
        assert!(!has_file(root, Path::new("a")).unwrap());
    }

    #[test]
    fn a_removed_file_takes_only_empty_folders_along() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        write(root, "a/b/c");
        write(root, "a/d");
        remove_file(root, Path::new("a/b/c")).unwrap();
        assert!(!root.join("a/b").exists());
        assert!(root.join("a/d").exists());
    }
}
