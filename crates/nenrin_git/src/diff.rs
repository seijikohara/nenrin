//! The changed lines of a file.

use std::{
    fs, io,
    os::unix::ffi::OsStringExt as _,
    path::{Path, PathBuf},
};

use crate::{
    ChangeKind, Error, LfsFile, Oid, Repository,
    raw_diff::{RawDiff, RawHunk, RawLine},
};

/// The two versions of a file that a difference compares.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffTarget {
    /// The index and the working tree. An untracked file is compared with an
    /// empty file. A file with a conflict is compared with the version of the
    /// current branch.
    Unstaged {
        /// The path of the file.
        path: PathBuf,
    },
    /// The current commit and the index.
    Staged {
        /// The path of the file.
        path: PathBuf,
        /// The path before a rename.
        old_path: Option<PathBuf>,
    },
    /// The first parent of a commit and the commit.
    Commit {
        /// The commit.
        id: Oid,
        /// The path of the file.
        path: PathBuf,
        /// The path before a rename.
        old_path: Option<PathBuf>,
    },
    /// Two commits.
    Commits {
        /// The old version.
        from: Oid,
        /// The new version.
        to: Oid,
        /// The path of the file.
        path: PathBuf,
        /// The path before a rename.
        old_path: Option<PathBuf>,
    },
}

/// The form of a difference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffOptions {
    /// The number of unchanged lines around a change.
    pub context: u32,
    /// Whether lines that differ only in spaces count as unchanged.
    pub ignores_spaces: bool,
}

impl Default for DiffOptions {
    fn default() -> Self {
        Self {
            context: 3,
            ignores_spaces: false,
        }
    }
}

/// The difference between two versions of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDiff {
    /// The path of the new version.
    pub path: PathBuf,
    /// The path of the old version if it is different.
    pub old_path: Option<PathBuf>,
    /// How the file changed.
    pub kind: ChangeKind,
    /// The changed parts.
    pub content: DiffContent,
    /// Identifies the difference for [`Operation::ApplyLines`].
    ///
    /// [`Operation::ApplyLines`]: crate::Operation::ApplyLines
    pub fingerprint: Fingerprint,
}

/// A number that identifies the original bytes and the positions of all lines of a
/// difference. Another difference of the same file has another number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fingerprint(pub(crate) u64);

/// The changed parts of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffContent {
    /// The changed parts of a text file. The list is empty if only the
    /// permission or the path changed.
    Text(Vec<Hunk>),
    /// The file is not a text file.
    Binary,
    /// The file has too many changed lines for a useful list.
    TooLarge,
    /// The submodule points to another commit. Both commits are equal if only the
    /// files in the submodule changed.
    Submodule {
        /// The previous commit.
        from: Option<Oid>,
        /// The new commit.
        to: Option<Oid>,
    },
    /// Git LFS stores the content, so a part of the lines makes no sense. A version is
    /// `None` if it does not exist, or if it is not in Git LFS.
    Lfs {
        /// The previous content.
        from: Option<LfsFile>,
        /// The new content.
        to: Option<LfsFile>,
    },
}

/// A group of changed lines with the lines around them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    /// The first line and the number of lines in the old version.
    pub old: (u32, u32),
    /// The first line and the number of lines in the new version.
    pub new: (u32, u32),
    /// The function or the section that contains the lines.
    pub heading: String,
    /// The lines.
    pub lines: Vec<Line>,
}

/// A line of a difference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// The version that contains the line.
    pub kind: LineKind,
    /// The number in the old version.
    pub old_number: Option<u32>,
    /// The number in the new version.
    pub new_number: Option<u32>,
    /// The text without the line break. A line that ends with a carriage return
    /// and a line feed loses both, so two lines with different line breaks look
    /// equal. Bytes that are not UTF-8 become replacement characters.
    pub text: String,
    /// Whether the file ends after the text without a line break.
    pub lacks_line_break: bool,
}

/// The version that contains a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineKind {
    /// Both versions.
    Context,
    /// The new version.
    Added,
    /// The old version.
    Removed,
}

