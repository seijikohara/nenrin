//! The settings, and the information about the app.

use std::{
    path::PathBuf,
    sync::{Arc, LazyLock},
};

use gpui_kit::{
    App, AppContext as _, Context, Div, Entity, Image, ImageFormat, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window,
    component::{
        Disableable as _, IndexPath, Sizable as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::{DialogEntrance, DialogFooter},
        h_flex,
        select::{Select, SelectEvent, SelectItem, SelectState},
        switch::Switch,
        tab::{Tab, TabBar},
        v_flex,
    },
    div, img, px,
};
use nenrin_macos::{EDITORS, TERMINALS};

use super::{WIDTH, close_button, hint};
use crate::{
    actions::WEBSITE,
    assets::IconName,
    settings::{DiffLayout, Pull, Settings, Values},
    theme::{BODY, TITLE},
    ui::elements::{caption, icon_button},
};

/// The version of the app. `script/bundle` passes the version of a published
/// build to the compiler.
const VERSION: &str = match option_env!("NENRIN_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};
/// Identifies the build. `script/bundle` passes the value to the compiler.
const BUILD: Option<&str> = option_env!("NENRIN_BUILD");
/// The file that `script/bundle` adds to the app, relative to the executable.
const THIRD_PARTY_LICENSES: &str = "../Resources/ThirdPartyLicenses.txt";

const ABOUT_WIDTH: f32 = 360.;
const ICON_SIZE: f32 = 80.;
/// The width of the lists of apps and modes.
const SELECT_WIDTH: f32 = 184.;

static ICON: LazyLock<Arc<Image>> = LazyLock::new(|| {
    let image = include_bytes!("../../../../../docs/images/icon.png");
    Arc::new(Image::from_bytes(ImageFormat::Png, image.to_vec()))
});

/// An item in a list of the settings.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Choice<T> {
    label: &'static str,
    value: T,
}

impl<T: Clone + PartialEq> SelectItem for Choice<T> {
    type Value = T;

    fn title(&self) -> SharedString {
        self.label.into()
    }

    fn value(&self) -> &T {
        &self.value
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div().text_size(BODY).child(self.label)
    }
}

type Choices<T> = Entity<SelectState<Vec<Choice<T>>>>;

/// The fields of the settings. Every change applies at once.
struct SettingsView {
    pull: Choices<Pull>,
    /// The identifiers of the installed apps.
    terminal: Choices<&'static str>,
    editor: Choices<&'static str>,
    has_editor: bool,
    _changes: Subscription,
}

/// Shows the settings.
pub fn open(window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| SettingsView::new(window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("Settings")
            .w(px(WIDTH))
            .entrance(DialogEntrance::FadeSlide)
            .child(view.clone())
            .footer(DialogFooter::new().child(close_button("done", "Done").primary()))
    });
}

/// Creates a list that writes its selection to the settings.
fn choices<T: Clone + PartialEq + 'static>(
    choices: Vec<Choice<T>>,
    selected: Option<T>,
    write: impl Fn(&mut Values, T) + 'static,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> Choices<T> {
    let position = choices
        .iter()
        .position(|choice| Some(&choice.value) == selected.as_ref());
    let state = cx.new(|cx| SelectState::new(choices, position.map(IndexPath::new), window, cx));
    cx.subscribe(
        &state,
        move |_, _, SelectEvent::Confirm(value): &SelectEvent<Vec<Choice<T>>>, cx| {
            if let Some(value) = value.clone() {
                Settings::update(cx, |values| write(values, value));
            }
        },
    )
    .detach();
    state
}

/// Returns the apps on this Mac.
fn installed(apps: &[nenrin_macos::App]) -> Vec<Choice<&'static str>> {
    nenrin_macos::installed(apps)
        .into_iter()
        .map(|app| Choice {
            label: app.name,
            value: app.identifier,
        })
        .collect()
}

