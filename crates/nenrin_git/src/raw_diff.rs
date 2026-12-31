//! The difference of a file as Git prints it.
//!
//! The lines keep their original bytes. [`Repository::diff`] shows them to the
//! user, and [`Repository::partial_patch`] writes them to a patch.

use std::{
    ffi::OsString,
    hash::{DefaultHasher, Hash, Hasher as _},
    os::unix::ffi::OsStrExt as _,
    path::Path,
};

use crate::{
    ChangeKind, DiffOptions, DiffTarget, Error, Fingerprint, LfsFile, LineKind, Oid, Repository,
    git::Call,
};

/// The mode of a submodule.
const SUBMODULE_MODE: &str = "160000";
/// The start of the modes of regular files. Links and submodules differ.
const REGULAR_MODE_PREFIX: &str = "100";
/// The number of changed lines that a list shows. Nobody reviews more lines, and
/// each line needs memory for its text and its layout.
const MAX_CHANGED_LINES: usize = 20_000;
/// The number of bytes of a difference that this crate reads. The limit protects the
/// memory if a file has few but very long lines, such as generated code.
const MAX_LENGTH: usize = 8 * 1024 * 1024;
/// Arguments before the name of the command. The output then depends only on the
/// repository, and a path such as `a*.txt` means only itself.
const GLOBAL_ARGUMENTS: [&str; 3] = ["-c", "diff.suppressBlankEmpty=false", "--literal-pathspecs"];
const DIFF_ARGUMENTS: [&str; 8] = [
    "-p",
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
    "-M",
    "--submodule=short",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];
const SECTION_START: &[u8] = b"diff --git ";
const UNMERGED_START: &[u8] = b"* Unmerged path ";
const SUBMODULE_START: &[u8] = b"Subproject commit ";

/// The difference between two versions of a file.
#[derive(Debug, Default, Hash)]
pub(crate) struct RawDiff {
    /// The parts of the difference. If the file became a link, Git deletes the
    /// file in a first part, and adds the link in a second one. The list is empty
    /// if the versions are equal.
    pub sections: Vec<Section>,
    pub is_untracked: bool,
    /// Whether the file has a conflict.
    pub is_unmerged: bool,
    /// Whether the difference exceeds a limit. The sections are then incomplete.
    pub is_too_large: bool,
}

/// A part of a difference that Git can apply on its own.
#[derive(Debug, Default, Hash)]
pub(crate) struct Section {
    /// The mode of a file that exists only in the old version.
    pub deleted_mode: Option<String>,
    /// The mode of a file that exists only in the new version.
    pub added_mode: Option<String>,
    /// The mode of a file that exists in both versions with the same mode.
    common_mode: Option<String>,
    pub is_rename: bool,
    pub is_binary: bool,
    pub hunks: Vec<RawHunk>,
}

#[derive(Debug, Hash)]
pub(crate) struct RawHunk {
    /// The first line and the number of lines in the old version.
    pub old: (u32, u32),
    /// The first line and the number of lines in the new version.
    pub new: (u32, u32),
    pub heading: Vec<u8>,
    pub lines: Vec<RawLine>,
}

#[derive(Clone, Debug, Hash)]
pub(crate) struct RawLine {
    pub kind: LineKind,
    /// The content without the line feed.
    pub text: Vec<u8>,
    pub lacks_line_break: bool,
}

impl RawDiff {
    pub fn kind(&self) -> ChangeKind {
        match self.sections.as_slice() {
            _ if self.is_untracked => ChangeKind::Untracked,
            [_, _, ..] => ChangeKind::TypeChanged,
            [section] if section.added_mode.is_some() => ChangeKind::Added,
            [section] if section.deleted_mode.is_some() => ChangeKind::Deleted,
            [section] if section.is_rename => ChangeKind::Renamed,
            _ => ChangeKind::Modified,
        }
    }

    pub fn fingerprint(&self) -> Fingerprint {
        let mut hasher = DefaultHasher::new();
        self.hash(&mut hasher);
        Fingerprint(hasher.finish())
    }

    /// Returns the previous and the new commit if the path is a submodule.
    pub fn submodule(&self) -> Option<(Option<Oid>, Option<Oid>)> {
        let [section] = self.sections.as_slice() else {
            return None;
        };
        if section.mode() != Some(SUBMODULE_MODE) {
            return None;
        }
        let commit = |kind| {
            let mut lines = section.hunks.iter().flat_map(|hunk| &hunk.lines);
            let line = lines.find(|line| line.kind == kind)?;
            let text = std::str::from_utf8(line.text.strip_prefix(SUBMODULE_START)?).ok()?;
            // Git adds `-dirty` if the submodule has changes of its own.
            text.split('-').next()?.parse().ok()
        };
        Some((commit(LineKind::Removed), commit(LineKind::Added)))
    }

