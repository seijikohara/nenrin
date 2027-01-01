//! The page without a repository.

use std::path::{Path, PathBuf};

use gpui_kit::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    component::{
        ActiveTheme as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    div, px, relative, text,
};

use super::{
    Shell,
    elements::{
        button_line, button_line_caption, caption, empty_actions, explained, icon_button,
        quiet_icon, reading,
    },
    shell::GitState,
};
use crate::{
    actions::{CloneRepository, CreateRepository, OpenRepository, WINDOW_CONTEXT, dispatch},
    assets::IconName,
    format,
    settings::Settings,
    theme::{BODY, TITLE},
};

const TITLE_TEXT: &str = "Open a repository";
const WIDTH: f32 = 520.;
/// The palette contains the other repositories.
const LIST_LENGTH: usize = 8;

impl Shell {
    pub(super) fn render_welcome(
        &self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        match &self.git {
            GitState::Searching => reading("Searching for Git…", cx).into_any_element(),
            GitState::Missing(error) => self.render_missing_git(error, cx),
            GitState::Found(_) if self.is_opening() => {
                reading("Opening the repository…", cx).into_any_element()
            }
            GitState::Found(_) => Self::render_start(cx),
        }
    }

    fn render_missing_git(&self, error: &SharedString, cx: &mut Context<Self>) -> AnyElement {
        const COMMAND: &str = "xcode-select --install";
        let copy = Button::new("copy-command")
            .outline()
            .label("Copy the command")
            .on_click(|_, window, cx| {
                super::elements::copy(COMMAND, "the command", window, cx);
            });
        let search = Button::new("search")
            .primary()
            .label("Search again")
            .on_click(cx.listener(|this, _, window, cx| this.find_git(window, cx)));
        let explanation = format!(
            "{error}. Install the command line tools of Xcode with “{COMMAND}”, or install \
             Git with Homebrew."
        );
        explained(IconName::CircleAlert, "Nenrin needs Git", explanation)
            .content(empty_actions([copy, search]))
            .into_any_element()
    }

    fn render_start(cx: &mut Context<Self>) -> AnyElement {
        let repositories = Settings::get(cx).repositories.clone();
        let rows: Vec<AnyElement> = repositories
            .into_iter()
            .take(LIST_LENGTH)
            .enumerate()
            .map(|(index, path)| render_repository(index, path, cx))
            .collect();
        let has_rows = !rows.is_empty();
        let theme = cx.theme();
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(WIDTH))
                    .gap_6()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .id("title")
                                    .role(Role::Heading)
                                    .aria_label(TITLE_TEXT)
                                    .text_size(TITLE)
                                    .font_semibold()
                                    .child(TITLE_TEXT),
                            )
                            .child(
                                div()
                                    .text_size(BODY)
                                    .line_height(relative(1.5))
                                    .text_color(theme.muted_foreground)
                                    .child(text!(
                                        "Drop a folder on this window, or select one. You can \
                                         undo commits, merges, rebases, and resets with ⌘Z."
                                    )),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("open")
                                    .primary()
                                    .icon(IconName::FolderOpen)
                                    .label("Open…")
                                    .tooltip_with_action(
                                        "Open a repository on this Mac",
                                        &OpenRepository,
                                        Some(WINDOW_CONTEXT),
                                    )
                                    .on_click(dispatch(OpenRepository)),
                            )
                            .child(
                                Button::new("clone")
                                    .outline()
                                    .icon(IconName::Download)
                                    .label("Clone…")
                                    .tooltip("Copy a repository from a server")
                                    .on_click(dispatch(CloneRepository)),
                            )
                            .child(
                                Button::new("create")
                                    .outline()
                                    .icon(IconName::FolderPlus)
                                    .label("Create…")
                                    .tooltip("Create an empty repository")
                                    .on_click(dispatch(CreateRepository)),
                            ),
                    )
                    .children(has_rows.then(|| {
                        v_flex()
                            .gap_1()
                            .child(caption("Recent", cx).font_semibold().px_2())
                            .child(v_flex().id("repositories").role(Role::List).children(rows))
                    })),
            )
            .into_any_element()
    }
}

fn render_repository(index: usize, path: PathBuf, cx: &mut Context<Shell>) -> AnyElement {
    let (name, location) = format::name_and_location(&path);
    let theme = cx.theme();
    h_flex()
        .id(("repository", index))
        .group("repository")
        .role(Role::ListItem)
        .aria_label(format!("Open {name}"))
        .aria_description(location.clone())
        .h_9()
        .px_2()
        .gap_2()
        .rounded(theme.radius)
        .text_size(BODY)
        .hover(|this| this.bg(theme.muted))
        .child(quiet_icon(IconName::FolderGit2, cx))
        .child(button_line("name", name).flex_none().max_w_64())
        .child(button_line_caption("location", location, cx).flex_1())
        .child(
            div()
                .invisible()
                .group_hover("repository", |this| this.visible())
                .child(
                    icon_button(("forget", index), IconName::X, "Remove from the list")
                        .xsmall()
                        .on_click({
                            let path = path.clone();
                            move |_, _, cx| {
                                cx.stop_propagation();
                                forget(&path, cx);
                            }
                        }),
                ),
        )
        .on_click(cx.listener(move |this, _, window, cx| this.open(path.clone(), window, cx)))
        .into_any_element()
}

fn forget(path: &Path, cx: &mut App) {
    Settings::update(cx, |values| values.forget(path));
}
