//! Patches that contain only a part of a difference.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use crate::{
    ChangeKind, DiffOptions, DiffTarget, Error, Fingerprint, LineKind, PatchTarget, Repository,
    git::path_from_bytes,
    raw_diff::{RawDiff, RawHunk, RawLine, Section, quoted, section_header},
    seen::Difference,
};

/// The end of the text of a line if its line break is CRLF. Git separates the lines at
/// the line feed.
const CARRIAGE_RETURN: &[u8] = b"\r";

/// The changed lines that a partial operation includes.
///
/// A line is identified by the index of its hunk and its index in the hunk, as in
/// the result of [`Repository::diff`] with the default options. Unchanged lines
/// have no effect.
pub type LineSelection = BTreeSet<(usize, usize)>;

impl Repository {
    /// Creates a patch with the selected lines of the unstaged or the staged
    /// changes of a file.
    ///
    /// For [`PatchTarget::Stage`], the patch applies to the index. For
    /// [`PatchTarget::Unstage`], it applies to the index through
    /// `git apply --reverse`. For [`PatchTarget::Discard`], it applies to the
    /// working tree through `git apply --reverse`.
    ///
    /// The patch never contains a rename or a change of the permission, because
    /// both do not belong to a line.
    ///
    /// Returns `None` if the selection contains no changed line.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Outdated`] if `fingerprint` belongs to another difference. The
    /// numbers in the selection would then mean other lines.
    ///
    /// Returns [`Error::NotPossible`] in these cases:
    ///
    /// - The file has a conflict, and the target is [`PatchTarget::Stage`].
    /// - The difference is [too large](crate::DiffContent::TooLarge).
    /// - A selected line does not exist.
    /// - The selection contains only a part of a link.
    pub(crate) fn partial_patch(
        &self,
        target: PatchTarget,
        path: &Path,
        selection: &LineSelection,
        fingerprint: Fingerprint,
    ) -> Result<Option<Vec<u8>>, Error> {
        let diff = self.diff_for(target, path)?;
        if diff.fingerprint() != fingerprint {
            let difference = Difference {
                explanation: format!(
                    "The changes in {} differ from the ones that Nenrin read",
                    path.display()
                ),
                subject: "the lines",
            };
            return Err(difference.into_error());
        }
        if diff.is_unmerged && target == PatchTarget::Stage {
            return Err(Error::NotPossible(format!(
                "Resolve the conflicts in {} before you stage individual lines",
                path.display()
            )));
        }
        if diff.is_too_large {
            return Err(Error::NotPossible(format!(
                "{} has too many changes for a selection of lines",
                path.display()
            )));
        }
        if diff.lfs_files().is_some() {
            // The lines belong to the pointer. A part of them would name no content.
            return Err(Error::NotPossible(format!(
                "{} is in Git LFS. Stage or discard the whole file",
                path.display()
            )));
        }
        // `git apply` compares the unselected lines with the current version. It
        // is the old version for a new change, and the new version for a reversal.
        let current = match target {
            PatchTarget::Stage => LineKind::Removed,
            PatchTarget::Unstage | PatchTarget::Discard => LineKind::Added,
        };
        create_patch(&diff, path, selection, current)
    }

    /// Reads the difference in which the user selects lines.
    fn diff_for(&self, target: PatchTarget, path: &Path) -> Result<RawDiff, Error> {
        match target {
            PatchTarget::Stage | PatchTarget::Discard => {
                let path = path.to_owned();
                self.raw_diff(&DiffTarget::Unstaged { path }, DiffOptions::default())
            }
            PatchTarget::Unstage => self.staged_diff(path),
        }
    }

    /// Compares the current commit with the index. Finds the previous path of a
    /// renamed file.
    fn staged_diff(&self, path: &Path) -> Result<RawDiff, Error> {
        let diff = |old_path| {
            let path = path.to_owned();
            self.raw_diff(
                &DiffTarget::Staged { path, old_path },
                DiffOptions::default(),
            )
        };
        let without_rename = diff(None)?;
        if without_rename.kind() != ChangeKind::Added {
            return Ok(without_rename);
        }
        match self.staged_old_path(path)? {
            Some(old_path) => diff(Some(old_path)),
            None => Ok(without_rename),
        }
    }

    fn staged_old_path(&self, path: &Path) -> Result<Option<PathBuf>, Error> {
        let renames = self
            .call(["diff", "--cached", "-M", "--diff-filter=R"])
            .args(["--name-status", "-z"])
            .output()?;
        // Each rename consists of the similarity, the old path, and the new path.
        let fields: Vec<&[u8]> = renames.split(|byte| *byte == 0).collect();
        Ok(fields
            .as_chunks::<3>()
            .0
            .iter()
            .find(|[_, _, new_path]| path_from_bytes(new_path) == path)
            .map(|[_, old_path, _]| path_from_bytes(old_path)))
    }
}

