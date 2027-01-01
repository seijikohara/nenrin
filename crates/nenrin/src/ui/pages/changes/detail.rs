//! The right side of the page: the content of the selected file, the commands
//! for several files, or the next step after all changes are in a commit.

use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Rems, Role, StatefulInteractiveElement as _, Styled as _,
    component::{
        ActiveTheme as _, Icon, Selectable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        tooltip::Tooltip,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    rems, text,
};
use nenrin_git::{DiffContent, FileDiff, Head, LineKind};

use super::{
    ChangesPage,
    commands::FileCommand,
    list::{description, file_name, mark, spoken},
    rows::{FileRow, Section},
};
use crate::{
    actions::{
        Fetch, Pull, Push, ShowHistory, ToggleDiffLayout, ToggleLineWrap, ToggleSpaces, dispatch,
    },
    assets::IconName,
    format,
    model::Snapshot,
    settings::{DiffLayout, Settings},
    theme::{BODY, CAPTION},
    ui::elements::{empty, empty_actions, explained, icon_button, reading},
};

/// The smallest width for the name of the file. A narrow page moves the buttons to another
/// line.
const TITLE_WIDTH: Rems = rems(7.);

/// What the user can do with the branch if no file has changes.
#[derive(Debug, PartialEq, Eq)]
struct NextStep {
    explanation: String,
    transfer: Option<Transfer>,
}

#[derive(Debug, PartialEq, Eq)]
enum Transfer {
    Push(String),
    Pull(String),
    Fetch,
}

