//! The settings of the app.
//!
//! macOS keeps the settings in the user defaults. The app reads them at the
//! start, and writes them after every change.

use std::path::{Path, PathBuf};

use gpui_kit::{App, Global, Pixels, component::Theme, px};
use nenrin_git::PullMode;
use nenrin_macos::{EDITORS, TERMINALS};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The key in the user defaults.
const KEY: &str = "settings";
/// The key for a text that the app cannot read. A user can repair the text.
const DAMAGED_KEY: &str = "settings.damaged";
/// The number of repositories that the app remembers.
const REPOSITORY_LIMIT: usize = 100;
/// The text sizes in pixels, from the smallest to the largest.
const TEXT_SIZES: [u8; 9] = [12, 13, 14, 15, 16, 17, 18, 20, 22];
const DEFAULT_TEXT_SIZE: u8 = 16;

/// The values that a user can change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Values {
    /// How the command Pull combines the commits.
    pub pull: Pull,
    /// How the app shows the two versions of a file.
    pub diff_layout: DiffLayout,
    /// Whether long lines continue in the next row.
    pub wraps_lines: bool,
    /// Whether the differences leave out changes of spaces.
    pub ignores_spaces: bool,
    /// The size of the text in pixels.
    pub text_size: u8,
    /// The identifier of the terminal. `None` means the first installed one.
    pub terminal: Option<String>,
    /// The identifier of the editor. `None` means the first installed one.
    pub editor: Option<String>,
    /// The repositories. The first one was open most recently.
    pub repositories: Vec<PathBuf>,
    /// Whether the window shows only the current page.
    pub hides_sidebar: bool,
    /// The values that only another version of the app knows. A change must not
    /// remove them.
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

/// How the command Pull combines the commits of both branches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Pull {
    /// Only moves the branch forward. If both branches have new commits, a dialog
    /// offers a rebase or a merge.
    #[default]
    FastForward,
    /// Moves the local commits on top of the remote commits.
    Rebase,
    /// Creates a merge commit.
    Merge,
}

/// How the app shows the two versions of a file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiffLayout {
    /// Both versions in one column.
    #[default]
    Unified,
    /// Both versions side by side.
    Split,
}

/// The current settings.
#[derive(Debug)]
pub struct Settings {
    values: Values,
    is_saved: bool,
}

impl Global for Settings {}

impl Default for Values {
    fn default() -> Self {
        Self {
            pull: Pull::default(),
            diff_layout: DiffLayout::default(),
            wraps_lines: false,
            ignores_spaces: false,
            text_size: DEFAULT_TEXT_SIZE,
            terminal: None,
            editor: None,
            repositories: Vec::new(),
            hides_sidebar: false,
            other: Map::new(),
        }
    }
}

impl Values {
    /// Reads every value on its own. A value that another version of the app
    /// wrote must not reset all other values.
    ///
    /// # Errors
    ///
    /// The function fails if the text is not a list of values.
    fn read(text: &str) -> serde_json::Result<Self> {
        let saved: Map<String, Value> = serde_json::from_str(text)?;
        let mut values = Self::default();
        for (name, value) in saved {
            let Ok(Value::Object(mut fields)) = serde_json::to_value(&values) else {
                break;
            };
            fields.insert(name.clone(), value);
            match serde_json::from_value(Value::Object(fields)) {
                Ok(changed) => values = changed,
                Err(error) => log::warn!("the setting {name} is not valid: {error}"),
            }
        }
        Ok(values)
    }

    /// Moves a repository to the start of the list, or adds it.
    pub fn remember(&mut self, repository: &Path) {
        self.forget(repository);
        self.repositories.insert(0, repository.to_owned());
        self.repositories.truncate(REPOSITORY_LIMIT);
    }

    /// Removes a repository from the list.
    pub fn forget(&mut self, repository: &Path) {
        self.repositories.retain(|known| known != repository);
    }

    /// Selects the next larger or smaller text.
    pub fn change_text_size(&mut self, is_larger: bool) {
        let larger = TEXT_SIZES.iter().find(|size| **size > self.text_size);
        let smaller = TEXT_SIZES.iter().rfind(|size| **size < self.text_size);
        if let Some(size) = if is_larger { larger } else { smaller } {
            self.text_size = *size;
        }
    }

    /// Selects the text size of a new installation.
    pub fn reset_text_size(&mut self) {
        self.text_size = DEFAULT_TEXT_SIZE;
    }

    fn text_size(&self) -> Pixels {
        // A damaged file must not make the window unusable.
        let limits = (TEXT_SIZES[0], TEXT_SIZES[TEXT_SIZES.len() - 1]);
        px(f32::from(self.text_size.clamp(limits.0, limits.1)))
    }

    /// Returns the terminal that opens folders.
    pub fn terminal(&self) -> Option<nenrin_macos::App> {
        selected(TERMINALS, self.terminal.as_deref())
    }

    /// Returns the editor that opens folders.
    pub fn editor(&self) -> Option<nenrin_macos::App> {
        selected(EDITORS, self.editor.as_deref())
    }
}

/// Reads the saved text. `keep` receives a text without readable values, because the
/// next change replaces it.
fn restore(text: &str, keep: impl FnOnce(&str)) -> Values {
    Values::read(text).unwrap_or_else(|error| {
        log::error!("the settings are not readable: {error}");
        keep(text);
        Values::default()
    })
}

