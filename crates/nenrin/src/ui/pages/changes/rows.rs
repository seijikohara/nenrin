//! The rows of the list, and the paths that a command changes.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use nenrin_git::{Change, ChangeKind, Operation, PatchTarget};

use crate::format;

/// A group of files in the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    /// Files that need a decision of the user.
    Conflicts,
    /// Changes in the next commit.
    Staged,
    /// All other changes.
    Unstaged,
}

/// The identity of a file in the list. A file with staged and unstaged changes
/// appears in both sections.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub section: Section,
    pub path: PathBuf,
}

/// A row of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Section { section: Section, count: usize },
    File(FileRow),
}

/// A changed file in one section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRow {
    pub key: Key,
    pub mark: Mark,
    /// The path before a rename or a copy.
    pub old_path: Option<PathBuf>,
}

/// How a file changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Conflict,
    Change(ChangeKind),
}

impl Section {
    const ALL: [Self; 3] = [Self::Conflicts, Self::Staged, Self::Unstaged];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Conflicts => "Conflicts",
            Self::Staged => "Staged",
            Self::Unstaged => "Changes",
        }
    }

    /// Returns how a file appears in this section.
    fn mark(self, change: &Change) -> Option<Mark> {
        match self {
            Self::Conflicts => change.conflict.map(|_| Mark::Conflict),
            _ if change.conflict.is_some() => None,
            Self::Staged => change.staged.map(Mark::Change),
            Self::Unstaged => change.unstaged.map(Mark::Change),
        }
    }
}

impl Mark {
    pub const fn letter(self) -> &'static str {
        match self {
            Self::Conflict => "!",
            Self::Change(kind) => format::change_letter(kind),
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Conflict => "Conflict",
            Self::Change(kind) => format::change_name(kind),
        }
    }
}

impl Row {
    pub fn file(&self) -> Option<&FileRow> {
        match self {
            Self::File(file) => Some(file),
            Self::Section { .. } => None,
        }
    }
}

impl FileRow {
    /// Returns all paths that belong to the change. Git treats a rename as a
    /// deleted file and a new file.
    fn paths(&self) -> impl Iterator<Item = PathBuf> {
        let is_renamed = self.mark == Mark::Change(ChangeKind::Renamed);
        let old_path = self.old_path.clone().filter(|_| is_renamed);
        [Some(self.key.path.clone()), old_path]
            .into_iter()
            .flatten()
    }
}

/// Returns the rows of all files whose path contains `filter`, regardless of
/// upper case and lower case. A section without files has no row.
pub fn rows(changes: &[Change], filter: &str) -> Vec<Row> {
    let filter = filter.trim().to_lowercase();
    let is_visible =
        |path: &Path| filter.is_empty() || path.to_string_lossy().to_lowercase().contains(&filter);
    let mut rows = Vec::new();
    for section in Section::ALL {
        let files: Vec<Row> = changes
            .iter()
            .filter(|change| is_visible(&change.path))
            .filter_map(|change| {
                let mark = section.mark(change)?;
                Some(Row::File(FileRow {
                    key: Key {
                        section,
                        path: change.path.clone(),
                    },
                    mark,
                    old_path: change.old_path.clone(),
                }))
            })
            .collect();
        if !files.is_empty() {
            rows.push(Row::Section {
                section,
                count: files.len(),
            });
            rows.extend(files);
        }
    }
    rows
}

/// Returns the paths of the files in one section for an operation.
pub fn paths<'a>(files: impl IntoIterator<Item = &'a FileRow>, section: Section) -> Vec<PathBuf> {
    files
        .into_iter()
        .filter(|file| file.key.section == section)
        .flat_map(FileRow::paths)
        .collect()
}

/// Returns the files that a successful operation can move to another section.
pub fn moved_files(operation: &Operation) -> Vec<Key> {
    let (section, paths) = match operation {
        Operation::Stage { paths } => (Section::Unstaged, paths.as_slice()),
        Operation::Unstage { paths } => (Section::Staged, paths.as_slice()),
        Operation::Resolve { paths, .. } => (Section::Conflicts, paths.as_slice()),
        Operation::ApplyLines { target, path, .. } => {
            let section = match target {
                PatchTarget::Stage => Section::Unstaged,
                PatchTarget::Unstage => Section::Staged,
                PatchTarget::Discard => return Vec::new(),
            };
            (section, std::slice::from_ref(path))
        }
        _ => return Vec::new(),
    };
    let paths = paths.iter().cloned();
    paths.map(|path| Key { section, path }).collect()
}

/// Returns a function that finds the key of a file after it moved to another section. A
/// file without a change keeps its key.
pub fn present_keys(order: &[Key]) -> impl Fn(&Key) -> Key {
    let known: HashSet<&Key> = order.iter().collect();
    let paths: HashMap<&Path, &Key> = order.iter().map(|key| (&*key.path, key)).collect();
    move |key| {
        let moved = paths.get(&*key.path).filter(|_| !known.contains(key));
        moved.copied().unwrap_or(key).clone()
    }
}

