//! The settings, and the information about the app.

use std::{
    path::PathBuf,
    sync::{Arc, LazyLock},
};

use gpui_kit::{
    App, AppContext as _, Axis, Context, Entity, Focusable as _, Image, ImageFormat, IntoElement,
    ParentElement as _, Rems, Render, SharedString, Styled as _, Subscription, Window,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
        button::Button,
        dialog::DialogEntrance,
        h_flex,
        radio::{Radio, RadioGroup},
        setting::{
            AnySettingField, SettingField, SettingGroup, SettingItem, SettingPage,
            Settings as Pages, SettingsState,
        },
        v_flex,
    },
    div, img, px, rems, text,
};
use nenrin_macos::{EDITORS, TERMINALS};

use super::explained_option;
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
/// The width of the settings.
const WIDTH: f32 = 760.;
/// The height of the pages with the settings. The smallest window has room for
/// the pages and for the largest title.
const HEIGHT: f32 = 360.;
/// The width of the list with the pages. The width follows the size of the text.
const PAGE_LIST_WIDTH: Rems = rems(11.5);
const DIFF_LAYOUTS: [(DiffLayout, &str); 2] = [
    (DiffLayout::Unified, "Unified"),
    (DiffLayout::Split, "Split"),
];

static ICON: LazyLock<Arc<Image>> = LazyLock::new(|| {
    let image = include_bytes!("../../../../../docs/images/icon.png");
    Arc::new(Image::from_bytes(ImageFormat::Png, image.to_vec()))
});

/// The settings. Every change applies at once.
struct SettingsView {
    pages: Entity<SettingsState>,
    /// The installed apps.
    terminals: Vec<nenrin_macos::App>,
    editors: Vec<nenrin_macos::App>,
    _changes: Subscription,
}

