//! The colors of code.
//!
//! The library colors code in its editor and in its differences. It offers no
//! function that returns the colors, so this module reads the same grammars. The
//! names of the colors belong to the theme.

use std::{collections::HashMap, ops::Range, path::Path, sync::LazyLock};

use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};

/// The parts of a line, and the names of their colors in the theme.
pub type Highlights = Vec<(Range<usize>, &'static str)>;

/// The grammars. The first use needs some tens of milliseconds.
static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);

/// The size of a file from which the code has no colors. Reading the grammar of
/// a larger file needs several seconds.
const SIZE_LIMIT: usize = 1024 * 1024;
/// The length of a line from which the line has no colors.
const LINE_LIMIT: usize = 4_096;

/// The colors of the TextMate scopes. The first prefix that matches counts, and
/// an empty name leaves the decision to the surrounding scope.
const COLORS: &[(&str, &str)] = &[
    ("punctuation.definition.string", ""),
    ("punctuation.definition.comment", ""),
    ("comment.block.documentation", "comment.doc"),
    ("comment.line.documentation", "comment.doc"),
    ("comment", "comment"),
    ("constant.character.escape", "string.escape"),
    ("string.regexp", "string.regex"),
    ("string", "string"),
    ("constant.numeric", "number"),
    ("constant.language.boolean", "boolean"),
    ("constant", "constant"),
    ("support.constant", "constant"),
    ("entity.name.constant", "constant"),
    ("keyword.operator", "operator"),
    ("keyword.control.import", "preproc"),
    ("keyword", "keyword"),
    ("storage.modifier", "keyword"),
    ("storage.type.primitive", "type"),
    ("storage.type.numeric", "type"),
    ("storage.type", "keyword"),
    ("entity.name.function", "function"),
    ("support.function", "function"),
    ("variable.function", "function"),
    ("entity.name.tag", "tag"),
    ("entity.other.attribute-name", "attribute"),
    ("entity.other.inherited-class", "type"),
    ("entity.name.label", "label"),
    ("entity.name.section", "title"),
    ("markup.heading", "title"),
    ("entity.name", "type"),
    ("support.type", "type"),
    ("support.class", "type"),
    ("variable.language", "variable.special"),
];

/// Finds the colors of the lines of a file. The lines have no line breaks.
pub fn highlight(path: &Path, lines: &[String]) -> Vec<Highlights> {
    let size: usize = lines.iter().map(String::len).sum();
    let syntax = find_syntax(path, lines).filter(|_| size <= SIZE_LIMIT);
    let Some(syntax) = syntax else {
        return vec![Highlights::new(); lines.len()];
    };
    let mut highlighter = Highlighter {
        parser: ParseState::new(syntax),
        scopes: ScopeStack::new(),
        colors: HashMap::new(),
    };
    lines
        .iter()
        .map(|line| highlighter.read_line(line))
        .collect()
}

fn find_syntax(path: &Path, lines: &[String]) -> Option<&'static SyntaxReference> {
    let syntaxes = &*SYNTAXES;
    // The grammars list complete names, such as Makefile, as extensions.
    let names = [path.file_name(), path.extension()];
    let mut names = names.into_iter().flatten().filter_map(|name| name.to_str());
    names
        .find_map(|name| syntaxes.find_syntax_by_extension(name))
        .or_else(|| syntaxes.find_syntax_by_first_line(lines.first()?))
}

/// The state between two lines.
struct Highlighter {
    parser: ParseState,
    scopes: ScopeStack,
    /// The results of [`color`]. A file contains few different scopes.
    colors: HashMap<Scope, Option<&'static str>>,
}

impl Highlighter {
    fn read_line(&mut self, line: &str) -> Highlights {
        let mut highlights = Highlights::new();
        if line.len() > LINE_LIMIT {
            return highlights;
        }
        // The grammars expect a line break at the end.
        let Ok(operations) = self.parser.parse_line(&format!("{line}\n"), &SYNTAXES) else {
            return highlights;
        };
        let mut start = 0;
        for (end, operation) in operations {
            self.push(start..end.min(line.len()), &mut highlights);
            if let Err(error) = self.scopes.apply(&operation) {
                log::warn!("the scopes of the grammar do not match: {error}");
            }
            start = end;
        }
        self.push(start..line.len(), &mut highlights);
        highlights
    }

    fn push(&mut self, range: Range<usize>, highlights: &mut Highlights) {
        if range.is_empty() {
            return;
        }
        let colors = &mut self.colors;
        let mut scopes = self.scopes.scopes.iter().rev();
        let color = scopes.find_map(|scope| *colors.entry(*scope).or_insert_with(|| color(*scope)));
        if let Some(color) = color {
            highlights.push((range, color));
        }
    }
}

/// Returns the name of the color, or `None` if the surrounding scope decides.
fn color(scope: Scope) -> Option<&'static str> {
    let name = scope.build_string();
    let has_prefix = |prefix: &str| {
        let rest = name.strip_prefix(prefix);
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    };
    COLORS
        .iter()
        .find(|(prefix, _)| has_prefix(prefix))
        .map(|(_, color)| *color)
        .filter(|color| !color.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts<'a>(path: &str, text: &'a str) -> Vec<(&'a str, &'static str)> {
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        let highlights = highlight(Path::new(path), &lines);
        assert_eq!(highlights.len(), lines.len());
        text.lines()
            .zip(highlights)
            .flat_map(|(line, parts)| {
                let parts = parts.into_iter();
                parts.map(|(range, color)| (&line[range], color))
            })
            .collect()
    }

    #[test]
    fn code_has_the_colors_of_its_language() {
        let parts = parts("src/a.rs", "/* one\ntwo */ let x = \"日本\"; // three\n");
        for expected in [
            ("two ", "comment"),
            ("let", "keyword"),
            ("日本", "string"),
            (" three", "comment"),
        ] {
            assert!(parts.contains(&expected), "{expected:?} in {parts:?}");
        }
    }

    #[test]
    fn the_name_or_the_first_line_selects_the_language() {
        assert!(!parts("Makefile", "all: main.o\n").is_empty());
        assert!(!parts("script", "#!/bin/sh\necho \"a\"\n").is_empty());
        assert!(parts("notes", "a \"b\" // c\n").is_empty());
    }

    #[test]
    fn a_very_long_line_has_no_colors() {
        let long = format!("let x = \"{}\";", "a".repeat(LINE_LIMIT));
        let text = format!("{long}\nlet y = 1;\n");
        let parts = parts("a.rs", &text);
        assert_eq!(parts.first(), Some(&("let", "keyword")));
        assert!(parts.contains(&("1", "number")));
    }
}