/// Finds the row to select after the user moved the file at the cursor to another section:
/// the next row of the same section, or the previous one. The user can therefore stage
/// one file after another.
pub fn successor(previous: &[Key], order: &[Key], cursor: &Key) -> Option<Key> {
    let position = previous.iter().position(|key| key == cursor)?;
    let known: HashSet<&Key> = order.iter().collect();
    let (before, after) = previous.split_at(position);
    after
        .iter()
        .chain(before.iter().rev())
        .find(|key| key.section == cursor.section && known.contains(key))
        .cloned()
}

#[cfg(test)]
mod tests {
    use nenrin_git::testing::TestRepository;

    use super::*;

    fn texts(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|row| match row {
                Row::Section { section, count } => format!("[{}] {count}", section.label()),
                Row::File(file) => format!("{} {}", file.mark.letter(), file.key.path.display()),
            })
            .collect()
    }

    fn files(rows: &[Row]) -> Vec<&FileRow> {
        rows.iter().filter_map(Row::file).collect()
    }

    /// Returns a repository with a staged rename, a file with two changes, and
    /// an untracked file.
    fn repository() -> TestRepository {
        let test = TestRepository::new();
        test.write("src/both.rs", "one\n");
        test.commit_file("old.txt", "text\nmore\nlines\n", "Add files");
        test.git(&["mv", "old.txt", "new.txt"]);
        test.write("src/both.rs", "two\n");
        test.git(&["add", "src/both.rs"]);
        test.write("src/both.rs", "three\n");
        test.write("Notes.md", "note\n");
        test
    }

    #[test]
    fn a_file_with_two_changes_is_in_both_sections() {
        let test = repository();
        let changes = test.repository().status().unwrap().changes;
        assert_eq!(
            texts(&rows(&changes, "")),
            [
                "[Staged] 2",
                "R new.txt",
                "M src/both.rs",
                "[Changes] 2",
                "U Notes.md",
                "M src/both.rs",
            ]
        );
    }

    #[test]
    fn the_filter_finds_a_part_of_the_path() {
        let test = repository();
        let changes = test.repository().status().unwrap().changes;
        assert_eq!(
            texts(&rows(&changes, " notes ")),
            ["[Changes] 1", "U Notes.md"]
        );
        assert_eq!(rows(&changes, "SRC/").len(), 4);
        assert!(rows(&changes, "missing").is_empty());
    }

    #[test]
    fn a_rename_has_two_paths() {
        let test = repository();
        let changes = test.repository().status().unwrap().changes;
        let rows = rows(&changes, "");
        let paths = |section| paths(files(&rows), section);
        assert_eq!(
            paths(Section::Staged),
            ["new.txt", "old.txt", "src/both.rs"].map(PathBuf::from)
        );
        assert_eq!(
            paths(Section::Unstaged),
            ["Notes.md", "src/both.rs"].map(PathBuf::from)
        );
    }

    #[test]
    fn a_conflict_is_only_in_its_own_section() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Add a file");
        test.git(&["switch", "--create", "feature"]);
        test.commit_file("a.txt", "two\n", "Change on the branch");
        test.git(&["switch", "main"]);
        test.commit_file("a.txt", "three\n", "Change on main");
        test.repository()
            .perform(
                &nenrin_git::Operation::Merge {
                    source: "feature".to_owned(),
                    mode: nenrin_git::MergeMode::Automatic,
                    head: test.repository().head().unwrap(),
                },
                &nenrin_git::Control::default(),
            )
            .result
            .unwrap();
        let changes = test.repository().status().unwrap().changes;
        assert_eq!(texts(&rows(&changes, "")), ["[Conflicts] 1", "! a.txt"]);
    }

    #[test]
    fn the_successor_is_in_the_same_section() {
        let key = |section, path: &str| Key {
            section,
            path: path.into(),
        };
        let unstaged = |path| key(Section::Unstaged, path);
        let previous = [
            key(Section::Staged, "s"),
            unstaged("a"),
            unstaged("b"),
            unstaged("c"),
        ];
        let after_b = [
            key(Section::Staged, "b"),
            key(Section::Staged, "s"),
            unstaged("a"),
            unstaged("c"),
        ];
        let next = |order: &[Key], cursor| successor(&previous, order, &unstaged(cursor));
        assert_eq!(next(&after_b, "b"), Some(unstaged("c")));
        assert_eq!(
            next(&[unstaged("a"), unstaged("b")], "c"),
            Some(unstaged("b"))
        );
        assert_eq!(next(&[key(Section::Staged, "s")], "a"), None);
        assert_eq!(next(&after_b, "missing"), None);
    }
}