/// Shows the settings.
pub fn open(window: &mut Window, cx: &mut App) {
    let pages = cx.new(|cx| SettingsState::new(window, cx));
    let view = cx.new(|cx| SettingsView {
        pages: pages.clone(),
        terminals: nenrin_macos::installed(TERMINALS),
        editors: nenrin_macos::installed(EDITORS),
        _changes: cx.observe_global::<Settings>(|_, cx| cx.notify()),
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("Settings")
            .w(px(WIDTH))
            .entrance(DialogEntrance::FadeSlide)
            // The Return key in the search must not close the dialog.
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
    // The dialog takes the focus when it appears for the first time.
    window.defer(cx, move |window, cx| {
        pages.focus_handle(cx).focus(window, cx);
    });
}

/// Returns a page without the button that resets its settings.
fn page(
    title: &'static str,
    icon: IconName,
    items: impl IntoIterator<Item = SettingItem>,
) -> SettingPage {
    SettingPage::new(title)
        .icon(Icon::new(icon))
        .resettable(false)
        .group(SettingGroup::new().items(items))
}

fn item<F: AnySettingField + 'static>(title: &'static str, field: F) -> SettingItem {
    SettingItem::new(title, field).id(title)
}

/// Returns a setting that is on or off.
fn switch(
    title: &'static str,
    read: fn(&Values) -> bool,
    write: fn(&mut Values, bool),
) -> SettingItem {
    let field = SettingField::switch(
        move |cx| read(Settings::get(cx)),
        move |is_on, cx| Settings::update(cx, |values| write(values, is_on)),
    );
    item(title, field)
}

/// Returns a setting for an app that opens folders.
fn app(
    title: &'static str,
    apps: &[nenrin_macos::App],
    read: fn(&Values) -> Option<nenrin_macos::App>,
    write: fn(&mut Values, String),
) -> SettingItem {
    if apps.is_empty() {
        let text = format!("Nenrin found no {}", title.to_lowercase());
        return item(
            title,
            SettingField::render(move |_, _, cx| caption(text.clone(), cx)),
        );
    }
    let options = apps
        .iter()
        .map(|app| (app.identifier.into(), app.name.into()));
    let field = SettingField::dropdown(
        options.collect(),
        move |cx| {
            read(Settings::get(cx)).map_or_else(SharedString::default, |app| app.identifier.into())
        },
        move |app, cx| Settings::update(cx, |values| write(values, app.to_string())),
    );
    item(title, field)
}

fn pull() -> SettingItem {
    let field = SettingField::render(|_, _, cx| {
        let current = Settings::get(cx).pull;
        let modes = Pull::ALL.map(|mode| {
            let effect = match mode {
                Pull::FastForward => {
                    "Offers a rebase or a merge if both branches have new commits."
                }
                Pull::Rebase => "Moves your commits after the new commits of the remote.",
                Pull::Merge => "Creates a merge commit if both branches have new commits.",
            };
            explained_option(Radio::from(mode.label()), effect, cx)
        });
        RadioGroup::vertical("pull")
            .children(modes)
            .selected_index(Pull::ALL.iter().position(|mode| *mode == current))
            .on_change(|index, _, cx| {
                Settings::update(cx, |values| values.pull = Pull::ALL[*index]);
            })
    });
    item("Pull", field).layout(Axis::Vertical)
}

fn diff_layout() -> SettingItem {
    let field = SettingField::render(|_, _, cx| {
        let current = Settings::get(cx).diff_layout;
        RadioGroup::horizontal("diff-layout")
            .children(DIFF_LAYOUTS.map(|(_, label)| label))
            .selected_index(
                DIFF_LAYOUTS
                    .iter()
                    .position(|(layout, _)| *layout == current),
            )
            .on_change(|index, _, cx| {
                Settings::update(cx, |values| values.diff_layout = DIFF_LAYOUTS[*index].0);
            })
    });
    item("Layout", field)
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let general = [
            item(
                "Text size",
                SettingField::render(|_, _, cx| render_text_size(Settings::get(cx))),
            ),
            app(
                "Terminal",
                &self.terminals,
                Values::terminal,
                |values, app| {
                    values.terminal = Some(app);
                },
            ),
            app("Editor", &self.editors, Values::editor, |values, app| {
                values.editor = Some(app);
            }),
        ];
        let differences = [
            diff_layout(),
            switch(
                "Wrap lines",
                |values| values.wraps_lines,
                |values, is_on| values.wraps_lines = is_on,
            ),
            switch(
                "Ignore changes of spaces",
                |values| values.ignores_spaces,
                |values, is_on| values.ignores_spaces = is_on,
            ),
        ];
        div()
            .h(px(HEIGHT))
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
            .child(
                Pages::new("settings")
                    .state(&self.pages)
                    .sidebar_width(PAGE_LIST_WIDTH.to_pixels(window.rem_size()))
                    .page(page("General", IconName::Settings, general))
                    .page(page("Git", IconName::GitBranch, [pull()]))
                    .page(page("Differences", IconName::FileDiff, differences)),
            )
    }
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
                .child(text!(format!("{} px", values.text_size))),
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
                            .child(
                                div()
                                    .text_size(TITLE)
                                    .font_semibold()
                                    .child(text!("Nenrin")),
                            )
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

    /// The button in the title of the settings.
    const CLOSE: &str = "Close";

    #[gpui_kit::test]
    fn the_settings_need_no_button_to_close(cx: &mut TestAppContext) {
        let mut window = TestWindow::empty(cx);
        for close in [
            |window: &mut TestWindow| window.press("escape"),
            |window: &mut TestWindow| window.click(CLOSE),
        ] {
            window.press("cmd-,");
            assert!(window.has(CLOSE));
            assert!(!window.has("Done"));
            close(&mut window);
            assert!(!window.has(CLOSE));
        }
    }

    #[gpui_kit::test]
    fn every_change_applies_at_once(cx: &mut TestAppContext) {
        let mut window = TestWindow::empty(cx);
        let values = |window: &mut TestWindow| window.update(|_, cx| Settings::get(cx).clone());
        window.press("cmd-,");
        window.click("Differences");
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

        window.click("Git");
        for mode in [Pull::Rebase, Pull::Merge, Pull::FastForward] {
            window.click(mode.label());
            assert_eq!(values(&mut window).pull, mode);
        }
        window.click(CLOSE);
        assert!(!window.has(CLOSE));
    }

    #[gpui_kit::test]
    fn the_keyboard_reaches_every_page(cx: &mut TestAppContext) {
        let mut window = TestWindow::empty(cx);
        window.press("cmd-,");
        // The dialog starts at the search. The list with the pages is the next stop.
        window.press("tab");
        for (key, control) in [("down", "Rebase"), ("down", "Split"), ("up", "Rebase")] {
            window.press(key);
            window.press("enter");
            assert!(window.has(control), "{control}");
        }
        window.press("tab");
        assert_eq!(window.is_focused(Pull::FastForward.label()), Some(true));
    }

    #[gpui_kit::test]
    fn the_search_finds_a_setting(cx: &mut TestAppContext) {
        let mut window = TestWindow::empty(cx);
        window.press("cmd-,");
        assert!(!window.has("Wrap lines"));
        window.insert("wrap");
        assert!(window.has("Wrap lines"));
        assert!(!window.has("Git"));
        window.press("enter");
        assert!(window.has(CLOSE), "the Return key keeps the settings open");
        // The Escape key clears the search first.
        window.press("escape");
        assert!(window.has("Git"));
        window.press("escape");
        assert!(!window.has(CLOSE));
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
        let current = window.update(|_, cx| Settings::get(cx).terminal().unwrap());
        window.click(&format!("Terminal: {}", current.name));
        let apps = nenrin_macos::installed(TERMINALS);
        // Every Mac has this terminal.
        let terminal = "com.apple.Terminal";
        assert!(apps.iter().any(|app| app.identifier == terminal));
        for app in &apps {
            assert!(window.has(app.name), "{}", app.name);
        }
        let app = apps.iter().find(|app| app.identifier == terminal).unwrap();
        window.click(app.name);
        let saved = window.update(|_, cx| Settings::get(cx).terminal.clone());
        assert_eq!(saved.as_deref(), Some(terminal));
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