impl SettingsView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let values = Settings::get(cx).clone();
        let modes = Pull::ALL.map(|mode| Choice {
            label: mode.label(),
            value: mode,
        });
        let editors = installed(EDITORS);
        Self {
            has_editor: !editors.is_empty(),
            pull: choices(
                modes.into(),
                Some(values.pull),
                |values, mode| values.pull = mode,
                window,
                cx,
            ),
            terminal: choices(
                installed(TERMINALS),
                values.terminal().map(|app| app.identifier),
                |values, app| values.terminal = Some(app.to_owned()),
                window,
                cx,
            ),
            editor: choices(
                editors,
                values.editor().map(|app| app.identifier),
                |values, app| values.editor = Some(app.to_owned()),
                window,
                cx,
            ),
            _changes: cx.observe_global::<Settings>(|_, cx| cx.notify()),
        }
    }

    fn render_general(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pull = match Settings::get(cx).pull {
            Pull::FastForward => "Offers a rebase or a merge if both branches have new commits.",
            Pull::Rebase => "Moves your commits after the new commits of the remote.",
            Pull::Merge => "Creates a merge commit if both branches have new commits.",
        };
        let editor = if self.has_editor {
            select("editor", "Editor", &self.editor).into_any_element()
        } else {
            caption("Nenrin found no editor", cx).into_any_element()
        };
        section("General")
            .child(row(
                "Pull",
                Some(pull),
                select("pull", "Pull", &self.pull),
                cx,
            ))
            .child(row(
                "Terminal",
                None,
                select("terminal", "Terminal", &self.terminal),
                cx,
            ))
            .child(row("Editor", None, editor, cx))
    }

    fn render_appearance(cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let values = Settings::get(cx).clone();
        section("Appearance")
            .child(row("Text size", None, render_text_size(&values), cx))
            .child(row(
                "Differences",
                None,
                TabBar::new("diff-layout")
                    .segmented()
                    .small()
                    .selected_index(match values.diff_layout {
                        DiffLayout::Unified => 0,
                        DiffLayout::Split => 1,
                    })
                    .child(Tab::new().label("Unified"))
                    .child(Tab::new().label("Split"))
                    .on_click(|index, _, cx| {
                        let layout = if *index == 0 {
                            DiffLayout::Unified
                        } else {
                            DiffLayout::Split
                        };
                        Settings::update(cx, |values| values.diff_layout = layout);
                    }),
                cx,
            ))
            .child(row(
                "Wrap lines",
                None,
                Switch::new("wraps-lines")
                    .accessibility_label("Wrap lines")
                    .checked(values.wraps_lines)
                    .on_change(|is_on, _, cx| {
                        Settings::update(cx, |values| values.wraps_lines = *is_on);
                    }),
                cx,
            ))
            .child(row(
                "Ignore changes of spaces",
                None,
                Switch::new("ignores-spaces")
                    .accessibility_label("Ignore changes of spaces")
                    .checked(values.ignores_spaces)
                    .on_change(|is_on, _, cx| {
                        Settings::update(cx, |values| values.ignores_spaces = *is_on);
                    }),
                cx,
            ))
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_6()
            .child(self.render_general(cx))
            .child(Self::render_appearance(cx))
    }
}

fn section(title: &'static str) -> Div {
    v_flex().gap_1().child(
        div()
            .id(title)
            .role(Role::Heading)
            .pb_1()
            .text_size(BODY)
            .font_semibold()
            .child(title),
    )
}

/// Shows a setting with its control on the right side.
fn row(
    label: &'static str,
    explanation: Option<&'static str>,
    control: impl IntoElement,
    cx: &App,
) -> Div {
    h_flex()
        .min_h_9()
        .gap_4()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(div().text_size(BODY).child(label))
                .children(explanation.map(|explanation| hint(explanation, cx))),
        )
        .child(div().flex_none().child(control))
}

fn select<T: Clone + PartialEq + 'static>(
    id: &'static str,
    label: &'static str,
    state: &Choices<T>,
) -> impl IntoElement + use<T> {
    div()
        .w(px(SELECT_WIDTH))
        .child(Select::new(state).id(id).accessibility_label(label).small())
}

fn render_text_size(values: &Values) -> impl IntoElement + use<> {
    let button = |id, icon, label, is_larger| {
        let mut changed = values.clone();
        changed.change_text_size(is_larger);
        icon_button(id, icon, label)
            .disabled(changed == *values)
            .on_click(move |_, _, cx| {
                Settings::update(cx, |values| values.change_text_size(is_larger));
            })
    };
    h_flex()
        .gap_1()
        .child(button("smaller", IconName::Minus, "Smaller text", false))
        .child(
            div()
                .w_12()
                .text_center()
                .text_size(BODY)
                .child(format!("{} px", values.text_size)),
        )
        .child(button("larger", IconName::Plus, "Larger text", true))
}

