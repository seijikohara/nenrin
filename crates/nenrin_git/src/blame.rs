//! The commits that wrote the lines of a file.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::{Commit, Error, Oid, Person, Repository, git::path_from_bytes, log::People};

/// A line of a file and the commit that wrote it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlameLine {
    /// The commit. Lines of the same commit share the value. `None` means that
    /// the line is not in a commit yet.
    pub commit: Option<Arc<Commit>>,
    /// The file before the commit changed it. `None` means that the commit
    /// added the file. Lines of the same commit share the value.
    pub previous: Option<Arc<FileVersion>>,
    /// The text without the line break.
    pub text: String,
}

/// A file in a commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileVersion {
    /// The commit.
    pub id: Oid,
    /// The path, relative to the root of the working tree.
    pub path: PathBuf,
}

impl Repository {
    /// Finds the commit that wrote each line of a file. Without `id`, the
    /// function reads the file in the working tree.
    ///
    /// The parents of the commits are empty, because Git does not report them.
    ///
    /// # Errors
    ///
    /// Returns an error if the file does not exist or is not a text file.
    pub fn blame(&self, path: &Path, id: Option<Oid>) -> Result<Vec<BlameLine>, Error> {
        let call = self
            .call(["blame", "--porcelain", "--encoding=UTF-8"])
            .args(id.map(|id| id.to_string()))
            .args(["--"])
            .args([path]);
        let command = call.display();
        let output = call.output()?;
        if output.contains(&0) {
            let message = format!("{} is not a text file", path.display());
            return Err(Error::NotPossible(message));
        }
        parse(&output).ok_or(Error::UnknownOutput { command })
    }
}

/// Reads the output of `git blame --porcelain`.
fn parse(output: &[u8]) -> Option<Vec<BlameLine>> {
    let mut commits: HashMap<Oid, Option<Arc<Commit>>> = HashMap::new();
    let mut versions: HashMap<Oid, Option<Arc<FileVersion>>> = HashMap::new();
    let mut people = People::default();
    let mut blame = Vec::new();
    let mut lines = output.split(|byte| *byte == b'\n');
    while let Some(line) = lines.next() {
        // A line break ends the last line.
        if line.is_empty() {
            continue;
        }
        let header = String::from_utf8_lossy(line);
        let id: Oid = header.split(' ').next()?.parse().ok()?;
        // The fields before the text describe the commit. Git omits most of them
        // if it has already described the commit.
        let mut fields = HashMap::new();
        let mut previous = None;
        let text = loop {
            let line = lines.next()?;
            if let Some(text) = line.strip_prefix(b"\t") {
                break String::from_utf8_lossy(text);
            }
            if let Some(version) = line.strip_prefix(b"previous ") {
                previous = Some(Arc::new(parse_version(version)?));
            }
            let line = String::from_utf8_lossy(line).into_owned();
            let (name, value) = line.split_once(' ').unwrap_or((&line, ""));
            fields.insert(name.to_owned(), value.to_owned());
        };
        let commit = match commits.get(&id) {
            Some(commit) => commit.clone(),
            None => {
                let commit = if id.is_zero() {
                    None
                } else {
                    Some(Arc::new(parse_commit(id, &fields, &mut people)?))
                };
                commits.insert(id, commit.clone());
                commit
            }
        };
        // Git repeats the version if the commit changed several files whose lines
        // are now in this file. The field `filename` ends the description.
        if fields.contains_key("filename") {
            versions.insert(id, previous);
        }
        blame.push(BlameLine {
            commit,
            previous: versions.get(&id).cloned().flatten(),
            text: text.strip_suffix('\r').unwrap_or(&text).to_owned(),
        });
    }
    Some(blame)
}

/// Reads a hash and a path.
fn parse_version(text: &[u8]) -> Option<FileVersion> {
    let space = text.iter().position(|byte| *byte == b' ')?;
    let id = str::from_utf8(&text[..space]).ok()?.parse().ok()?;
    let path = path_from_bytes(&unquote(&text[space + 1..]));
    Some(FileVersion { id, path })
}

/// Reads a path that Git wrote like a string in C. Git adds quotation marks only
/// if the path contains special characters.
fn unquote(text: &[u8]) -> Vec<u8> {
    let Some(text) = text
        .strip_prefix(b"\"")
        .and_then(|text| text.strip_suffix(b"\""))
    else {
        return text.to_owned();
    };
    let mut path = Vec::with_capacity(text.len());
    let mut bytes = text.iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        if byte != b'\\' {
            path.push(byte);
            continue;
        }
        path.push(match bytes.next() {
            Some(b'a') => 0x07,
            Some(b'b') => 0x08,
            Some(b't') => b'\t',
            Some(b'n') => b'\n',
            Some(b'v') => 0x0B,
            Some(b'f') => 0x0C,
            Some(b'r') => b'\r',
            Some(digit @ b'0'..=b'7') => {
                let mut code = digit - b'0';
                for _ in 0..2 {
                    if let Some(digit) = bytes.next_if(|byte| (b'0'..=b'7').contains(byte)) {
                        code = code.wrapping_mul(8).wrapping_add(digit - b'0');
                    }
                }
                code
            }
            Some(other) => other,
            None => break,
        });
    }
    path
}

