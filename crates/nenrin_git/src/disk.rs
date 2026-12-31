//! The files on the disk, whether Git tracks them or not.

use std::{
    fs::{self, File},
    io::{self, BufRead as _, BufReader},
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

/// Returns whether `path` is a folder with at least one file or folder.
pub(crate) fn has_entries(root: &Path, path: &Path) -> io::Result<bool> {
    match occupant(root, path)? {
        Occupant::Folder => Ok(fs::read_dir(root.join(path))?.next().is_some()),
        Occupant::Nothing | Occupant::File(_) => Ok(false),
    }
}

/// Returns the numbers that identify a file with all its names.
///
/// On most Macs, `README` and `Readme` are names of the same file.
pub(crate) fn file_id(root: &Path, path: &Path) -> Option<(u64, u64)> {
    let metadata = fs::symlink_metadata(root.join(path)).ok()?;
    Some((metadata.dev(), metadata.ino()))
}

/// Returns whether two files have the same bytes, or whether two links have the same target.
pub(crate) fn has_same_content(first: &Path, second: &Path) -> io::Result<bool> {
    let types = [fs::symlink_metadata(first)?, fs::symlink_metadata(second)?];
    if types.iter().all(fs::Metadata::is_symlink) {
        return Ok(fs::read_link(first)? == fs::read_link(second)?);
    }
    if !types.iter().all(fs::Metadata::is_file) || types[0].len() != types[1].len() {
        return Ok(false);
    }
    // A large file does not fit into the memory.
    let mut first = BufReader::new(File::open(first)?);
    let mut second = BufReader::new(File::open(second)?);
    loop {
        let parts = (first.fill_buf()?, second.fill_buf()?);
        let length = parts.0.len().min(parts.1.len());
        if length == 0 {
            return Ok(parts.0.len() == parts.1.len());
        }
        if parts.0[..length] != parts.1[..length] {
            return Ok(false);
        }
        first.consume(length);
        second.consume(length);
    }
}

/// Returns the folder at `path` or above it that is a repository of its own, such as a
/// submodule. `root` itself does not count.
pub(crate) fn repository_around(root: &Path, path: &Path) -> io::Result<Option<PathBuf>> {
    let mut folder = PathBuf::new();
    for component in path.components() {
        folder.push(component);
        match fs::symlink_metadata(root.join(&folder)) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => break,
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Err(error) => return Err(error),
        }
        if is_repository(root, &folder)? {
            return Ok(Some(folder));
        }
    }
    Ok(None)
}

fn is_repository(root: &Path, folder: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(root.join(folder).join(REPOSITORY_NAME)) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Returns the files that Git would delete to write a file at `path`.
///
/// The list contains the file itself, a file in place of a folder above, or all
/// files in a folder at the path. The function does not enter another repository. Its
/// folder `.git` stands for all files in it.
pub(crate) fn files_in_place_of(root: &Path, path: &Path) -> io::Result<Vec<PathBuf>> {
    if let Some(repository) = repository_around(root, path)? {
        return Ok(vec![repository.join(REPOSITORY_NAME)]);
    }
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
    if is_repository(root, folder)? {
        files.push(folder.join(REPOSITORY_NAME));
        return Ok(());
    }
    for entry in fs::read_dir(root.join(folder))? {
        let entry = entry?;
        let path = folder.join(entry.file_name());
        if entry.file_type()?.is_dir() {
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

/// Returns a path that is equal for all names that differ only in their case.
pub(crate) fn lowercase(path: &Path) -> String {
    let name = path.to_string_lossy();
    // Git writes a slash after the name of a folder.
    name.trim_end_matches('/').to_lowercase()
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
        write(root, "e/nested/.git/config");
        write(root, "e/nested/f");
        write(root, "e/g");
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
        let repository = Path::new("e/nested/.git");
        assert_eq!(files("e"), [Path::new("e/g"), repository]);
        assert_eq!(files("e/nested"), [repository]);
        assert_eq!(files("e/nested/f"), [repository]);
        assert_eq!(files("e/nested/missing"), [repository]);
        assert!(has_file(root, Path::new("a/d")).unwrap());
        assert!(!has_file(root, Path::new("link/d")).unwrap());
        assert!(!has_file(root, Path::new("a")).unwrap());
        fs::create_dir(root.join("empty")).unwrap();
        for (path, expected) in [
            ("a", true),
            ("empty", false),
            ("a/d", false),
            ("link", false),
        ] {
            assert_eq!(
                has_entries(root, Path::new(path)).unwrap(),
                expected,
                "{path}"
            );
        }
        assert!(!has_entries(root, Path::new("missing")).unwrap());
    }

    #[test]
    fn finds_the_repository_around_a_path() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        write(root, ".git/config");
        write(root, "a/b");
        write(root, "nested/.git/config");
        write(root, "nested/c/d");
        // The folder of a submodule contains a file with the place of the repository.
        write(root, "e/module/.git");
        symlink("nested", root.join("link")).unwrap();
        let around = |path: &str| repository_around(root, Path::new(path)).unwrap();
        for path in ["a/b", "a/missing", "e/f", "link", "link/c/d"] {
            assert_eq!(around(path), None, "{path}");
        }
        for path in ["nested", "nested/c/d", "nested/missing/x"] {
            assert_eq!(around(path).as_deref(), Some(Path::new("nested")), "{path}");
        }
        assert_eq!(around("e/module/x").as_deref(), Some(Path::new("e/module")));
    }

    #[test]
    fn compares_the_content_of_files_and_links() {
        /// More bytes than one part of a file.
        const LENGTH: usize = 20_000;
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(name);
        let mut content = vec![b'a'; LENGTH];
        fs::write(path("a"), &content).unwrap();
        fs::write(path("b"), &content).unwrap();
        content[LENGTH - 1] = b'b';
        fs::write(path("c"), &content).unwrap();
        fs::write(path("d"), &content[1..]).unwrap();
        symlink("a", path("link")).unwrap();
        symlink("a", path("same")).unwrap();
        symlink("b", path("other")).unwrap();
        let is_same = |first: &str, second: &str| has_same_content(&path(first), &path(second));
        assert!(is_same("a", "b").unwrap());
        assert!(is_same("link", "same").unwrap());
        for (first, second) in [("a", "c"), ("c", "d"), ("link", "other"), ("a", "link")] {
            assert!(!is_same(first, second).unwrap(), "{first}, {second}");
        }
        assert!(is_same("a", "missing").is_err());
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
