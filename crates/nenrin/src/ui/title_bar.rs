//! The title bar with the repository, the branch, and the main commands.

use gpui_kit::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, TitleBar,
        button::{Button, ButtonVariants as _},
        h_flex,
        separator::Separator,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use nenrin_git::{Head, Operation};

use super::Shell;
use crate::{
    actions::{
        Fetch, Pull, Push, RedoOperation, ShowCommands, SwitchBranch, SwitchRepository,
        ToggleSidebar, UndoOperation, WINDOW_CONTEXT, dispatch,
    },
    assets::IconName,
    format,
    model::{RepositoryModel, Request},
    settings::Settings,
    theme::{CAPTION, TITLE_BAR_HEIGHT},
};

impl Shell {
    pub(super) fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let bar = TitleBar::new()
            .h(TITLE_BAR_HEIGHT)
            .bg(theme.sidebar)
            .border_color(theme.border);
        let Some(model) = self.model() else {
            return bar;
        };
        let model = model.read(cx);
        bar.child(
            h_flex()
                .id("title-bar")
                .size_full()
                .min_w_0()
                .gap_1()
                .pr_3()
                .child(sidebar_button(cx))
                .child(repository_button(model))
                .child(
                    Icon::new(IconName::ChevronRight)
                        .xsmall()
                        .text_color(theme.muted_foreground),
                )
                .child(branch_button(model, cx))
                .child(div().flex_1())
                .child(history_buttons(model))
                .child(Separator::vertical().h_4().mx_1())
                .children(transfer_buttons(model, cx))
                .child(Separator::vertical().h_4().mx_1())
                .child(
                    Button::new("commands")
                        .ghost()
                        .small()
                        .icon(IconName::Search)
                        .label("Commands")
                        .tooltip_with_action("All commands", &ShowCommands, Some(WINDOW_CONTEXT))
                        .on_click(dispatch(ShowCommands)),
                ),
        )
    }
}

fn sidebar_button(cx: &App) -> impl IntoElement {
    let is_hidden = Settings::get(cx).hides_sidebar;
    let label = if is_hidden {
        "Show the sidebar"
    } else {
        "Hide the sidebar"
    };
    Button::new("sidebar")
        .ghost()
        .small()
        .icon(IconName::PanelLeft)
        .accessibility_label(label)
        .tooltip_with_action(label, &ToggleSidebar, Some(WINDOW_CONTEXT))
        .on_click(dispatch(ToggleSidebar))
}

fn repository_button(model: &RepositoryModel) -> impl IntoElement + use<> {
    Button::new("repository")
        .ghost()
        .small()
        .icon(IconName::FolderGit2)
        .label(model.repository().name())
        .dropdown_caret(true)
        .tooltip_with_action(
            "Switch to another repository",
            &SwitchRepository,
            Some(WINDOW_CONTEXT),
        )
        .on_click(dispatch(SwitchRepository))
}

fn branch_button(model: &RepositoryModel, cx: &App) -> AnyElement {
    let Some(snapshot) = model.snapshot() else {
        return div().into_any_element();
    };
    let status = &snapshot.status;
    let label = match &status.head {
        Head::Branch { name, .. } => name.clone(),
        Head::Detached(id) => format!("Detached at {}", id.short()),
    };
    // The buttons Pull and Push show the distance to the upstream.
    let is_gone = status
        .upstream
        .as_ref()
        .is_some_and(|upstream| upstream.is_gone);
    Button::new("branch")
        .ghost()
        .small()
        .icon(IconName::GitBranch)
        .child(
            h_flex()
                .gap_1p5()
                .min_w_0()
                .max_w_96()
                .child(div().min_w_0().truncate().child(SharedString::from(label)))
                .when(is_gone, |this| {
                    this.child(
                        div()
                            .flex_none()
                            .text_size(CAPTION)
                            .text_color(cx.theme().muted_foreground)
                            .child("The remote branch is gone"),
                    )
                }),
        )
        .dropdown_caret(true)
        .tooltip_with_action(
            "Switch to another branch",
            &SwitchBranch,
            Some(WINDOW_CONTEXT),
        )
        .on_click(dispatch(SwitchBranch))
        .into_any_element()
}

