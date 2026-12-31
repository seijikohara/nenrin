//! Folders for names that contain slashes, such as `feat/login`.

use std::collections::HashSet;

/// A row of a tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeRow {
    /// The number of folders around the row.
    pub depth: usize,
    /// The part of the name that the row shows.
    pub label: String,
    pub kind: TreeRowKind,
}

/// What a row of a tree stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeRowKind {
    /// The beginning that several names share, such as `feat/`.
    Folder {
        prefix: String,
        is_open: bool,
        /// The number of names in the folder.
        count: usize,
    },
    /// The position of a name in the list.
    Name(usize),
}

/// Returns the visible rows. A name with a folder of its own stays in one row.
pub fn tree(names: &[&str], closed: &HashSet<String>) -> Vec<TreeRow> {
    let mut order: Vec<usize> = (0..names.len()).collect();
    order.sort_by_cached_key(|&index| {
        names[index]
            .split('/')
            .map(|part| (part.to_lowercase(), part))
            .collect::<Vec<_>>()
    });
    let mut rows = Vec::new();
    add_rows(names, &order, "", 0, closed, &mut rows);
    rows
}

fn add_rows(
    names: &[&str],
    order: &[usize],
    prefix: &str,
    depth: usize,
    closed: &HashSet<String>,
    rows: &mut Vec<TreeRow>,
) {
    let part = |index: usize| {
        let rest = &names[index][prefix.len()..];
        // A name ends with its last part, so a folder always has a slash.
        rest.find('/').map_or(rest, |end| &rest[..=end])
    };
    for group in order.chunk_by(|&first, &second| part(first) == part(second)) {
        if let [index] = *group {
            rows.push(TreeRow {
                depth,
                label: names[index][prefix.len()..].to_owned(),
                kind: TreeRowKind::Name(index),
            });
            continue;
        }
        let label = part(group[0]);
        let folder = format!("{prefix}{label}");
        let is_open = !closed.contains(&folder);
        rows.push(TreeRow {
            depth,
            label: label.trim_end_matches('/').to_owned(),
            kind: TreeRowKind::Folder {
                prefix: folder.clone(),
                is_open,
                count: group.len(),
            },
        });
        if is_open {
            add_rows(names, group, &folder, depth + 1, closed, rows);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(names: &[&str], closed: &[&str]) -> Vec<String> {
        let closed = closed.iter().map(|&name| name.to_owned()).collect();
        tree(names, &closed)
            .into_iter()
            .map(|row| {
                let indent = "  ".repeat(row.depth);
                match row.kind {
                    TreeRowKind::Folder { count, .. } => format!("{indent}{}/ {count}", row.label),
                    TreeRowKind::Name(index) => format!("{indent}{} = {}", row.label, names[index]),
                }
            })
            .collect()
    }

    #[test]
    fn names_with_the_same_start_have_a_folder() {
        assert_eq!(
            texts(
                &[
                    "main",
                    "feat/login",
                    "fix/a",
                    "feat/ui/menu",
                    "feat/ui/tabs"
                ],
                &[]
            ),
            [
                "feat/ 3",
                "  login = feat/login",
                "  ui/ 2",
                "    menu = feat/ui/menu",
                "    tabs = feat/ui/tabs",
                "fix/a = fix/a",
                "main = main",
            ]
        );
    }

    #[test]
    fn a_closed_folder_hides_its_names() {
        assert_eq!(
            texts(&["feat/a", "feat/b", "main"], &["feat/"]),
            ["feat/ 2", "main = main"]
        );
    }

    #[test]
    fn capital_letters_do_not_change_the_order() {
        assert_eq!(
            texts(&["b", "A", "Feat/x", "feat/y"], &[]),
            ["A = A", "b = b", "Feat/x = Feat/x", "feat/y = feat/y"]
        );
    }

    #[test]
    fn unusual_names_are_no_problem() {
        assert_eq!(texts(&[], &[]), [""; 0]);
        assert_eq!(texts(&["日本/一", "日本/二"], &[]).len(), 3);
        assert_eq!(texts(&["a//b", "a//c"], &[]).len(), 4);
    }
}