/// A version of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Version {
    /// The file in the working tree.
    WorkingTree,
    /// The file in the index.
    Index,
    /// The file in a commit.
    Commit(Oid),
}

impl Repository {
    /// Compares two versions of a file.
    ///
    /// The result has the kind [`ChangeKind::Modified`] and no hunk if the
    /// versions are equal.
    ///
    /// # Errors
    ///
    /// Returns an error if Git cannot read the versions.
    pub fn diff(&self, target: &DiffTarget, options: DiffOptions) -> Result<FileDiff, Error> {
        let raw = self.raw_diff(target, options)?;
        let kind = raw.kind();
        let (path, old_path) = match target {
            DiffTarget::Unstaged { path } => (path, None),
            DiffTarget::Staged { path, old_path }
            | DiffTarget::Commit { path, old_path, .. }
            | DiffTarget::Commits { path, old_path, .. } => (path, old_path.as_ref()),
        };
        Ok(FileDiff {
            path: path.clone(),
            old_path: old_path.filter(|_| kind == ChangeKind::Renamed).cloned(),
            kind,
            content: DiffContent::from_raw(&raw),
            fingerprint: raw.fingerprint(),
        })
    }

    /// Reads a version of a file, or returns `None` if the version does not
    /// exist.
    ///
    /// The content of a link is the path of its target. A folder and a submodule
    /// have no content. A file with a conflict has no version in the index.
    ///
    /// # Errors
    ///
    /// Returns an error if the file is not readable.
    pub fn content(&self, version: Version, path: &Path) -> Result<Option<Vec<u8>>, Error> {
        let blob = match version {
            Version::WorkingTree => return Ok(read_file(&self.root().join(path))?),
            Version::Index => self.index_blob(path)?,
            Version::Commit(id) => self.commit_blob(id, path)?,
        };
        blob.map(|id| self.call(["cat-file", "blob", &id.to_string()]).output())
            .transpose()
    }
}