/// Writes the selected lines of a difference. The lines of the kind `current` are
/// in the version that the patch applies to.
fn create_patch(
    diff: &RawDiff,
    path: &Path,
    selection: &LineSelection,
    current: LineKind,
) -> Result<Option<Vec<u8>>, Error> {
    let hunks: Vec<&RawHunk> = diff
        .sections
        .iter()
        .flat_map(|section| &section.hunks)
        .collect();
    let mut selected_count = 0;
    for &(hunk, line) in selection {
        let line = hunks.get(hunk).and_then(|hunk| hunk.lines.get(line));
        let line = line.ok_or_else(|| {
            Error::NotPossible(format!(
                "The changes in {} do not contain a selected line",
                path.display()
            ))
        })?;
        selected_count += usize::from(line.kind != LineKind::Context);
    }
    if selected_count == 0 {
        return Ok(None);
    }
    let changed_lines = hunks.iter().flat_map(|hunk| &hunk.lines);
    let changed_count = changed_lines
        .filter(|line| line.kind != LineKind::Context)
        .count();
    if selected_count < changed_count && !diff.is_divisible() {
        return Err(Error::NotPossible(format!(
            "{} is not a text file in both versions. Select all of its lines",
            path.display()
        )));
    }

    let mut patch = Vec::new();
    let mut first_hunk = 0;
    for section in &diff.sections {
        write_section(&mut patch, path, section, current, |hunk, line| {
            selection.contains(&(first_hunk + hunk, line))
        });
        first_hunk += section.hunks.len();
    }
    Ok(Some(patch))
}

fn write_section(
    patch: &mut Vec<u8>,
    path: &Path,
    section: &Section,
    current: LineKind,
    is_selected: impl Fn(usize, usize) -> bool,
) {
    let mut body = Vec::new();
    // The numbers of lines of both versions before the current hunk differ by the
    // changes of the previous hunks.
    let (mut old_total, mut new_total) = (0, 0);
    for (index, hunk) in section.hunks.iter().enumerate() {
        let lines = select_lines(&hunk.lines, current, |line| is_selected(index, line));
        if lines.iter().all(|line| line.kind == LineKind::Context) {
            continue;
        }
        let count = |other: LineKind| lines.iter().filter(|line| line.kind != other).count();
        let (old_count, new_count) = (count(LineKind::Added), count(LineKind::Removed));
        let (old_before, new_before) = if current == LineKind::Removed {
            let before = lines_before(hunk.old);
            (before, before + new_total - old_total)
        } else {
            let before = lines_before(hunk.new);
            (before + old_total - new_total, before)
        };
        body.extend_from_slice(
            format!(
                "@@ -{},{old_count} +{},{new_count} @@\n",
                first_line(old_before, old_count),
                first_line(new_before, new_count),
            )
            .as_bytes(),
        );
        for line in &lines {
            write_line(&mut body, line);
        }
        old_total += old_count;
        new_total += new_count;
    }

    // A part of a new or a deleted file remains, so the file exists in both
    // versions of the patch.
    let added_mode = section.added_mode.as_ref().filter(|_| old_total == 0);
    let deleted_mode = section.deleted_mode.as_ref().filter(|_| new_total == 0);
    patch.extend(section_header(path, path));
    patch.push(b'\n');
    if let Some(mode) = added_mode {
        patch.extend_from_slice(format!("new file mode {mode}\n").as_bytes());
    }
    if let Some(mode) = deleted_mode {
        patch.extend_from_slice(format!("deleted file mode {mode}\n").as_bytes());
    }
    if !body.is_empty() {
        write_name(
            patch,
            "---",
            added_mode.is_none().then(|| quoted("a/", path)),
        );
        write_name(
            patch,
            "+++",
            deleted_mode.is_none().then(|| quoted("b/", path)),
        );
        patch.append(&mut body);
    }
}

/// Returns the number of lines before a range from the header of a hunk.
fn lines_before((start, count): (u32, u32)) -> usize {
    // An empty range starts at the line before it.
    let before = if count == 0 { start } else { start - 1 };
    before as usize
}

fn first_line(before: usize, count: usize) -> usize {
    before + usize::from(count > 0)
}

fn write_name(patch: &mut Vec<u8>, marker: &str, name: Option<Vec<u8>>) {
    patch.extend_from_slice(marker.as_bytes());
    patch.push(b' ');
    match name {
        Some(name) => {
            patch.extend_from_slice(&name);
            // The tab shows the end of a name with spaces.
            patch.push(b'\t');
        }
        None => patch.extend_from_slice(b"/dev/null"),
    }
    patch.push(b'\n');
}

fn write_line(patch: &mut Vec<u8>, line: &RawLine) {
    patch.push(match line.kind {
        LineKind::Context => b' ',
        LineKind::Added => b'+',
        LineKind::Removed => b'-',
    });
    patch.extend_from_slice(&line.text);
    patch.push(b'\n');
    if line.lacks_line_break {
        patch.extend_from_slice(b"\\ No newline at end of file\n");
    }
}

