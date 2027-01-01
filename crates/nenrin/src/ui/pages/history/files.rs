//! The changed files of a commit.

use gpui_kit::{
    App, Div, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _,
    component::{ActiveTheme as _, h_flex},
    div,
    prelude::FluentBuilder as _,
    px, relative, rems,
};
use nenrin_git::FileSummary;

use crate::{
    format,
    theme::{BODY, CAPTION, change_color},
    ui::elements::{button_code, button_line, button_line_caption},
};

/// Describes a file for VoiceOver.
pub fn description(file: &FileSummary) -> String {
    let path = file.path.display().to_string();
    let texts = [path, format::change_name(file.kind).to_owned()].into_iter();
    let texts = texts
        .chain(old_name(file))
        .chain(file.lines.map(spoken_lines));
    texts.collect::<Vec<_>>().join(", ")
}

/// Returns the name of a file before the change, such as "from old.txt".
fn old_name(file: &FileSummary) -> Option<String> {
    let path = file.old_path.as_ref()?;
    Some(format!("from {}", path.display()))
}

/// Describes the numbers of added and removed lines for VoiceOver.
fn spoken_lines((added, removed): (u32, u32)) -> String {
    format!("{added} added, {removed} removed")
}

/// Shows the kind, the name, the folder, and the changed lines of a file.
pub fn row(file: &FileSummary, cx: &App) -> impl IntoElement + use<> {
    let (folder, name) = format::folder_and_name(&file.path);
    let folder = match old_name(file) {
        Some(old_name) => format!("{folder} {old_name}"),
        None => folder,
    };
    let folder = folder.trim_start().trim_end_matches('/').to_owned();
    h_flex()
        .size_full()
        .min_w_0()
        .gap_2()
        .text_size(BODY)
        .child(
            button_code(format::change_letter(file.kind), cx)
                .flex_none()
                .w(rems(0.75))
                .text_center()
                .text_color(change_color(file.kind, cx)),
        )
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                // The folder loses its space before the name does.
                .child(button_line("name", name))
                .child(button_line_caption("folder", folder, cx).flex_1()),
        )
        .children(file.lines.map(|lines| lines_and_shares(lines, cx)))
}

/// Shows the numbers of added and removed lines, and a bar with their shares.
pub fn changed_lines(lines: (u32, u32), cx: &App) -> impl IntoElement + use<> {
    lines_and_shares(lines, cx)
        .id("changed-lines")
        .role(Role::Label)
        .aria_value(spoken_lines(lines))
}

fn lines_and_shares((added, removed): (u32, u32), cx: &App) -> Div {
    let theme = cx.theme();
    let (green, red) = (theme.green, theme.red);
    let total = added.saturating_add(removed);
    let share = |lines: u32| relative(lines as f32 / total.max(1) as f32);
    let number = |sign: &str, lines: u32, color: Hsla| {
        (lines > 0).then(|| {
            let digits = format::digits(usize::try_from(lines).unwrap_or(usize::MAX));
            div().text_color(color).child(format!("{sign}{digits}"))
        })
    };
    h_flex()
        .flex_none()
        .gap_1p5()
        .text_size(CAPTION)
        .children(number("+", added, green))
        .children(number("−", removed, red))
        .when(total > 0, |this| {
            this.child(
                h_flex()
                    .w(px(24.))
                    .h(px(4.))
                    .rounded(theme.radius)
                    .overflow_hidden()
                    .child(div().h_full().w(share(added)).bg(green))
                    .child(div().h_full().w(share(removed)).bg(red)),
            )
        })
}

/// Returns the sum of the changed lines of all files.
pub fn total(files: &[FileSummary]) -> (u32, u32) {
    let lines = files.iter().filter_map(|file| file.lines);
    lines.fold((0, 0), |(added, removed), (more_added, more_removed)| {
        (
            added.saturating_add(more_added),
            removed.saturating_add(more_removed),
        )
    })
}
