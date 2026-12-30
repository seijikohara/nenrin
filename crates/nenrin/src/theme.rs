//! The colors and the text sizes.
//!
//! The file `theme.json` contains the colors of the components. This module adds
//! the colors that only a Git client needs.

use gpui_kit::{
    Anchor, App, Global, Hsla, Pixels, Rems, WindowAppearance,
    component::{ActiveTheme as _, Theme, ThemeConfig, ThemeMode, ThemeSet},
    px, rems, rgb,
};
use nenrin_git::ChangeKind;
use std::rc::Rc;

/// The text size of titles.
pub const TITLE: Rems = rems(1.0625);
/// The text size of lists and controls.
pub const BODY: Rems = rems(0.8125);
/// The text size of secondary information.
pub const CAPTION: Rems = rems(0.71875);

/// The height of the title bar. Its controls need more space than a title.
pub const TITLE_BAR_HEIGHT: Pixels = px(48.);
/// The height of the status bar.
pub const STATUS_BAR_HEIGHT: Pixels = px(30.);
/// The distance between a notification and the bars around it.
const NOTIFICATION_MARGIN: Pixels = px(16.);

const THEMES: &str = include_str!("../assets/theme.json");
/// The number of colors for the lines of a history.
const LANE_COUNT: usize = 8;

/// The colors of the lines in a history. They are traditional colors of Japan:
/// asagi, kikyo, yamabuki, akane, wakatake, kaki, nadeshiko, and ruri.
const LIGHT_LANES: [u32; LANE_COUNT] = [
    0x0B8A97, 0x5B55A6, 0xC28A00, 0xB7282E, 0x2F8F57, 0xD45A24, 0xC2508A, 0x4C6FB5,
];
const DARK_LANES: [u32; LANE_COUNT] = [
    0x45BAC5, 0xA9A2E8, 0xE8B93C, 0xEB7177, 0x6CCB95, 0xF08A55, 0xEE8DBB, 0x86B4F0,
];

/// The themes of the light and the dark appearance.
struct Themes {
    light: Rc<ThemeConfig>,
    dark: Rc<ThemeConfig>,
}

impl Global for Themes {}

/// Installs the colors, and follows the appearance of macOS.
///
/// Call the function once, after `gpui_kit::init`.
pub fn init(cx: &mut App) {
    let (light, dark) = load();
    cx.set_global(Themes {
        light: Rc::new(light),
        dark: Rc::new(dark),
    });
    apply(cx.window_appearance(), cx);
}

/// Changes the colors to an appearance.
pub fn apply(appearance: WindowAppearance, cx: &mut App) {
    let themes = cx.global::<Themes>();
    let (light, dark) = (themes.light.clone(), themes.dark.clone());
    Theme::update(cx, |theme| {
        theme.light_theme = light;
        theme.dark_theme = dark;
    });
    Theme::change(appearance, None, cx);
    Theme::update(cx, |theme| {
        // The buttons of the pages are at the top. A notification there would
        // cover them.
        theme.notification.placement = Anchor::BottomRight;
        theme.notification.margins.bottom = STATUS_BAR_HEIGHT + NOTIFICATION_MARGIN;
    });
}

fn load() -> (ThemeConfig, ThemeConfig) {
    let set: ThemeSet = serde_json::from_str(THEMES).expect("the embedded themes are valid");
    let find = |mode| {
        set.themes
            .iter()
            .find(|theme| theme.mode == mode)
            .expect("the file contains both themes")
            .clone()
    };
    (find(ThemeMode::Light), find(ThemeMode::Dark))
}

/// Returns the color of a line in a history.
pub fn lane_color(number: u16, cx: &App) -> Hsla {
    let lanes = if cx.theme().is_dark() {
        DARK_LANES
    } else {
        LIGHT_LANES
    };
    rgb(lanes[usize::from(number) % LANE_COUNT]).into()
}

/// Returns the color that marks how a file changed.
pub fn change_color(kind: ChangeKind, cx: &App) -> Hsla {
    let theme = cx.theme();
    match kind {
        ChangeKind::Added | ChangeKind::Untracked => theme.green,
        ChangeKind::Modified | ChangeKind::TypeChanged => theme.yellow,
        ChangeKind::Deleted => theme.red,
        ChangeKind::Renamed | ChangeKind::Copied => theme.magenta,
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Rgba, TestAppContext};

    use super::*;

    /// The contrast that WCAG 2.2 requires for text.
    const TEXT: f32 = 4.5;
    /// The contrast that WCAG 2.2 requires for graphical objects.
    const GRAPHICS: f32 = 3.;

    fn luminance(color: Hsla) -> f32 {
        let Rgba { r, g, b, .. } = color.into();
        let linear = |value: f32| {
            if value <= 0.039_28 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.212_6 * linear(r) + 0.715_2 * linear(g) + 0.072_2 * linear(b)
    }

    fn contrast(first: Hsla, second: Hsla) -> f32 {
        let (first, second) = (luminance(first), luminance(second));
        (first.max(second) + 0.05) / (first.min(second) + 0.05)
    }

    /// Returns the color that a person sees for a translucent color on a surface.
    fn composite(color: Hsla, surface: Hsla) -> Hsla {
        surface.blend(color)
    }

    #[gpui_kit::test]
    fn every_color_is_readable(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
            for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
                apply(appearance, cx);
                let theme = cx.theme();
                let surfaces = [
                    theme.background,
                    theme.sidebar,
                    theme.list_hover,
                    composite(theme.list_active, theme.background),
                ];
                let texts = [
                    theme.foreground,
                    theme.muted_foreground,
                    theme.link,
                    theme.red,
                    theme.green,
                    theme.yellow,
                    theme.magenta,
                ];
                for surface in surfaces {
                    for text in texts {
                        let contrast = contrast(text, surface);
                        assert!(
                            contrast >= TEXT,
                            "{appearance:?}: {text} on {surface} has {contrast:.2}"
                        );
                    }
                }
                assert!(contrast(theme.primary_foreground, theme.primary) >= TEXT);
                assert!(contrast(theme.danger_foreground, theme.danger) >= TEXT);
                for lane in 0..LANE_COUNT as u16 {
                    assert!(contrast(lane_color(lane, cx), theme.background) >= GRAPHICS);
                }
            }
        });
    }
}