impl ChangesPage {
    pub(super) fn render_detail(&self, cx: &mut Context<Self>) -> AnyElement {
        let has_changes = self
            .snapshot(cx)
            .is_some_and(|snapshot| !snapshot.status.changes.is_empty());
        if !has_changes {
            return self.render_clean(cx);
        }
        let files = self.selected();
        if files.len() > 1 {
            return Self::render_several(&files, cx);
        }
        let Some(file) = &self.shown else {
            let has_selection = !files.is_empty();
            return div()
                .size_full()
                .child(if has_selection {
                    reading("Reading the changes…", cx).into_any_element()
                } else {
                    self.diff.clone().into_any_element()
                })
                .into_any_element();
        };
        let content = match (file.key.section, &self.conflict) {
            (Section::Conflicts, Some(conflict)) => conflict.clone().into_any_element(),
            (Section::Conflicts, None) => reading("Reading the file…", cx).into_any_element(),
            _ => self.diff.clone().into_any_element(),
        };
        let hides_spaces = self.ignores_spaces && file.key.section != Section::Conflicts;
        v_flex()
            .size_full()
            .min_w_0()
            .child(self.render_header(file, cx))
            .when(hides_spaces, |this| {
                this.child(
                    h_flex()
                        .flex_none()
                        .min_h_8()
                        .gap_2()
                        .px_4()
                        .py_1()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().sidebar)
                        .text_size(CAPTION)
                        .text_color(cx.theme().muted_foreground)
                        .child(div().flex_1().min_w_0().child(text!(
                            "Changes of spaces are hidden. Show them to stage or discard \
                             individual lines."
                        ))),
                )
            })
            .child(div().flex_1().min_h_0().child(content))
            .into_any_element()
    }

    fn render_header(&self, file: &FileRow, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_conflict = file.key.section == Section::Conflicts;
        let description = description(file);
        let title = h_flex()
            .id("file-title")
            .role(Role::Label)
            .aria_label(spoken(file))
            .flex_1()
            .min_w(TITLE_WIDTH)
            .gap_2()
            .text_size(BODY)
            .child(mark(file.mark, cx))
            .child(file_name(&file.key.path, cx).font_weight(FontWeight::MEDIUM))
            .tooltip(move |window, cx| Tooltip::new(description.clone()).build(window, cx));
        let line = h_flex()
            .flex_none()
            .flex_wrap()
            .min_h_10()
            .gap_x_2()
            .gap_y_1()
            .px_4()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(title);
        if is_conflict {
            return line;
        }
        let (added, removed) = self.diff.read(cx).file().map_or((0, 0), changed_lines);
        let theme = cx.theme();
        let number = |sign: &str, count: usize, verb: &'static str, color| {
            let count = format::digits(count);
            div()
                .id(verb)
                .role(Role::Label)
                // VoiceOver reads the word instead of the sign.
                .aria_value(format!("{count} {verb}"))
                .flex_none()
                .text_size(CAPTION)
                .text_color(color)
                .child(format!("{sign}{count}"))
        };
        let commands: &[FileCommand] = match file.key.section {
            Section::Unstaged => &[FileCommand::Discard, FileCommand::Stage],
            Section::Staged => &[FileCommand::Unstage],
            Section::Conflicts => &[],
        };
        line.when(added > 0, |this| {
            this.child(number("+", added, "added", theme.green))
        })
        .when(removed > 0, |this| {
            this.child(number("−", removed, "removed", theme.red))
        })
        .child(
            h_flex()
                .flex_wrap()
                .justify_end()
                .min_w_0()
                .ml_auto()
                .gap_x_2()
                .gap_y_1()
                .child(self.render_view_options(cx))
                .children(commands.iter().map(|&command| {
                    let file = file.clone();
                    Button::new(match command {
                        FileCommand::Stage => "stage-file",
                        FileCommand::Unstage => "unstage-file",
                        FileCommand::Discard => "discard-file",
                    })
                    .outline()
                    .small()
                    .label(command.label())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run(command, std::slice::from_ref(&file), window, cx);
                    }))
                })),
        )
    }

    /// Shows the options that apply to all differences.
    fn render_view_options(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let settings = Settings::get(cx);
        let is_split = settings.diff_layout == DiffLayout::Split;
        let step = |id: &'static str, icon, label: &'static str, is_forward: bool| {
            icon_button(id, icon, label).on_click(cx.listener(move |this, _, _, cx| {
                this.diff.update(cx, |diff, cx| diff.step(is_forward, cx));
            }))
        };
        let context = Some(crate::actions::WINDOW_CONTEXT);
        h_flex()
            .flex_none()
            .child(step(
                "previous-change",
                IconName::ArrowUp,
                "Previous change",
                false,
            ))
            .child(step(
                "next-change",
                IconName::ArrowDown,
                "Next change",
                true,
            ))
            .child(
                icon_button(
                    "split",
                    IconName::Columns2,
                    "Show both versions side by side",
                )
                .tooltip_with_action(
                    "Show both versions side by side",
                    &ToggleDiffLayout,
                    context,
                )
                .selected(is_split)
                .toggled(is_split)
                .on_click(dispatch(ToggleDiffLayout)),
            )
            .child(
                icon_button("wrap", IconName::TextWrap, "Wrap long lines")
                    .tooltip_with_action("Wrap long lines", &ToggleLineWrap, context)
                    .selected(settings.wraps_lines)
                    .toggled(settings.wraps_lines)
                    .on_click(dispatch(ToggleLineWrap)),
            )
            .child(
                icon_button("spaces", IconName::Pilcrow, "Hide changes of spaces")
                    .selected(settings.ignores_spaces)
                    .toggled(settings.ignores_spaces)
                    .on_click(dispatch(ToggleSpaces)),
            )
    }

    /// Shows the commands for all selected files.
    fn render_several(files: &[FileRow], cx: &mut Context<Self>) -> AnyElement {
        let title = format!("{} selected", format::count(files.len(), "file"));
        let commands = FileCommand::ALL.into_iter().filter_map(|command| {
            let count = command.count(files);
            (count > 0).then_some((command, count))
        });
        let buttons = commands.map(|(command, count)| {
            let files = files.to_vec();
            Button::new(match command {
                FileCommand::Stage => "stage-selected",
                FileCommand::Unstage => "unstage-selected",
                FileCommand::Discard => "discard-selected",
            })
            .outline()
            .small()
            .icon(Icon::new(command.icon()))
            .label(format!(
                "{} {}",
                command.label(),
                format::count(count, "file")
            ))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.run(command, &files, window, cx);
            }))
        });
        empty(IconName::FileDiff, title)
            .content(empty_actions(buttons))
            .into_any_element()
    }

    /// Shows the state of the branch if no file has changes.
    fn render_clean(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(snapshot) = self.snapshot(cx) else {
            return div().into_any_element();
        };
        let step = next_step(&snapshot);
        let transfer = step.transfer.map(|transfer| match transfer {
            Transfer::Push(label) => Button::new("push")
                .primary()
                .label(label)
                .icon(Icon::new(IconName::ArrowUpFromLine))
                .on_click(dispatch(Push)),
            Transfer::Pull(label) => Button::new("pull")
                .primary()
                .label(label)
                .icon(Icon::new(IconName::ArrowDownToLine))
                .on_click(dispatch(Pull)),
            Transfer::Fetch => Button::new("fetch")
                .outline()
                .label("Fetch")
                .icon(Icon::new(IconName::RefreshCw))
                .on_click(dispatch(Fetch)),
        });
        let has_commits = snapshot.status.head.commit().is_some();
        let history = has_commits.then(|| {
            Button::new("history")
                .outline()
                .label("Show the history")
                .icon(Icon::new(IconName::GitGraph))
                .on_click(dispatch(ShowHistory))
        });
        let buttons: Vec<Button> = transfer.into_iter().chain(history).collect();
        let title = "There are no changes";
        explained(IconName::CircleCheck, title, step.explanation)
            .when(!buttons.is_empty(), |this| {
                this.content(empty_actions(buttons.into_iter().map(Button::small)))
            })
            .into_any_element()
    }
}