    /// Returns the previous and the new version if at least one of them is in Git LFS.
    pub fn lfs_files(&self) -> Option<(Option<LfsFile>, Option<LfsFile>)> {
        let [section] = self.sections.as_slice() else {
            return None;
        };
        let version = |other: LineKind| {
            let lines = section.hunks.iter().flat_map(|hunk| &hunk.lines);
            let lines = lines.filter(|line| line.kind != other);
            LfsFile::parse(lines.map(|line| line.text.as_slice()))
        };
        let (from, to) = (version(LineKind::Added), version(LineKind::Removed));
        (from.is_some() || to.is_some()).then_some((from, to))
    }

    /// Returns whether a part of the lines makes sense without the others.
    pub fn is_divisible(&self) -> bool {
        self.sections.len() == 1
            && self.sections.iter().all(|section| {
                // Git prints two different modes only for two regular files.
                section
                    .mode()
                    .is_none_or(|mode| mode.starts_with(REGULAR_MODE_PREFIX))
            })
    }
}

impl Section {
    fn mode(&self) -> Option<&str> {
        self.added_mode
            .as_ref()
            .or(self.deleted_mode.as_ref())
            .or(self.common_mode.as_ref())
            .map(String::as_str)
    }

    /// Adds a line of the output. Returns `None` if the format is unknown.
    fn read_line(&mut self, line: &[u8]) -> Option<()> {
        if line.starts_with(b"@@ ") {
            self.hunks.push(RawHunk::parse(line)?);
            return Some(());
        }
        let Some(hunk) = self.hunks.last_mut() else {
            self.read_header(line);
            return Some(());
        };
        let (&marker, text) = line.split_first()?;
        let kind = match marker {
            b' ' => LineKind::Context,
            b'+' => LineKind::Added,
            b'-' => LineKind::Removed,
            // Git explains that the previous line has no line break.
            b'\\' => {
                hunk.lines.last_mut()?.lacks_line_break = true;
                return Some(());
            }
            _ => return None,
        };
        hunk.lines.push(RawLine {
            kind,
            text: text.to_owned(),
            lacks_line_break: false,
        });
        Some(())
    }

    fn read_header(&mut self, line: &[u8]) {
        let line = String::from_utf8_lossy(line);
        if let Some(mode) = line.strip_prefix("new file mode ") {
            self.added_mode = Some(mode.to_owned());
        } else if let Some(mode) = line.strip_prefix("deleted file mode ") {
            self.deleted_mode = Some(mode.to_owned());
        } else if let Some(ids) = line.strip_prefix("index ") {
            self.common_mode = ids.split_once(' ').map(|(_, mode)| mode.to_owned());
        } else if line.starts_with("rename from ") {
            self.is_rename = true;
        } else if line.starts_with("Binary files ") {
            self.is_binary = true;
        }
    }
}

impl RawHunk {
    /// Reads a line such as `@@ -1,4 +1,5 @@ fn main() {`.
    fn parse(line: &[u8]) -> Option<Self> {
        let rest = line.strip_prefix(b"@@ -")?;
        let end = rest.windows(3).position(|bytes| bytes == b" @@")?;
        let (old, new) = std::str::from_utf8(&rest[..end]).ok()?.split_once(" +")?;
        let range = |text: &str| {
            let (start, count) = text.split_once(',').unwrap_or((text, "1"));
            Some((start.parse().ok()?, count.parse().ok()?))
        };
        let heading = &rest[end + 3..];
        Some(Self {
            old: range(old)?,
            new: range(new)?,
            heading: heading.strip_prefix(b" ").unwrap_or(heading).to_owned(),
            lines: Vec::new(),
        })
    }
}

impl Repository {
    /// Compares two versions of a file.
    pub(crate) fn raw_diff(
        &self,
        target: &DiffTarget,
        options: DiffOptions,
    ) -> Result<RawDiff, Error> {
        match target {
            DiffTarget::Unstaged { path } => self.unstaged_diff(path, options),
            DiffTarget::Staged { path, old_path } => read_diff(
                self.diff_call(["diff", "--cached"]),
                path,
                old_path.as_deref(),
                options,
            ),
            DiffTarget::Commit { id, path, old_path } => read_diff(
                self.diff_call(["diff-tree", "--root", "--no-commit-id"])
                    .args(["--diff-merges=first-parent", &id.to_string()]),
                path,
                old_path.as_deref(),
                options,
            ),
            DiffTarget::Commits {
                from,
                to,
                path,
                old_path,
            } => read_diff(
                self.diff_call(["diff-tree", &from.to_string(), &to.to_string()]),
                path,
                old_path.as_deref(),
                options,
            ),
        }
    }