fn parse_commit(id: Oid, fields: &HashMap<String, String>, people: &mut People) -> Option<Commit> {
    let email = fields.get("author-mail")?;
    let email = email.strip_prefix('<').unwrap_or(email);
    Some(Commit {
        id,
        parents: Vec::new(),
        author: people.share(Person {
            name: fields.get("author")?.clone(),
            email: email.strip_suffix('>').unwrap_or(email).to_owned(),
        }),
        authored_at: fields.get("author-time")?.parse().ok()?,
        committed_at: fields.get("committer-time")?.parse().ok()?,
        subject: fields.get("summary")?.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{COMMIT_INTERVAL, FIRST_COMMIT_TIME, TestRepository};

    fn summary(lines: &[BlameLine]) -> Vec<(Option<&str>, &str)> {
        lines
            .iter()
            .map(|line| {
                let subject = line.commit.as_ref().map(|commit| commit.subject.as_str());
                (subject, line.text.as_str())
            })
            .collect()
    }

    #[test]
    fn finds_the_commit_of_each_line() {
        let test = TestRepository::new();
        let path = Path::new("-日本\n語");
        let name = path.to_str().unwrap();
        let first = test.commit_file(name, "a\n\n\tb\r\n", "Start");
        let second = test.commit_file(name, "a\nnew\n\n\tb\r\n", "Insert");
        test.write(name, "a\nnew\n\n\tb\r\nnot committed");
        let lines = test.repository().blame(path, None).unwrap();
        assert_eq!(
            summary(&lines),
            [
                (Some("Start"), "a"),
                (Some("Insert"), "new"),
                (Some("Start"), ""),
                (Some("Start"), "\tb"),
                (None, "not committed"),
            ]
        );
        let commits: Vec<_> = lines
            .iter()
            .filter_map(|line| line.commit.as_ref())
            .collect();
        assert!(Arc::ptr_eq(commits[0], commits[2]));
        assert!(Arc::ptr_eq(&commits[0].author, &commits[1].author));
        assert_eq!(
            **commits[1],
            Commit {
                id: second,
                parents: Vec::new(),
                author: Arc::new(Person {
                    name: "Test Author".to_owned(),
                    email: "author@example.com".to_owned(),
                }),
                authored_at: FIRST_COMMIT_TIME + COMMIT_INTERVAL,
                committed_at: FIRST_COMMIT_TIME + COMMIT_INTERVAL,
                subject: "Insert".to_owned(),
            }
        );
        let lines = test.repository().blame(path, Some(first)).unwrap();
        assert_eq!(lines.len(), 3);
    }

    #[test]
    fn a_line_knows_the_file_before_its_commit() {
        let test = TestRepository::new();
        let old = "a \"b\"\n日本.txt";
        let first = test.commit_file(old, "one\ntwo\nthree\nfour\n", "Start");
        test.git(&["mv", old, "new.txt"]);
        test.write("new.txt", "one\nchanged\nthree\nfour\n");
        let second = test.commit("Rename");
        test.write("new.txt", "one\nchanged\nthree\nfour\nfive\n");
        let lines = test.repository().blame(Path::new("new.txt"), None).unwrap();
        let previous: Vec<_> = lines
            .iter()
            .map(|line| {
                let version = line.previous.as_deref();
                version.map(|version| (version.id, version.path.to_str().unwrap()))
            })
            .collect();
        let renamed = Some((first, old));
        let current = Some((second, "new.txt"));
        assert_eq!(previous, [None, renamed, None, None, current]);
    }

    #[test]
    fn reads_quoted_paths() {
        for (text, path) in [
            (&b"a b"[..], &b"a b"[..]),
            (b"\"a\\tb\\\\c\\\"\"", b"a\tb\\c\""),
            (b"\"\\303\\2512\"", b"\xC3\xA92"),
            (b"\"a\\\"", b"a"),
        ] {
            assert_eq!(unquote(text), path);
        }
    }

    #[test]
    fn an_empty_file_has_no_lines() {
        let test = TestRepository::new();
        test.commit_file("empty", "", "Start");
        let lines = test.repository().blame(Path::new("empty"), None).unwrap();
        assert_eq!(lines, []);
    }

    #[test]
    fn only_text_files_have_lines() {
        let test = TestRepository::new();
        test.write("binary", b"a\n\0\n");
        let id = test.commit("Start");
        let blame = |path: &str, id| test.repository().blame(Path::new(path), id);
        assert!(matches!(blame("binary", None), Err(Error::NotPossible(_))));
        assert!(matches!(
            blame("missing", Some(id)),
            Err(Error::Command { .. })
        ));
    }
}
