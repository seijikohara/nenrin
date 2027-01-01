//! The text of a commit message with links.

use std::ops::Range;

use gpui_kit::{
    App, HighlightStyle, InteractiveElement as _, InteractiveText, IntoElement, ParentElement as _,
    Role, StatefulInteractiveElement as _, StyledText, UnderlineStyle, component::ActiveTheme as _,
    div, px,
};

const SCHEMES: [&str; 2] = ["https://", "http://"];

/// Shows the text of a message. A click on an address opens it.
pub fn message(text: &str, cx: &App) -> impl IntoElement + use<> {
    let color = cx.theme().link;
    let links = links(text);
    let addresses: Vec<String> = links
        .iter()
        .map(|range| text[range.clone()].to_owned())
        .collect();
    let style = HighlightStyle {
        color: Some(color),
        underline: Some(UnderlineStyle {
            thickness: px(1.),
            color: Some(color.opacity(0.4)),
            wavy: false,
        }),
        ..HighlightStyle::default()
    };
    let highlights = links.iter().map(|range| (range.clone(), style));
    let styled = StyledText::new(text.to_owned()).with_highlights(highlights);
    let content = InteractiveText::new("message", styled).on_click(links, move |index, _, cx| {
        cx.open_url(&addresses[index]);
    });
    div()
        .id("message-text")
        .role(Role::Label)
        .aria_value(text.to_owned())
        .child(content)
}

/// Finds the web addresses in a text.
fn links(text: &str) -> Vec<Range<usize>> {
    let mut links = Vec::new();
    let mut position = 0;
    while let Some(start) = SCHEMES
        .iter()
        .filter_map(|scheme| text[position..].find(scheme))
        .min()
        .map(|start| start + position)
    {
        let end = text[start..]
            .find(|letter: char| letter.is_whitespace() || "<>\"`".contains(letter))
            .map_or(text.len(), |end| start + end);
        let mut address = text[start..end].trim_end_matches(['.', ',', ';', ':', '!', '?', '\'']);
        // The address in "(see https://example.com)" has no bracket, but an
        // address can contain a pair of brackets.
        while address.ends_with(')') && !address.contains('(') {
            address = &address[..address.len() - 1];
        }
        if !SCHEMES.contains(&address) {
            links.push(start..start + address.len());
        }
        position = end;
    }
    links
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addresses(text: &str) -> Vec<&str> {
        links(text).into_iter().map(|range| &text[range]).collect()
    }

    #[test]
    fn finds_addresses_without_the_punctuation_around_them() {
        assert_eq!(
            addresses("See https://a.example/1, http://b.example. 日本 (https://c.example/x)"),
            [
                "https://a.example/1",
                "http://b.example",
                "https://c.example/x"
            ]
        );
        assert_eq!(
            addresses("https://en.example/Tide_(sea)\n<https://d.example>"),
            ["https://en.example/Tide_(sea)", "https://d.example"]
        );
        assert!(addresses("https:// and a.example").is_empty());
        assert!(addresses("").is_empty());
    }
}