/// Reads a file or the target of a link.
fn read_file(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let metadata = match path.symlink_metadata() {
        Ok(metadata) => metadata,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    if metadata.is_symlink() {
        Ok(Some(fs::read_link(path)?.into_os_string().into_vec()))
    } else if metadata.is_dir() {
        Ok(None)
    } else {
        fs::read(path).map(Some)
    }
}

impl DiffContent {
    fn from_raw(raw: &RawDiff) -> Self {
        if raw.is_too_large {
            return Self::TooLarge;
        }
        if raw.sections.iter().any(|section| section.is_binary) {
            return Self::Binary;
        }
        if let Some((from, to)) = raw.submodule() {
            return Self::Submodule { from, to };
        }
        if let Some((from, to)) = raw.lfs_files() {
            return Self::Lfs { from, to };
        }
        let hunks = raw.sections.iter().flat_map(|section| &section.hunks);
        Self::Text(hunks.map(Hunk::from_raw).collect())
    }
}

impl Hunk {
    fn from_raw(raw: &RawHunk) -> Self {
        let (mut old_number, mut new_number) = (raw.old.0, raw.new.0);
        let lines = raw
            .lines
            .iter()
            .map(|line| {
                let old = (line.kind != LineKind::Added).then_some(old_number);
                let new = (line.kind != LineKind::Removed).then_some(new_number);
                old_number += u32::from(old.is_some());
                new_number += u32::from(new.is_some());
                Line {
                    kind: line.kind,
                    old_number: old,
                    new_number: new,
                    text: display_text(line),
                    lacks_line_break: line.lacks_line_break,
                }
            })
            .collect();
        // Git shortens a long heading, even in the middle of a character.
        let heading = String::from_utf8_lossy(&raw.heading);
        Self {
            old: raw.old,
            new: raw.new,
            heading: heading
                .trim_end_matches(char::REPLACEMENT_CHARACTER)
                .trim_end()
                .to_owned(),
            lines,
        }
    }
}

fn display_text(line: &RawLine) -> String {
    let text = match line.text.strip_suffix(b"\r") {
        Some(text) if !line.lacks_line_break => text,
        _ => &line.text,
    };
    String::from_utf8_lossy(text).into_owned()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use super::*;
    use crate::{Control, testing::TestRepository};

    fn unstaged(path: &str) -> DiffTarget {
        DiffTarget::Unstaged { path: path.into() }
    }

    fn staged(path: &str, old_path: Option<&str>) -> DiffTarget {
        DiffTarget::Staged {
            path: path.into(),
            old_path: old_path.map(Into::into),
        }
    }

    fn diff(test: &TestRepository, target: &DiffTarget) -> FileDiff {
        let diff = test.repository().diff(target, DiffOptions::default());
        diff.unwrap()
    }

    /// Returns the lines with the markers of a patch.
    fn lines(diff: &FileDiff) -> Vec<String> {
        let DiffContent::Text(hunks) = &diff.content else {
            panic!("{diff:?}");
        };
        let lines = hunks.iter().flat_map(|hunk| &hunk.lines);
        lines
            .map(|line| {
                let marker = match line.kind {
                    LineKind::Context => ' ',
                    LineKind::Added => '+',
                    LineKind::Removed => '-',
                };
                let end = if line.lacks_line_break { "$" } else { "" };
                format!("{marker}{}{end}", line.text)
            })
            .collect()
    }

    fn root(test: &TestRepository) -> &Path {
        test.repository().root()
    }

    #[test]
    fn compares_the_versions_of_a_file() {
        let test = TestRepository::new();
        let first = test.commit_file("f", "a\n", "First");
        let second = test.commit_file("f", "b\n", "Second");
        let third = test.commit_file("f", "c\n", "Third");
        test.write("f", "d\n");
        test.git(&["add", "."]);
        test.write("f", "e\n");
        let path = PathBuf::from("f");
        let commit = |id| DiffTarget::Commit {
            id,
            path: path.clone(),
            old_path: None,
        };
        for (target, expected) in [
            (unstaged("f"), vec!["-d", "+e"]),
            (staged("f", None), vec!["-c", "+d"]),
            (commit(second), vec!["-a", "+b"]),
            (commit(first), vec!["+a"]),
            (
                DiffTarget::Commits {
                    from: first,
                    to: third,
                    path: path.clone(),
                    old_path: None,
                },
                vec!["-a", "+c"],
            ),
        ] {
            assert_eq!(lines(&diff(&test, &target)), expected, "{target:?}");
        }
        assert_eq!(diff(&test, &commit(first)).kind, ChangeKind::Added);
        assert_eq!(diff(&test, &commit(second)).kind, ChangeKind::Modified);
    }

    #[test]
    fn a_merge_is_compared_with_its_first_parent() {
        let test = TestRepository::new();
        test.commit_file("f", "a\n", "Start");
        test.git(&["switch", "--create", "other"]);
        test.commit_file("f", "b\n", "Other");
        test.git(&["switch", "main"]);
        test.commit_file("g", "g\n", "Main");
        test.git(&["merge", "--no-edit", "other"]);
        let target = |path: &str| DiffTarget::Commit {
            id: test.tip("HEAD"),
            path: path.into(),
            old_path: None,
        };
        assert_eq!(lines(&diff(&test, &target("f"))), ["-a", "+b"]);
        assert!(lines(&diff(&test, &target("g"))).is_empty());
    }

    #[test]
    fn a_line_has_the_numbers_of_both_versions() {
        let test = TestRepository::new();
        let before: String = (1..=20).map(|number| format!("{number}\n")).collect();
        test.commit_file("f", &format!("fn main() {{\n{before}"), "Start");
        test.write(
            "f",
            format!("fn main() {{\n{}", before.replace("10\n", "ten\nmore\n")),
        );
        let options = DiffOptions {
            context: 1,
            ..DiffOptions::default()
        };
        let diff = test.repository().diff(&unstaged("f"), options).unwrap();
        let DiffContent::Text(hunks) = diff.content else {
            panic!("the file is a text");
        };
        let [hunk] = hunks.as_slice() else {
            panic!("{hunks:?}");
        };
        assert_eq!((hunk.old, hunk.new), ((10, 3), (10, 4)));
        assert_eq!(hunk.heading, "fn main() {");
        let numbers: Vec<_> = hunk
            .lines
            .iter()
            .map(|line| (line.old_number, line.new_number))
            .collect();
        assert_eq!(
            numbers,
            [
                (Some(10), Some(10)),
                (Some(11), None),
                (None, Some(11)),
                (None, Some(12)),
                (Some(12), Some(13)),
            ]
        );
    }

    #[test]
    fn spaces_can_be_unimportant() {
        let test = TestRepository::new();
        test.commit_file("f", "a b\nc\n", "Start");
        let options = DiffOptions {
            ignores_spaces: true,
            ..DiffOptions::default()
        };
        let read = || {
            let diff = test.repository().diff(&unstaged("f"), options);
            lines(&diff.unwrap())
        };
        test.write("f", "\ta  b\nd\n");
        assert_eq!(read(), [" \ta  b", "-c", "+d"]);
        test.write("f", "\ta  b\nc\n");
        assert!(read().is_empty());
        assert_eq!(lines(&diff(&test, &unstaged("f"))).len(), 3);
    }

    #[test]
    fn an_untracked_file_is_new() {
        let test = TestRepository::new();
        test.write("folder/new", "a\nb");
        test.write(".gitignore", "ignored\n");
        test.write("ignored", "i\n");
        test.write("empty", "");
        symlink("folder/new", root(&test).join("link")).unwrap();
        for (path, expected) in [
            ("folder/new", vec!["+a", "+b$"]),
            ("ignored", vec!["+i"]),
            ("empty", vec![]),
            ("link", vec!["+folder/new$"]),
        ] {
            let diff = diff(&test, &unstaged(path));
            assert_eq!(diff.kind, ChangeKind::Untracked, "{path}");
            assert_eq!(lines(&diff), expected, "{path}");
        }
        // The comparison does not add the files to the index.
        assert_eq!(test.git(&["ls-files"]), "");
    }

    #[test]
    fn equal_and_missing_files_have_no_changes() {
        let test = TestRepository::new();
        test.commit_file("f", "a\n", "Start");
        for target in [unstaged("f"), staged("f", None), unstaged("missing")] {
            let diff = diff(&test, &target);
            assert_eq!(diff.kind, ChangeKind::Modified);
            assert!(lines(&diff).is_empty());
        }
    }

    #[test]
    fn a_folder_can_replace_a_file() {
        let test = TestRepository::new();
        test.commit_file("a", "file\n", "Start");
        fs::remove_file(root(&test).join("a")).unwrap();
        test.write("a/b", "inner\n");
        let deleted = diff(&test, &unstaged("a"));
        assert_eq!(deleted.kind, ChangeKind::Deleted);
        assert_eq!(lines(&deleted), ["-file"]);
        test.git(&["add", "."]);
        assert_eq!(lines(&diff(&test, &staged("a", None))), ["-file"]);
        assert_eq!(lines(&diff(&test, &staged("a/b", None))), ["+inner"]);
        test.commit("Folder");
        fs::remove_dir_all(root(&test).join("a")).unwrap();
        test.write("a", "file\n");
        assert_eq!(diff(&test, &unstaged("a")).kind, ChangeKind::Untracked);
        assert_eq!(lines(&diff(&test, &unstaged("a"))), ["+file"]);
    }

    #[test]
    fn a_rename_shows_only_the_changed_lines() {
        let test = TestRepository::new();
        let content = "one\ntwo\nthree\nfour\n";
        test.commit_file("old", content, "Start");
        test.git(&["mv", "old", "new"]);
        let target = staged("new", Some("old"));
        let renamed = diff(&test, &target);
        assert_eq!(renamed.kind, ChangeKind::Renamed);
        assert_eq!(renamed.old_path.as_deref(), Some(Path::new("old")));
        assert!(lines(&renamed).is_empty());

        test.write("new", format!("{content}five\n"));
        test.git(&["add", "."]);
        assert_eq!(lines(&diff(&test, &target)).last().unwrap(), "+five");

        // The files do not belong together any more.
        test.write("new", "other\n");
        test.git(&["add", "."]);
        let added = diff(&test, &target);
        assert_eq!(
            (added.kind, added.old_path.as_ref()),
            (ChangeKind::Added, None)
        );
        assert_eq!(lines(&added), ["+other"]);
    }

    #[test]
    fn a_permission_has_no_lines() {
        let test = TestRepository::new();
        test.commit_file("f", "a\n", "Start");
        fs::set_permissions(root(&test).join("f"), fs::Permissions::from_mode(0o755)).unwrap();
        let diff = diff(&test, &unstaged("f"));
        assert_eq!(diff.kind, ChangeKind::Modified);
        assert!(lines(&diff).is_empty());
    }

    #[test]
    fn a_file_can_become_a_link() {
        let test = TestRepository::new();
        test.commit_file("f", "a\n", "Start");
        fs::remove_file(root(&test).join("f")).unwrap();
        symlink("target", root(&test).join("f")).unwrap();
        let diff = diff(&test, &unstaged("f"));
        assert_eq!(diff.kind, ChangeKind::TypeChanged);
        assert_eq!(lines(&diff), ["-a", "+target$"]);
    }

    #[test]
    fn a_line_has_no_line_break() {
        let test = TestRepository::new();
        test.commit_file("f", "a\r\nb\n", "Start");
        test.write("f", b"a\n\xff\r");
        // A carriage return without a line feed is not a line break.
        assert_eq!(
            lines(&diff(&test, &unstaged("f"))),
            ["-a", "-b", "+a", "+\u{fffd}\r$"]
        );
    }

    #[test]
    fn some_files_have_no_lines() {
        let test = TestRepository::new();
        test.write("binary", b"\0\x01");
        assert_eq!(
            diff(&test, &unstaged("binary")).content,
            DiffContent::Binary
        );
        test.commit("Start");
        test.write("binary", b"\0\x02");
        assert_eq!(
            diff(&test, &unstaged("binary")).content,
            DiffContent::Binary
        );

        test.write("lines", "a\n".repeat(20_000));
        assert_eq!(lines(&diff(&test, &unstaged("lines"))).len(), 20_000);
        test.write("lines", "a\n".repeat(20_001));
        let large = diff(&test, &unstaged("lines"));
        assert_eq!(large.kind, ChangeKind::Untracked);
        assert_eq!(large.content, DiffContent::TooLarge);

        test.write("long", "a".repeat(9 * 1024 * 1024));
        let long = diff(&test, &unstaged("long"));
        assert_eq!(long.content, DiffContent::TooLarge);
    }

    #[test]
    fn a_submodule_shows_its_commits() {
        let library = TestRepository::new();
        let first = library.commit("First");
        let test = TestRepository::new();
        test.commit("Start");
        let url = root(&library).to_string_lossy().into_owned();
        test.git(&["submodule", "add", &url, "library"]);
        let added = diff(&test, &staged("library", None));
        assert_eq!(added.kind, ChangeKind::Added);
        let submodule = |from, to| DiffContent::Submodule { from, to };
        assert_eq!(added.content, submodule(None, Some(first)));

        test.commit("Add the library");
        let second = library.commit("Second");
        test.git_in(&root(&test).join("library"), &["pull"]);
        assert_eq!(
            diff(&test, &unstaged("library")).content,
            submodule(Some(first), Some(second))
        );
        test.git(&["submodule", "update"]);
        assert!(lines(&diff(&test, &unstaged("library"))).is_empty());
        let path = Path::new("library");
        assert_eq!(
            test.repository().content(Version::Index, path).unwrap(),
            None
        );

        // Git reports a repository in the working tree with a slash.
        test.git(&["clone", &url, "clone"]);
        let clone = diff(&test, &unstaged("clone/"));
        assert_eq!(clone.kind, ChangeKind::Untracked);
        assert_eq!(clone.content, submodule(None, Some(second)));
    }

    #[test]
    fn a_file_in_git_lfs_shows_its_size() {
        let test = TestRepository::new();
        let pointer = |digit: &str, size: u64| {
            let hash = digit.repeat(64);
            let text = format!(
                "version https://git-lfs.github.com/spec/v1\noid sha256:{hash}\nsize {size}\n"
            );
            (text, Some(LfsFile { hash, size }))
        };
        let (first, first_file) = pointer("1", 10);
        let (second, second_file) = pointer("2", 5_000_000_000);
        test.commit("Start");
        test.write("data", &first);
        let lfs = |from: &Option<_>, to: &Option<_>| DiffContent::Lfs {
            from: from.clone(),
            to: to.clone(),
        };
        let content = |target: &DiffTarget| diff(&test, target).content;
        assert_eq!(content(&unstaged("data")), lfs(&None, &first_file));
        test.commit("Add a file");
        test.write("data", &second);
        assert_eq!(content(&unstaged("data")), lfs(&first_file, &second_file));
        // The other version is a usual file.
        test.write("data", "text\n");
        assert_eq!(content(&unstaged("data")), lfs(&first_file, &None));
        test.git(&["rm", "--force", "data"]);
        assert_eq!(content(&staged("data", None)), lfs(&first_file, &None));

        for text in [
            first.replace("v1", "v9"),
            first.replace("size 10", "size ten"),
            first.replace("sha256:1", "sha256:x"),
            first.replace("oid", "id"),
            format!("\n{first}"),
        ] {
            test.write("text", &text);
            assert_eq!(
                lines(&diff(&test, &unstaged("text"))).len(),
                text.lines().count()
            );
        }
    }

    #[test]
    fn a_conflict_is_compared_with_the_current_branch() {
        let test = TestRepository::new();
        test.write("both", "a\n");
        test.write("ours", "a\n");
        test.commit_file("theirs", "a\n", "Start");
        test.git(&["switch", "--create", "other"]);
        test.write("both", "theirs\n");
        fs::remove_file(root(&test).join("ours")).unwrap();
        test.commit_file("theirs", "theirs\n", "Other");
        test.git(&["switch", "main"]);
        test.write("both", "ours\n");
        test.write("ours", "ours\n");
        fs::remove_file(root(&test).join("theirs")).unwrap();
        test.commit("Main");
        let merge = test.repository().call(["merge", "other"]);
        assert!(merge.run(&Control::default()).is_err());

        let both = diff(&test, &unstaged("both"));
        assert_eq!(both.kind, ChangeKind::Modified);
        assert_eq!(
            lines(&both),
            [
                "+<<<<<<< HEAD",
                " ours",
                "+=======",
                "+theirs",
                "+>>>>>>> other"
            ]
        );
        assert!(lines(&diff(&test, &unstaged("ours"))).is_empty());
        let theirs = diff(&test, &unstaged("theirs"));
        assert_eq!(theirs.kind, ChangeKind::Added);
        assert_eq!(lines(&theirs), ["+theirs"]);
        let content = test.repository().content(Version::Index, Path::new("both"));
        assert_eq!(content.unwrap(), None);
    }

    #[test]
    fn reads_the_versions_of_a_file() {
        let test = TestRepository::new();
        let first = test.commit_file("folder/a \"b\"\t*", "commit\n", "Start");
        test.write("folder/a \"b\"\t*", "index\n");
        test.git(&["add", "."]);
        test.write("folder/a \"b\"\t*", b"\xff");
        symlink("missing", root(&test).join("link")).unwrap();
        let read = |version, path: &str| {
            let content = test.repository().content(version, Path::new(path));
            content.unwrap()
        };
        let path = "folder/a \"b\"\t*";
        assert_eq!(read(Version::Commit(first), path).unwrap(), b"commit\n");
        assert_eq!(read(Version::Index, path).unwrap(), b"index\n");
        assert_eq!(read(Version::WorkingTree, path).unwrap(), b"\xff");
        assert_eq!(read(Version::WorkingTree, "link").unwrap(), b"missing");
        for version in [Version::Commit(first), Version::Index, Version::WorkingTree] {
            for path in ["missing", "folder", "link/below", "folder/a*"] {
                assert_eq!(read(version, path), None, "{version:?} {path}");
            }
        }
        let unknown = "1".repeat(40).parse().unwrap();
        let content = test
            .repository()
            .content(Version::Commit(unknown), Path::new(path));
        assert!(matches!(content, Err(Error::Command { .. })));
    }
}