    fn unstaged_diff(&self, path: &Path, options: DiffOptions) -> Result<RawDiff, Error> {
        // `--ours` has an effect only on files with a conflict.
        let diff = read_diff(self.diff_call(["diff", "--ours"]), path, None, options)?;
        // Git prints nothing for an untracked file and for an unchanged file.
        let has_old_version = !diff.sections.is_empty() || self.has_index_version(path)?;
        if has_old_version || self.root().join(path).symlink_metadata().is_err() {
            return Ok(diff);
        }
        // Git compares only files that the index contains. A temporary index
        // announces the file, so Git treats its content like that of all others.
        let folder = tempfile::tempdir()?;
        let index = folder.path().join("index");
        self.call(["--literal-pathspecs", "add", "--intent-to-add", "--force"])
            .args([OsString::from("--"), path.into()])
            .env("GIT_INDEX_FILE", &index)
            .output()?;
        let added = read_diff(
            self.diff_call(["diff"]).env("GIT_INDEX_FILE", &index),
            path,
            None,
            options,
        )?;
        Ok(RawDiff {
            is_untracked: !diff.is_unmerged,
            is_unmerged: diff.is_unmerged,
            ..added
        })
    }

    /// Returns whether the index contains a file or a submodule that
    /// `git diff --ours` compares.
    fn has_index_version(&self, path: &Path) -> Result<bool, Error> {
        let list = self
            .call(["--literal-pathspecs", "ls-files", "--stage", "-z", "--"])
            .args([path])
            .output()?;
        // The other stages contain the common version and the version of the other
        // branch.
        let ends = ["0", "2"].map(|stage| [stage.as_bytes(), b"\t", path_bytes(path)].concat());
        Ok(list
            .split(|byte| *byte == 0)
            .any(|entry| ends.iter().any(|end| entry.ends_with(end))))
    }

    /// Returns the file in the index. A file with a conflict has no single
    /// version.
    pub(crate) fn index_blob(&self, path: &Path) -> Result<Option<Oid>, Error> {
        let list = self
            .call(["--literal-pathspecs", "ls-files", "--stage", "-z", "--"])
            .args([path])
            .output()?;
        Ok(find_blob(&list, path))
    }

    /// Returns the file in a commit.
    pub(crate) fn commit_blob(&self, commit: Oid, path: &Path) -> Result<Option<Oid>, Error> {
        let list = self
            .call(["--literal-pathspecs", "ls-tree", "--full-tree", "-z"])
            .args([&commit.to_string(), "--"])
            .args([path])
            .output()?;
        Ok(find_blob(&list, path))
    }

    fn diff_call<const COUNT: usize>(&self, command: [&str; COUNT]) -> Call<'_> {
        self.call(GLOBAL_ARGUMENTS).args(command)
    }
}

/// Finds a file in the output of `git ls-files --stage` or `git ls-tree`. The
/// output also contains other files if the path is a folder.
fn find_blob(list: &[u8], path: &Path) -> Option<Oid> {
    list.split(|byte| *byte == 0).find_map(|entry| {
        let tab = entry.iter().position(|byte| *byte == b'\t')?;
        let (description, name) = (&entry[..tab], &entry[tab + 1..]);
        if name != path_bytes(path) {
            return None;
        }
        // The fields are the mode, the hash, and the stage in the index. In a
        // tree, they are the mode, the type, and the hash.
        match std::str::from_utf8(description)
            .ok()?
            .split(' ')
            .collect::<Vec<_>>()[..]
        {
            [mode, id, "0"] if mode != SUBMODULE_MODE => id.parse().ok(),
            [_, "blob", id] => id.parse().ok(),
            _ => None,
        }
    })
}

/// Runs `call` for one file, and reads the difference.
fn read_diff(
    call: Call<'_>,
    path: &Path,
    old_path: Option<&Path>,
    options: DiffOptions,
) -> Result<RawDiff, Error> {
    let call = call
        .args(DIFF_ARGUMENTS)
        .args([format!("--unified={}", options.context)])
        .args(options.ignores_spaces.then_some("--ignore-all-space"))
        .args(["--"])
        .args([path])
        .args(old_path);
    let command = call.display();
    let output = call.output_up_to(MAX_LENGTH)?;
    parse(&output, path, old_path).ok_or(Error::UnknownOutput { command })
}

/// Reads the difference of one file. Returns `None` if the format is unknown.
fn parse(output: &[u8], path: &Path, old_path: Option<&Path>) -> Option<RawDiff> {
    let is_cut = output.len() > MAX_LENGTH;
    let output = if is_cut {
        // The last line is not complete.
        &output[..output
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |end| end + 1)]
    } else {
        output
    };
    // Git shows a rename as two files if their contents are too different.
    let renamed = old_path.map(|old_path| parse_sections(output, old_path, path));
    let sections = match renamed {
        Some(sections) if sections.as_ref()?.is_empty() => parse_sections(output, path, path)?,
        Some(sections) => sections?,
        None => parse_sections(output, path, path)?,
    };
    let changed_lines = sections
        .iter()
        .flat_map(|section| &section.hunks)
        .flat_map(|hunk| &hunk.lines)
        .filter(|line| line.kind != LineKind::Context)
        .count();
    Some(RawDiff {
        is_unmerged: lines(output).any(|line| line.starts_with(UNMERGED_START)),
        is_too_large: is_cut || changed_lines > MAX_CHANGED_LINES,
        is_untracked: false,
        sections,
    })
}