/// Shows the version of the app.
pub fn about(window: &mut Window, cx: &mut App) {
    let licenses = third_party_licenses();
    window.open_dialog(cx, move |dialog, _, cx| {
        let licenses = licenses.clone();
        let link = |id, label, url: String| {
            Button::new(id)
                .outline()
                .small()
                .label(label)
                .on_click(move |_, _, cx| cx.open_url(&url))
        };
        dialog
            .w(px(ABOUT_WIDTH))
            .entrance(DialogEntrance::FadeSlide)
            .child(
                v_flex()
                    .items_center()
                    .gap_4()
                    .child(img(ICON.clone()).size(px(ICON_SIZE)))
                    .child(
                        v_flex()
                            .items_center()
                            .gap_1()
                            .child(div().text_size(TITLE).font_semibold().child("Nenrin"))
                            .child(caption(version(), cx))
                            .child(caption("Free software under the MIT License", cx)),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(link("website", "Website", WEBSITE.to_owned()))
                            .child(link(
                                "license",
                                "License",
                                format!("{WEBSITE}/blob/main/LICENSE"),
                            ))
                            .children(licenses.map(|file| {
                                Button::new("third-party-licenses")
                                    .outline()
                                    .small()
                                    .label("Libraries")
                                    .on_click(move |_, _, cx| cx.open_with_system(&file))
                            })),
                    ),
            )
    });
}

fn version() -> String {
    match BUILD {
        Some(build) => format!("Version {VERSION} ({build})"),
        None => format!("Version {VERSION}"),
    }
}

/// Returns the file with the licenses of the libraries. An executable outside a
/// bundle has no such file.
fn third_party_licenses() -> Option<PathBuf> {
    let executable = std::env::current_exe().ok()?;
    let file = executable.parent()?.join(THIRD_PARTY_LICENSES);
    file.is_file().then_some(file)
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::*;
    use crate::ui::dialogs::testing::TestWindow;

    #[gpui_kit::test]
    fn every_change_applies_at_once(cx: &mut TestAppContext) {
        let mut window = TestWindow::empty(cx);
        let values = |window: &mut TestWindow| window.update(|_, cx| Settings::get(cx).clone());
        window.press("cmd-,");
        for label in ["Split", "Wrap lines", "Ignore changes of spaces"] {
            window.click(label);
        }
        let changed = values(&mut window);
        assert_eq!(changed.diff_layout, DiffLayout::Split);
        assert!(changed.wraps_lines && changed.ignores_spaces);
        for label in ["Unified", "Wrap lines", "Ignore changes of spaces"] {
            window.click(label);
        }
        assert_eq!(values(&mut window), Values::default());

        window.click("Pull");
        window.click("Rebase");
        assert_eq!(values(&mut window).pull, Pull::Rebase);
        window.click("Done");
        assert!(!window.has("Done"));
    }

    #[gpui_kit::test]
    fn the_text_size_has_limits(cx: &mut TestAppContext) {
        let mut window = TestWindow::empty(cx);
        let size = |window: &mut TestWindow| window.update(|_, cx| Settings::get(cx).text_size);
        window.press("cmd-,");
        for label in ["Larger text", "Smaller text"] {
            let first = size(&mut window);
            while window.is_enabled(label) {
                let previous = size(&mut window);
                window.click(label);
                assert_ne!(size(&mut window), previous);
            }
            assert_ne!(size(&mut window), first);
        }
    }

    #[gpui_kit::test]
    fn the_lists_contain_only_installed_apps(cx: &mut TestAppContext) {
        let mut window = TestWindow::empty(cx);
        window.press("cmd-,");
        // Every Mac has this terminal.
        window.click("Terminal");
        let items = installed(TERMINALS);
        assert!(items.iter().any(|item| item.value == "com.apple.Terminal"));
        for item in items {
            assert!(window.has(item.label), "{}", item.label);
        }
    }

    #[gpui_kit::test]
    fn the_window_about_the_app_opens_its_pages(cx: &mut TestAppContext) {
        let mut window = TestWindow::empty(cx);
        window.update(|window, cx| {
            window.dispatch_action(Box::new(crate::actions::About), cx);
        });
        assert!(version().contains(VERSION));
        window.click("Website");
        assert_eq!(window.cx.opened_url().as_deref(), Some(WEBSITE));
        window.click("License");
        let license = format!("{WEBSITE}/blob/main/LICENSE");
        assert_eq!(window.cx.opened_url(), Some(license));
    }
}