/// Reduces a hunk to the selected changes.
///
/// An unselected line of the kind `current` stays as an unchanged line. An
/// unselected line of the other kind disappears.
fn select_lines(
    lines: &[RawLine],
    current: LineKind,
    is_selected: impl Fn(usize) -> bool,
) -> Vec<RawLine> {
    let mut result = Vec::new();
    let mut start = 0;
    for block in lines
        .chunk_by(|line, next| (line.kind == LineKind::Context) == (next.kind == LineKind::Context))
    {
        let block_lines = block.iter().zip(start..);
        start += block.len();
        if block[0].kind == LineKind::Context {
            result.extend_from_slice(block);
            continue;
        }
        let (current_lines, other_lines): (Vec<_>, Vec<_>) =
            block_lines.partition(|(line, _)| line.kind == current);
        let replaced: Vec<usize> = (0..current_lines.len())
            .filter(|position| is_selected(current_lines[*position].1))
            .collect();
        // A replacement takes the place of the line that it replaces, so the order
        // stays correct next to unselected lines. Without a replaced line, the old
        // version of a line comes before the new version.
        let own_side = usize::from(current == LineKind::Removed);
        let mut replacements = other_lines
            .into_iter()
            .enumerate()
            .filter(|(_, (_, index))| is_selected(*index))
            .enumerate()
            .map(|(number, (position, (line, _)))| {
                let place = match replaced.get(number).or(replaced.last()) {
                    Some(position) => position + 1,
                    None => (position + own_side).min(current_lines.len()),
                };
                (place, line)
            })
            .peekable();
        for (position, (line, index)) in current_lines.iter().enumerate() {
            while let Some((_, line)) = replacements.next_if(|(place, _)| *place == position) {
                result.push(line.clone());
            }
            let kind = if is_selected(*index) {
                current
            } else {
                LineKind::Context
            };
            result.push(RawLine {
                kind,
                ..(*line).clone()
            });
        }
        result.extend(replacements.map(|(_, line)| line.clone()));
    }
    add_line_breaks(result, lines, current)
}