/// Reads the sections that compare `old_path` with `path`. The output also
/// contains other files if one of the paths is a folder in the other version.
fn parse_sections(output: &[u8], old_path: &Path, path: &Path) -> Option<Vec<Section>> {
    let header = section_header(old_path, path);
    let mut sections = Vec::new();
    let mut is_wanted = false;
    for line in lines(output) {
        if line.starts_with(SECTION_START) || line.starts_with(UNMERGED_START) {
            is_wanted = line == header;
            if is_wanted {
                sections.push(Section::default());
            }
        } else if is_wanted {
            sections.last_mut()?.read_line(line)?;
        }
    }
    Some(sections)
}

fn lines(output: &[u8]) -> impl Iterator<Item = &[u8]> {
    output
        .split_inclusive(|byte| *byte == b'\n')
        .map(|line| line.strip_suffix(b"\n").unwrap_or(line))
}

/// Returns the bytes of a path without the slash that Git adds to the path of an
/// untracked repository.
fn path_bytes(path: &Path) -> &[u8] {
    let bytes = path.as_os_str().as_bytes();
    bytes.strip_suffix(b"/").unwrap_or(bytes)
}

/// Returns the first line of a section.
pub(crate) fn section_header(old_path: &Path, path: &Path) -> Vec<u8> {
    [
        SECTION_START,
        &quoted("a/", old_path),
        b" ",
        &quoted("b/", path),
    ]
    .concat()
}

/// Returns a path in the form that Git prints and reads. Git writes special
/// characters like a string in C.
pub(crate) fn quoted(prefix: &str, path: &Path) -> Vec<u8> {
    let bytes = [prefix.as_bytes(), path_bytes(path)].concat();
    let is_special = |byte: &u8| byte.is_ascii_control() || matches!(byte, b'"' | b'\\');
    if !bytes.iter().any(is_special) {
        return bytes;
    }
    let mut text = vec![b'"'];
    for byte in bytes {
        let letter = match byte {
            0x07 => b'a',
            0x08 => b'b',
            b'\t' => b't',
            b'\n' => b'n',
            0x0b => b'v',
            0x0c => b'f',
            b'\r' => b'r',
            b'"' | b'\\' => byte,
            _ if byte.is_ascii_control() => {
                text.extend_from_slice(format!("\\{byte:03o}").as_bytes());
                continue;
            }
            _ => {
                text.push(byte);
                continue;
            }
        };
        text.extend([b'\\', letter]);
    }
    text.push(b'"');
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_has_quotes_only_where_necessary() {
        let quoted = |path: &str| String::from_utf8(quoted("a/", Path::new(path))).unwrap();
        assert_eq!(quoted("src/with space.rs"), "a/src/with space.rs");
        assert_eq!(quoted("設定.txt"), "a/設定.txt");
        assert_eq!(quoted("a\"b\\c\td"), r#""a/a\"b\\c\td""#);
        assert_eq!(quoted("\u{1}\u{7f}"), r#""a/\001\177""#);
    }

    #[test]
    fn reads_the_header_of_a_hunk() {
        let hunk = RawHunk::parse(b"@@ -3 +4,0 @@ fn main() { @@").unwrap();
        assert_eq!((hunk.old, hunk.new), ((3, 1), (4, 0)));
        assert_eq!(hunk.heading, b"fn main() { @@");
        assert_eq!(RawHunk::parse(b"@@ -1,2 @@").map(|hunk| hunk.old), None);
    }

    #[test]
    fn an_output_can_end_in_the_middle_of_a_line() {
        let start = b"diff --git a/f b/f\n@@ -1,2 +1 @@\n-a\n-";
        for rest in ["", "\n@", "\n+", "\n+a\n"] {
            let line = "x".repeat(MAX_LENGTH);
            let output = [start, line.as_bytes(), rest.as_bytes()].concat();
            let diff = parse(&output, Path::new("f"), None).unwrap();
            assert!(diff.is_too_large);
            assert_eq!(diff.sections[0].hunks.len(), 1);
        }
    }

    #[test]
    fn an_unknown_line_is_an_error() {
        let output = b"diff --git a/f b/f\n@@ -1 +1 @@\n?a\n";
        assert!(parse(output, Path::new("f"), None).is_none());
    }
}