/// Counts the added and the removed lines.
fn changed_lines(file: &FileDiff) -> (usize, usize) {
    let DiffContent::Text(hunks) = &file.content else {
        return (0, 0);
    };
    let lines = || hunks.iter().flat_map(|hunk| &hunk.lines);
    let count = |kind| lines().filter(|line| line.kind == kind).count();
    (count(LineKind::Added), count(LineKind::Removed))
}

fn next_step(snapshot: &Snapshot) -> NextStep {
    let status = &snapshot.status;
    let step = |explanation: String, transfer| NextStep {
        explanation,
        transfer,
    };
    let name = match &status.head {
        Head::Branch { name, tip: None } => {
            return step(format!("The branch {name} has no commits yet."), None);
        }
        Head::Branch { name, .. } => name,
        Head::Detached(id) => {
            return step(
                format!("The commit {} is checked out without a branch.", id.short()),
                None,
            );
        }
    };
    if snapshot.remotes.is_empty() {
        return step(format!("The branch {name} is only on this Mac."), None);
    }
    let publish = || Some(Transfer::Push("Publish the branch".to_owned()));
    let Some(upstream) = &status.upstream else {
        return step(format!("The branch {name} is only on this Mac."), publish());
    };
    let other = &upstream.name;
    if upstream.is_gone {
        return step(
            format!("The branch {other} does not exist any more."),
            publish(),
        );
    }
    let commits = |count| format::count(count, "commit");
    match (upstream.ahead, upstream.behind) {
        (0, 0) => step(
            format!("{name} has the same commits as {other}."),
            Some(Transfer::Fetch),
        ),
        (ahead, 0) => step(
            format!("{name} is {} ahead of {other}.", commits(ahead)),
            Some(Transfer::Push(format!("Push {}", commits(ahead)))),
        ),
        (0, behind) => step(
            format!("{name} is {} behind {other}.", commits(behind)),
            Some(Transfer::Pull(format!("Pull {}", commits(behind)))),
        ),
        (ahead, behind) => step(
            format!(
                "{name} is {} ahead of {other}, and {} behind it.",
                commits(ahead),
                commits(behind)
            ),
            Some(Transfer::Pull(format!("Pull {}", commits(behind)))),
        ),
    }
}