/// Adds the line break to a last line that has other lines after it in the result
/// of the patch. `original` contains all lines of the hunk.
fn add_line_breaks(lines: Vec<RawLine>, original: &[RawLine], current: LineKind) -> Vec<RawLine> {
    let added = match current {
        LineKind::Added => LineKind::Removed,
        _ => LineKind::Added,
    };
    let last = lines.iter().rposition(|line| line.kind != current);
    // The new line break is the same as the one of a line near it. The lines that stay
    // in the file come first.
    let staying = lines.iter().filter(|line| line.kind != current);
    let has_carriage_return = staying
        .rev()
        .chain(original.iter().rev())
        .find(|line| !line.lacks_line_break)
        .is_some_and(|line| line.text.ends_with(CARRIAGE_RETURN));
    let mut result = Vec::with_capacity(lines.len() + 1);
    for (index, line) in lines.into_iter().enumerate() {
        let needs_line_break = line.lacks_line_break && line.kind != current && Some(index) != last;
        if !needs_line_break {
            result.push(line);
            continue;
        }
        let mut text = line.text.clone();
        if has_carriage_return && !text.ends_with(CARRIAGE_RETURN) {
            text.extend_from_slice(CARRIAGE_RETURN);
        }
        if line.kind == LineKind::Context {
            result.push(RawLine {
                kind: current,
                ..line
            });
        }
        result.push(RawLine {
            kind: added,
            text,
            lacks_line_break: false,
        });
    }
    result
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt as _, os::unix::fs::symlink};

    use super::*;
    use crate::{Control, DiffContent, Version, testing::TestRepository};

    /// Returns the positions of the changed lines whose marker and text are in
    /// `wanted`, such as `+new line`.
    fn select(
        test: &TestRepository,
        target: PatchTarget,
        path: &str,
        wanted: &[&str],
    ) -> LineSelection {
        let selection: LineSelection = changed_lines(test, target, path, None)
            .into_iter()
            .filter(|(_, line)| wanted.contains(&line.as_str()))
            .map(|(position, _)| position)
            .collect();
        assert_eq!(selection.len(), wanted.len(), "{wanted:?}");
        selection
    }

    /// Lists the changed lines that the user sees.
    fn changed_lines(
        test: &TestRepository,
        target: PatchTarget,
        path: &str,
        old_path: Option<&str>,
    ) -> Vec<((usize, usize), String)> {
        let path = path.into();
        let target = match target {
            PatchTarget::Unstage => DiffTarget::Staged {
                path,
                old_path: old_path.map(Into::into),
            },
            _ => DiffTarget::Unstaged { path },
        };
        let diff = test.repository().diff(&target, DiffOptions::default());
        let DiffContent::Text(hunks) = diff.unwrap().content else {
            panic!("{target:?} is not a text");
        };
        let lines = hunks.iter().enumerate().flat_map(|(index, hunk)| {
            let lines = hunk.lines.iter().enumerate();
            lines.map(move |(line_index, line)| ((index, line_index), line))
        });
        lines
            .filter_map(|(position, line)| {
                let marker = match line.kind {
                    LineKind::Context => return None,
                    LineKind::Added => '+',
                    LineKind::Removed => '-',
                };
                Some((position, format!("{marker}{}", line.text)))
            })
            .collect()
    }

    fn all_lines(test: &TestRepository, target: PatchTarget, path: &str) -> LineSelection {
        let lines = changed_lines(test, target, path, None);
        lines.into_iter().map(|(position, _)| position).collect()
    }

    /// Creates a patch from the difference that the user sees now.
    fn partial_patch(
        test: &TestRepository,
        target: PatchTarget,
        path: &str,
        selection: &LineSelection,
    ) -> Result<Option<Vec<u8>>, Error> {
        let (repository, path) = (test.repository(), Path::new(path));
        let fingerprint = repository.diff_for(target, path)?.fingerprint();
        repository.partial_patch(target, path, selection, fingerprint)
    }

    /// Applies the patch in the way that its documentation describes.
    fn apply(test: &TestRepository, target: PatchTarget, path: &str, selection: &LineSelection) {
        let repository = test.repository();
        let patch = partial_patch(test, target, path, selection);
        let patch = patch.unwrap().expect("a patch");
        let arguments: &[&str] = match target {
            PatchTarget::Stage => &["--cached"],
            PatchTarget::Unstage => &["--cached", "--reverse"],
            PatchTarget::Discard => &["--reverse"],
        };
        let result = repository
            .call(["apply", "--whitespace=nowarn"])
            .args(arguments)
            .input(patch.clone())
            .run(&Control::default());
        if let Err(error) = result {
            panic!("{error}\n{}", String::from_utf8_lossy(&patch));
        }
    }

    fn apply_lines(test: &TestRepository, target: PatchTarget, path: &str, wanted: &[&str]) {
        apply(test, target, path, &select(test, target, path, wanted));
    }

    fn index(test: &TestRepository, path: &str) -> Option<String> {
        let content = test.repository().content(Version::Index, Path::new(path));
        content
            .unwrap()
            .map(|content| String::from_utf8(content).unwrap())
    }

    /// Creates a repository with the committed content `old` and the content `new`
    /// in the working tree.
    fn changed_file(old: &str, new: &str) -> TestRepository {
        let test = TestRepository::new();
        test.commit_file("file", old, "Start");
        test.write("file", new);
        test
    }

    #[test]
    fn stages_individual_lines() {
        let test = changed_file("a\nb\nc\n", "a\nB\nc\nd\n");
        apply_lines(&test, PatchTarget::Stage, "file", &["+d"]);
        assert_eq!(index(&test, "file").unwrap(), "a\nb\nc\nd\n");
        apply_lines(&test, PatchTarget::Stage, "file", &["-b"]);
        assert_eq!(index(&test, "file").unwrap(), "a\nc\nd\n");
        assert_eq!(test.read("file").unwrap(), "a\nB\nc\nd\n");
    }

    #[test]
    fn a_replacement_stays_at_its_place() {
        for (wanted, expected) in [
            (["-a", "+A"], "A\nb\nc\n"),
            (["-b", "+B"], "a\nB\nc\n"),
            (["-c", "+C"], "a\nb\nC\n"),
        ] {
            let test = changed_file("a\nb\nc\n", "A\nB\nC\n");
            apply_lines(&test, PatchTarget::Stage, "file", &wanted);
            assert_eq!(index(&test, "file").unwrap(), expected);
        }
    }

    #[test]
    fn unstages_individual_lines() {
        let test = changed_file("a\nb\nc\n", "A\nB\nc\nd\n");
        test.git(&["add", "."]);
        apply_lines(&test, PatchTarget::Unstage, "file", &["-a", "+A"]);
        assert_eq!(index(&test, "file").unwrap(), "a\nB\nc\nd\n");
        apply_lines(&test, PatchTarget::Unstage, "file", &["+d"]);
        assert_eq!(index(&test, "file").unwrap(), "a\nB\nc\n");
        apply_lines(&test, PatchTarget::Unstage, "file", &["-b"]);
        assert_eq!(index(&test, "file").unwrap(), "a\nb\nB\nc\n");
        assert_eq!(test.read("file").unwrap(), "A\nB\nc\nd\n");
    }

    #[test]
    fn discards_individual_lines() {
        let test = changed_file("a\nb\nc\n", "A\nB\nc\nd\n");
        apply_lines(&test, PatchTarget::Discard, "file", &["-b", "+B", "+d"]);
        assert_eq!(test.read("file").unwrap(), "A\nb\nc\n");
        assert_eq!(index(&test, "file").unwrap(), "a\nb\nc\n");
    }

    #[test]
    fn selects_lines_in_several_hunks() {
        let lines = |changed: &[usize]| -> String {
            // Equal lines let Git find the wrong place if the numbers are wrong.
            let line = |number| match changed.contains(&number) {
                true => "same\nnew\nmore\n",
                false => "same\n",
            };
            (0..60).map(line).collect()
        };
        let test = changed_file(&lines(&[]), &lines(&[10, 30, 50]));
        let all = changed_lines(&test, PatchTarget::Stage, "file", None);
        let of_hunks = |wanted: &[usize]| -> LineSelection {
            let positions = all.iter().map(|(position, _)| *position);
            positions
                .filter(|(hunk, _)| wanted.contains(hunk))
                .collect()
        };
        assert_eq!(all.last().unwrap().0.0, 2);
        apply(&test, PatchTarget::Stage, "file", &of_hunks(&[0, 2]));
        assert_eq!(index(&test, "file").unwrap(), lines(&[10, 50]));

        test.git(&["add", "."]);
        apply(&test, PatchTarget::Unstage, "file", &of_hunks(&[1, 2]));
        assert_eq!(index(&test, "file").unwrap(), lines(&[10]));

        test.git(&["reset"]);
        apply(&test, PatchTarget::Discard, "file", &of_hunks(&[1]));
        assert_eq!(test.read("file").unwrap(), lines(&[10, 50]));
    }

    #[test]
    fn stages_a_part_of_an_untracked_file() {
        let test = TestRepository::new();
        test.write("folder/new", "a\nb\nc");
        apply_lines(&test, PatchTarget::Stage, "folder/new", &["+a", "+c"]);
        assert_eq!(index(&test, "folder/new").unwrap(), "a\nc");
        assert_eq!(test.read("folder/new").unwrap(), "a\nb\nc");
    }

    #[test]
    fn discards_a_part_of_an_untracked_file() {
        let test = TestRepository::new();
        test.write("new", "a\nb\nc\n");
        apply_lines(&test, PatchTarget::Discard, "new", &["+a", "+c"]);
        assert_eq!(test.read("new").unwrap(), "b\n");
        apply_lines(&test, PatchTarget::Discard, "new", &["+b"]);
        assert_eq!(test.read("new"), None);
    }

    #[test]
    fn unstages_a_part_of_an_added_file() {
        let test = TestRepository::new();
        test.write("new", "a\nb\n");
        test.git(&["add", "."]);
        apply_lines(&test, PatchTarget::Unstage, "new", &["+a"]);
        assert_eq!(index(&test, "new").unwrap(), "b\n");
        apply_lines(&test, PatchTarget::Unstage, "new", &["+b"]);
        assert_eq!(index(&test, "new"), None);
    }

    #[test]
    fn stages_a_part_of_a_file_that_git_should_track() {
        let test = TestRepository::new();
        test.write("new", "a\nb\n");
        test.git(&["add", "--intent-to-add", "."]);
        apply_lines(&test, PatchTarget::Stage, "new", &["+b"]);
        assert_eq!(index(&test, "new").unwrap(), "b\n");
    }

    #[test]
    fn handles_a_deleted_file() {
        let test = TestRepository::new();
        test.commit_file("file", "a\nb\n", "Start");
        fs::remove_file(test.repository().root().join("file")).unwrap();
        apply_lines(&test, PatchTarget::Stage, "file", &["-a"]);
        assert_eq!(index(&test, "file").unwrap(), "b\n");
        apply_lines(&test, PatchTarget::Stage, "file", &["-b"]);
        assert_eq!(index(&test, "file"), None);

        apply_lines(&test, PatchTarget::Unstage, "file", &["-b"]);
        assert_eq!(index(&test, "file").unwrap(), "b\n");
        apply_lines(&test, PatchTarget::Discard, "file", &["-b"]);
        assert_eq!(test.read("file").unwrap(), "b\n");
    }

    #[test]
    fn unstages_a_part_of_a_renamed_file() {
        let test = TestRepository::new();
        let content = "one\ntwo\nthree\nfour\nfive\n";
        test.commit_file("old", content, "Start");
        test.git(&["mv", "old", "new"]);
        test.write("new", format!("zero\n{content}six\n"));
        test.git(&["add", "."]);
        let lines = changed_lines(&test, PatchTarget::Unstage, "new", Some("old"));
        assert_eq!(lines.len(), 2);
        let selection = LineSelection::from([lines[0].0]);
        // The view knows the previous path, and the patch has to find it.
        let shown = DiffTarget::Staged {
            path: "new".into(),
            old_path: Some("old".into()),
        };
        let shown = test.repository().diff(&shown, DiffOptions::default());
        let found = test
            .repository()
            .diff_for(PatchTarget::Unstage, Path::new("new"));
        assert_eq!(shown.unwrap().fingerprint, found.unwrap().fingerprint());
        apply(&test, PatchTarget::Unstage, "new", &selection);
        assert_eq!(index(&test, "new").unwrap(), format!("{content}six\n"));
        assert_eq!(index(&test, "old"), None);
    }

    #[test]
    fn a_missing_line_break_stays_correct() {
        check_missing_line_breaks("\n");
    }

    #[test]
    fn a_new_line_break_is_the_same_as_the_others() {
        check_missing_line_breaks("\r\n");
    }

    /// Checks the last lines of files whose lines end with `line_break`.
    fn check_missing_line_breaks(line_break: &str) {
        let write = |text: &str| text.replace('\n', line_break);
        for (old, new, wanted, expected) in [
            ("a\nb", "a\nb\nc", vec!["+c"], "a\nb\nc"),
            ("a\nb", "a\nb\nc\n", vec!["+c"], "a\nb\nc\n"),
            ("a\nb", "a\nb\n", vec!["-b", "+b"], "a\nb\n"),
            ("a\nb\n", "a\nb", vec!["-b", "+b"], "a\nb"),
            ("a\nb\nc\n", "A", vec!["-a", "+A"], "A\nb\nc\n"),
            ("a\nb", "A\nB", vec!["-a", "+A"], "A\nb"),
            ("a\nb", "A\nB", vec!["+B"], "a\nb\nB"),
            ("a\nb", "", vec!["-b"], "a\n"),
        ] {
            let test = changed_file(&write(old), &write(new));
            apply_lines(&test, PatchTarget::Stage, "file", &wanted);
            let content = index(&test, "file").unwrap();
            assert_eq!(content, write(expected), "{old:?} {new:?}");
        }
        for (old, new, wanted, expected) in [
            ("a\nb", "a\nb\nc", vec!["+c"], "a\nb\n"),
            ("a\nb", "a\nc", vec!["-b"], "a\nb\nc"),
            ("a", "A\nB", vec!["-a", "+A"], "a\nB"),
            ("a\nb\n", "a", vec!["-b"], "a\nb\n"),
            ("a\nb", "A\nB", vec!["-b"], "A\nb\nB"),
            ("a\n", "a", vec!["-a", "+a"], "a\n"),
        ] {
            let test = changed_file(&write(old), &write(new));
            // The line `a` can be a context line without its line break.
            let lines = changed_lines(&test, PatchTarget::Discard, "file", None);
            let selection = lines
                .into_iter()
                .filter(|(_, line)| wanted.contains(&line.as_str()))
                .map(|(position, _)| position)
                .collect();
            apply(&test, PatchTarget::Discard, "file", &selection);
            let content = test.read("file").unwrap();
            assert_eq!(content, write(expected), "{old:?} {new:?}");
        }
    }

    #[test]
    fn unusual_paths_work() {
        for path in [
            "with space",
            "with\ttab",
            "with\"quote\\",
            "with\nline",
            "設定 値.txt",
            "*",
            ":(top)x",
            "-n",
            "a b/ c",
        ] {
            let test = TestRepository::new();
            test.commit_file(path, "a\nb\n", "Start");
            test.write("other", "a\n");
            test.write(path, "A\nb\nc\n");
            apply_lines(&test, PatchTarget::Stage, path, &["+c"]);
            assert_eq!(index(&test, path).unwrap(), "a\nb\nc\n", "{path:?}");
            apply_lines(&test, PatchTarget::Unstage, path, &["+c"]);
            assert_eq!(index(&test, path).unwrap(), "a\nb\n", "{path:?}");
            apply_lines(&test, PatchTarget::Discard, path, &["-a", "+A"]);
            assert_eq!(test.read(path).unwrap(), "a\nb\nc\n", "{path:?}");

            test.git(&["rm", "--cached", "--", &format!(":(literal){path}")]);
            apply_lines(&test, PatchTarget::Stage, path, &["+b"]);
            assert_eq!(index(&test, path).unwrap(), "b\n", "{path:?}");
        }
    }

    #[test]
    fn keeps_the_original_bytes() {
        let test = TestRepository::new();
        let path = "latin-1.txt";
        test.write(path, b"caf\xe9\r\nb\r\n");
        test.commit("Start");
        test.write(path, b"caf\xe9s\r\nb\r\n\xfcber\r\n");
        let lines = changed_lines(&test, PatchTarget::Stage, path, None);
        let last = LineSelection::from([lines.last().unwrap().0]);
        apply(&test, PatchTarget::Stage, path, &last);
        let content = test.repository().content(Version::Index, Path::new(path));
        assert_eq!(content.unwrap().unwrap(), b"caf\xe9\r\nb\r\n\xfcber\r\n");
    }

    #[test]
    fn respects_the_conversion_of_line_breaks() {
        let test = TestRepository::new();
        test.write(".gitattributes", "*.txt text eol=crlf\n");
        test.commit_file("a.txt", "a\r\nb\r\n", "Start");
        test.write("a.txt", "A\r\nb\r\nc\r\n");
        apply_lines(&test, PatchTarget::Stage, "a.txt", &["+c"]);
        assert_eq!(index(&test, "a.txt").unwrap(), "a\nb\nc\n");
        apply_lines(&test, PatchTarget::Discard, "a.txt", &["-a", "+A"]);
        assert_eq!(test.read("a.txt").unwrap(), "a\r\nb\r\nc\r\n");

        test.write("new.txt", "a\r\nb\r\n");
        apply_lines(&test, PatchTarget::Stage, "new.txt", &["+b"]);
        assert_eq!(index(&test, "new.txt").unwrap(), "b\n");
    }

    #[test]
    fn the_permission_is_not_a_line() {
        let mode = |test: &TestRepository, path: &str| {
            test.git(&["ls-files", "--stage", "--", path])[..6].to_owned()
        };
        let test = changed_file("a\n", "a\nb\n");
        test.write("new", "a\nb\n");
        for path in ["file", "new"] {
            let path = test.repository().root().join(path);
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        apply_lines(&test, PatchTarget::Stage, "file", &["+b"]);
        assert_eq!(index(&test, "file").unwrap(), "a\nb\n");
        assert_eq!(mode(&test, "file"), "100644");
        // A new file has no previous permission.
        apply_lines(&test, PatchTarget::Stage, "new", &["+b"]);
        assert_eq!(mode(&test, "new"), "100755");

        apply_lines(&test, PatchTarget::Discard, "new", &["+a"]);
        let metadata = fs::metadata(test.repository().root().join("new")).unwrap();
        assert_eq!(metadata.permissions().mode() & 0o777, 0o755);
    }

    #[test]
    fn a_link_is_not_divisible() {
        for content in ["a\nb\n", ""] {
            let test = TestRepository::new();
            test.commit_file("file", content, "Start");
            let path = test.repository().root().join("file");
            fs::remove_file(&path).unwrap();
            symlink("target", &path).unwrap();
            let all = all_lines(&test, PatchTarget::Stage, "file");
            if all.len() > 1 {
                let first = all.iter().take(1).copied().collect();
                let result = partial_patch(&test, PatchTarget::Stage, "file", &first);
                assert!(matches!(result, Err(Error::NotPossible(_))), "{result:?}");
            }
            apply(&test, PatchTarget::Stage, "file", &all);
            assert_eq!(index(&test, "file").unwrap(), "target");
            assert!(test.git(&["ls-files", "--stage"]).starts_with("120000"));
            apply(&test, PatchTarget::Unstage, "file", &all);
            assert_eq!(index(&test, "file").unwrap(), content);
            apply(&test, PatchTarget::Discard, "file", &all);
            assert_eq!(test.read("file").unwrap(), content);
            assert!(!path.is_symlink());
        }
    }

    #[test]
    fn a_selection_without_changed_lines_has_no_patch() {
        let test = changed_file("a\n", "a\nb\n");
        let patch =
            |selection: LineSelection| partial_patch(&test, PatchTarget::Stage, "file", &selection);
        assert_eq!(patch(LineSelection::new()).unwrap(), None);
        assert_eq!(patch([(0, 0)].into()).unwrap(), None);
        // The difference has fewer lines.
        for position in [(0, 2), (1, 0)] {
            let result = patch([(0, 1), position].into());
            assert!(matches!(result, Err(Error::NotPossible(_))), "{result:?}");
        }
    }

    #[test]
    fn a_selection_belongs_to_one_difference() {
        let test = changed_file("a\nb\n", "a\nB\n");
        test.git(&["add", "file"]);
        test.write("file", "a\nB\nc\n");
        for target in [
            PatchTarget::Stage,
            PatchTarget::Unstage,
            PatchTarget::Discard,
        ] {
            let path = Path::new("file");
            let read = || test.repository().diff_for(target, path).unwrap();
            let fingerprint = read().fingerprint();
            assert_eq!(read().fingerprint(), fingerprint);
            // Another app changes both versions. The text of the line looks the same.
            test.write("file", "a\nB\r\n");
            test.git(&["add", "file"]);
            test.write("file", "a\nB\r\nc\r\n");
            let result = test.repository().partial_patch(
                target,
                path,
                &all_lines(&test, target, "file"),
                fingerprint,
            );
            assert!(matches!(result, Err(Error::Outdated(_))), "{result:?}");
            test.write("file", "a\nB\n");
            test.git(&["add", "file"]);
            test.write("file", "a\nB\nc\n");
        }
    }

    #[test]
    fn a_large_difference_has_no_selection() {
        let test = changed_file("", &"a\n".repeat(20_001));
        let selection = [(0, 0)].into();
        let result = partial_patch(&test, PatchTarget::Stage, "file", &selection);
        assert!(matches!(result, Err(Error::NotPossible(_))), "{result:?}");
    }

    #[test]
    fn a_conflict_needs_a_decision_first() {
        let test = TestRepository::new();
        test.commit_file("file", "a\n", "Start");
        test.git(&["switch", "--create", "other"]);
        test.commit_file("file", "theirs\n", "Other");
        test.git(&["switch", "main"]);
        test.commit_file("file", "ours\n", "Main");
        let merge = test.repository().call(["merge", "other"]);
        assert!(merge.run(&Control::default()).is_err());

        let selection = select(&test, PatchTarget::Stage, "file", &["+theirs"]);
        let result = partial_patch(&test, PatchTarget::Stage, "file", &selection);
        assert!(matches!(result, Err(Error::NotPossible(_))), "{result:?}");
        apply(&test, PatchTarget::Discard, "file", &selection);
        assert!(!test.read("file").unwrap().contains("theirs"));
    }

    /// Numbers that look random, but are the same in every run.
    struct Random(u64);

    impl Random {
        /// Returns a number below `limit`.
        fn below(&mut self, limit: usize) -> usize {
            // The xorshift generator of George Marsaglia.
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % limit as u64) as usize
        }

        /// Returns lines with few different texts, so Git finds many equal lines.
        fn lines(&mut self, count: usize) -> Vec<String> {
            (0..count).map(|_| format!("{}", self.below(4))).collect()
        }

        /// Replaces, adds, and removes some of the lines.
        fn change(&mut self, lines: &[String]) -> Vec<String> {
            let mut changed = Vec::new();
            for line in lines {
                match self.below(10) {
                    0 => {}
                    1 => changed.extend(self.lines(1)),
                    2 => changed.extend([line.clone(), format!("new {}", self.below(4))]),
                    _ => changed.push(line.clone()),
                }
            }
            changed
        }

        fn text(&mut self, lines: &[String]) -> String {
            let line_break = if self.below(2) == 0 { "" } else { "\n" };
            let text = lines.join("\n");
            if text.is_empty() {
                text
            } else {
                text + line_break
            }
        }
    }

    /// Changes `text` to the version that contains only the selected changes.
    ///
    /// Works on the visible difference, so it shares no code with the patch.
    fn expected(
        test: &TestRepository,
        target: PatchTarget,
        text: &str,
        selection: &LineSelection,
    ) -> Vec<String> {
        // The marker of the lines that `text` contains.
        let kept = if target == PatchTarget::Stage {
            '-'
        } else {
            '+'
        };
        // Each line of `text`, and the lines that move in front of it.
        let mut lines: Vec<(Vec<String>, Option<String>)> = text
            .lines()
            .map(|line| (Vec::new(), Some(line.to_owned())))
            .collect();
        lines.push((Vec::new(), None));
        let diff_target = match target {
            PatchTarget::Unstage => DiffTarget::Staged {
                path: "file".into(),
                old_path: None,
            },
            _ => DiffTarget::Unstaged {
                path: "file".into(),
            },
        };
        let diff = test
            .repository()
            .diff(&diff_target, DiffOptions::default())
            .unwrap();
        let DiffContent::Text(hunks) = diff.content else {
            panic!("the file is a text");
        };
        for (hunk_index, hunk) in hunks.iter().enumerate() {
            let range = if kept == '-' { hunk.old } else { hunk.new };
            let mut position = if range.1 == 0 { range.0 } else { range.0 - 1 } as usize;
            let mut index = 0;
            while index < hunk.lines.len() {
                if hunk.lines[index].kind == LineKind::Context {
                    index += 1;
                    position += 1;
                    continue;
                }
                let block_start = position;
                let (mut replaced, mut inserted, mut other_count) = (Vec::new(), Vec::new(), 0);
                while let Some(line) = hunk.lines.get(index)
                    && line.kind != LineKind::Context
                {
                    let is_selected = selection.contains(&(hunk_index, index));
                    if (line.kind == LineKind::Removed) == (kept == '-') {
                        if is_selected {
                            replaced.push(position);
                        }
                        position += 1;
                    } else {
                        if is_selected {
                            inserted.push((other_count, line.text.clone()));
                        }
                        other_count += 1;
                    }
                    index += 1;
                }
                for place in &replaced {
                    lines[*place].1 = None;
                }
                for (number, (other_index, line)) in inserted.into_iter().enumerate() {
                    let place = if let Some(&last) = replaced.last() {
                        *replaced.get(number).unwrap_or(&last)
                    } else if kept == '-' {
                        position.min(block_start + other_index + 1)
                    } else {
                        position.min(block_start + other_index)
                    };
                    lines[place].0.push(line);
                }
            }
        }
        lines
            .into_iter()
            .flat_map(|(before, line)| before.into_iter().chain(line))
            .collect()
    }

    #[test]
    fn any_selection_leads_to_the_selected_changes() {
        const ROUNDS: u64 = 20;
        for round in 1..=ROUNDS {
            let mut random = Random(round.wrapping_mul(0x9e37_79b9_7f4a_7c15));
            let count = random.below(40);
            let old_lines = random.lines(count);
            let new_lines = random.change(&old_lines);
            let (old, new) = (random.text(&old_lines), random.text(&new_lines));
            let test = changed_file(&old, &new);
            for target in [
                PatchTarget::Stage,
                PatchTarget::Unstage,
                PatchTarget::Discard,
            ] {
                test.git(&["reset"]);
                test.write("file", &new);
                if target == PatchTarget::Unstage {
                    test.git(&["add", "."]);
                }
                let selection: LineSelection = all_lines(&test, target, "file")
                    .into_iter()
                    .filter(|_| random.below(2) == 0)
                    .collect();
                if selection.is_empty() {
                    continue;
                }
                let start = if target == PatchTarget::Stage {
                    &old
                } else {
                    &new
                };
                let expected = expected(&test, target, start, &selection);
                apply(&test, target, "file", &selection);
                let result = match target {
                    PatchTarget::Discard => test.read("file"),
                    _ => index(&test, "file"),
                };
                let result = result.unwrap();
                let lines: Vec<&str> = result.lines().collect();
                assert_eq!(lines, expected, "{round} {target:?} {old:?} {new:?}");
            }
        }
    }

    #[test]
    fn a_complete_selection_leads_to_the_other_version() {
        const ROUNDS: u64 = 10;
        for round in 1..=ROUNDS {
            let mut random = Random(round.wrapping_mul(0x2545_f491_4f6c_dd1d));
            let old_lines = random.lines(20);
            let new_lines = random.change(&old_lines);
            let (old, new) = (random.text(&old_lines), random.text(&new_lines));
            if old == new {
                continue;
            }
            let test = changed_file(&old, &new);
            let all = all_lines(&test, PatchTarget::Stage, "file");
            apply(&test, PatchTarget::Stage, "file", &all);
            assert_eq!(index(&test, "file").unwrap(), new);
            apply(&test, PatchTarget::Unstage, "file", &all);
            assert_eq!(index(&test, "file").unwrap(), old);
            apply(&test, PatchTarget::Discard, "file", &all);
            assert_eq!(test.read("file").unwrap(), old);
        }
    }
}