/// Returns the buttons that reverse and repeat operations.
fn history_buttons(model: &RepositoryModel) -> impl IntoElement + use<> {
    let snapshot = model.snapshot();
    let undoable = snapshot.and_then(|snapshot| snapshot.undoable());
    let redoable = snapshot.and_then(|snapshot| snapshot.redoable());
    let label = |verb: &str, title: Option<&str>| match title {
        Some(title) => format!("{verb}: {title}"),
        None => format!("Nothing to {}", verb.to_lowercase()),
    };
    let undo = label("Undo", undoable.map(|entry| &*entry.title));
    let redo = label("Redo", redoable.map(|entry| &*entry.title));
    h_flex()
        .child(
            Button::new("undo")
                .ghost()
                .small()
                .icon(IconName::Undo2)
                .accessibility_label(undo.clone())
                .tooltip_with_action(undo, &UndoOperation, Some(WINDOW_CONTEXT))
                .disabled(undoable.is_none())
                .on_click(dispatch(UndoOperation)),
        )
        .child(
            Button::new("redo")
                .ghost()
                .small()
                .icon(IconName::Redo2)
                .accessibility_label(redo.clone())
                .tooltip_with_action(redo, &RedoOperation, Some(WINDOW_CONTEXT))
                .disabled(redoable.is_none())
                .on_click(dispatch(RedoOperation)),
        )
}

/// Returns the buttons that exchange commits with a remote.
fn transfer_buttons(model: &RepositoryModel, cx: &App) -> [AnyElement; 3] {
    let is_running = |matches: fn(&Operation) -> bool| {
        model.is_performing(
            |request| matches!(request, Request::Perform(operation) if matches(operation)),
        )
    };
    let snapshot = model.snapshot();
    let has_remote = snapshot.is_some_and(|snapshot| !snapshot.remotes.is_empty());
    let has_branch = snapshot.is_some_and(|snapshot| snapshot.status.head.branch().is_some());
    let upstream = snapshot
        .and_then(|snapshot| snapshot.status.upstream.as_ref())
        .filter(|upstream| !upstream.is_gone);
    let ahead = upstream.map_or(0, |upstream| upstream.ahead);
    let behind = upstream.map_or(0, |upstream| upstream.behind);
    let count = |count: usize| {
        (count > 0).then(|| {
            div()
                .px_1()
                .min_w(px(16.))
                .rounded_sm()
                .bg(cx.theme().primary)
                .text_color(cx.theme().primary_foreground)
                .text_size(CAPTION)
                .text_center()
                .child(format::digits(count))
        })
    };
    let button = |id: &'static str, icon: IconName| Button::new(id).ghost().small().icon(icon);
    [
        button("fetch", IconName::RefreshCw)
            .label("Fetch")
            .loading(is_running(|operation| {
                matches!(operation, Operation::Fetch | Operation::FetchRemote { .. })
            }))
            .disabled(!has_remote)
            .tooltip_with_action(
                "Read new commits from the remotes",
                &Fetch,
                Some(WINDOW_CONTEXT),
            )
            .on_click(dispatch(Fetch))
            .into_any_element(),
        button("pull", IconName::ArrowDownToLine)
            .label("Pull")
            .children(count(behind))
            .loading(is_running(|operation| {
                matches!(operation, Operation::Pull { .. })
            }))
            .disabled(upstream.is_none())
            .tooltip_with_action(
                "Add the commits of the remote branch",
                &Pull,
                Some(WINDOW_CONTEXT),
            )
            .on_click(dispatch(Pull))
            .into_any_element(),
        button("push", IconName::ArrowUpFromLine)
            .label("Push")
            .children(count(ahead))
            .loading(is_running(|operation| {
                matches!(operation, Operation::Push { .. })
            }))
            .disabled(!has_remote || !has_branch)
            .selected(false)
            .tooltip_with_action(
                "Send the commits to the remote",
                &Push,
                Some(WINDOW_CONTEXT),
            )
            .on_click(dispatch(Push))
            .into_any_element(),
    ]
}