/// Returns the selected app, or the first installed one.
fn selected(apps: &[nenrin_macos::App], identifier: Option<&str>) -> Option<nenrin_macos::App> {
    let installed = nenrin_macos::installed(apps);
    installed
        .iter()
        .find(|app| Some(app.identifier) == identifier)
        .or(installed.first())
        .copied()
}

impl Pull {
    /// All modes in the order of the settings.
    pub const ALL: [Self; 3] = [Self::FastForward, Self::Rebase, Self::Merge];

    /// Returns the mode for the Git engine.
    pub fn mode(self) -> PullMode {
        match self {
            Self::FastForward => PullMode::FastForward,
            Self::Rebase => PullMode::Rebase,
            Self::Merge => PullMode::Merge,
        }
    }

    /// Returns the name.
    pub fn label(self) -> &'static str {
        match self {
            Self::FastForward => "Fast-forward only",
            Self::Rebase => "Rebase",
            Self::Merge => "Merge",
        }
    }
}

impl Settings {
    /// Reads the settings, and makes them available.
    pub fn load(cx: &mut App) {
        let values = nenrin_macos::read_text(KEY).map(|text| {
            restore(&text, |damaged| {
                nenrin_macos::write_text(DAMAGED_KEY, damaged);
            })
        });
        Self::install(values.unwrap_or_default(), true, cx);
    }

    /// Makes settings available that the app never saves.
    pub fn temporary(values: Values, cx: &mut App) {
        Self::install(values, false, cx);
    }

    fn install(values: Values, is_saved: bool, cx: &mut App) {
        apply_text_size(&values, cx);
        cx.set_global(Self { values, is_saved });
    }

    /// Returns the current values.
    pub fn get(cx: &App) -> &Values {
        &cx.global::<Self>().values
    }

    /// Changes the values, and saves them.
    pub fn update(cx: &mut App, change: impl FnOnce(&mut Values)) {
        let mut values = Self::get(cx).clone();
        change(&mut values);
        if values == *Self::get(cx) {
            return;
        }
        let is_saved = cx.global::<Self>().is_saved;
        if is_saved {
            match serde_json::to_string(&values) {
                Ok(text) => nenrin_macos::write_text(KEY, &text),
                Err(error) => log::error!("the settings are not saved: {error}"),
            }
        }
        apply_text_size(&values, cx);
        // The assignment informs the observers of the global.
        cx.set_global(Self { values, is_saved });
    }
}

fn apply_text_size(values: &Values, cx: &mut App) {
    let size = values.text_size();
    if cx.has_global::<Theme>() && Theme::global(cx).font_size != size {
        Theme::update(cx, |theme| theme.font_size = size);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_latest_repository_is_the_first() {
        let mut values = Values::default();
        for name in ["/a", "/b", "/a"] {
            values.remember(Path::new(name));
        }
        assert_eq!(values.repositories, [Path::new("/a"), Path::new("/b")]);
        values.forget(Path::new("/a"));
        assert_eq!(values.repositories, [Path::new("/b")]);
    }

    #[test]
    fn the_list_of_repositories_has_a_limit() {
        let mut values = Values::default();
        for number in 0..=REPOSITORY_LIMIT {
            values.remember(Path::new(&number.to_string()));
        }
        assert_eq!(values.repositories.len(), REPOSITORY_LIMIT);
        assert_eq!(values.repositories[0], Path::new("100"));
    }

    #[test]
    fn the_text_size_has_limits() {
        let mut values = Values::default();
        for _ in 0..20 {
            values.change_text_size(true);
        }
        assert_eq!(values.text_size, 22);
        for _ in 0..20 {
            values.change_text_size(false);
        }
        assert_eq!(values.text_size, 12);
        values.reset_text_size();
        assert_eq!(values.text_size, DEFAULT_TEXT_SIZE);
        values.text_size = 200;
        assert_eq!(values.text_size(), px(22.));
    }

    #[test]
    fn missing_and_invalid_values_are_no_problem() {
        let expected = Values {
            wraps_lines: true,
            ..Values::default()
        };
        let read = Values::read(r#"{"wraps_lines":true}"#).unwrap();
        assert_eq!(read, expected);
        // A later version can add a mode.
        let text = r#"{"pull":"Octopus","wraps_lines":true,"text_size":"big"}"#;
        assert_eq!(Values::read(text).unwrap(), expected);
        let text = serde_json::to_string(&expected).unwrap();
        assert_eq!(Values::read(&text).unwrap(), expected);
    }

    #[test]
    fn a_change_keeps_the_values_of_another_version() {
        let mut values = Values::read(r#"{"tabs":{"width":8},"wraps_lines":true}"#).unwrap();
        values.wraps_lines = false;
        let text = serde_json::to_string(&values).unwrap();
        let saved: Map<String, Value> = serde_json::from_str(&text).unwrap();
        assert_eq!(saved["tabs"]["width"], 8);
        assert_eq!(saved["wraps_lines"], false);
        assert_eq!(Values::read(&text).unwrap(), values);
    }

    #[test]
    fn a_damaged_text_stays_available() {
        for text in ["{", "", "[]", r#"{"wraps_lines":true"#] {
            let mut damaged = None;
            let values = restore(text, |text| damaged = Some(text.to_owned()));
            assert_eq!(values, Values::default(), "{text}");
            assert_eq!(damaged.as_deref(), Some(text));
        }
        restore("{}", |_| panic!("the text is valid"));
    }
}
