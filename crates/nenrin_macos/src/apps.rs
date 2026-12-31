//! Files, folders, and the apps that open them.

use std::path::{Path, PathBuf};

use objc2::rc::Retained;
use objc2_app_kit::{NSWorkspace, NSWorkspaceOpenConfiguration};
use objc2_foundation::{NSArray, NSString, NSURL};

/// An app that can open a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct App {
    /// The name.
    pub name: &'static str,
    /// The identifier of the bundle.
    pub identifier: &'static str,
}

const fn app(name: &'static str, identifier: &'static str) -> App {
    App { name, identifier }
}

/// The terminals that open a folder in a shell. macOS always contains the last
/// one.
pub const TERMINALS: &[App] = &[
    app("Ghostty", "com.mitchellh.ghostty"),
    app("iTerm", "com.googlecode.iterm2"),
    app("Warp", "dev.warp.Warp-Stable"),
    app("WezTerm", "com.github.wez.wezterm"),
    app("kitty", "net.kovidgoyal.kitty"),
    app("Alacritty", "org.alacritty"),
    app("Terminal", "com.apple.Terminal"),
];

/// The editors that open a folder as a project.
pub const EDITORS: &[App] = &[
    app("Zed", "dev.zed.Zed"),
    app("Visual Studio Code", "com.microsoft.VSCode"),
    app("Cursor", "com.todesktop.230313mzl4w4u92"),
    app("IntelliJ IDEA", "com.jetbrains.intellij"),
    app("RustRover", "com.jetbrains.rustrover"),
    app("WebStorm", "com.jetbrains.WebStorm"),
    app("GoLand", "com.jetbrains.goland"),
    app("PyCharm", "com.jetbrains.pycharm"),
    app("Sublime Text", "com.sublimetext.4"),
    app("Nova", "com.panic.Nova"),
    app("Xcode", "com.apple.dt.Xcode"),
];

/// Returns the apps of a list that are on this Mac.
pub fn installed(apps: &[App]) -> Vec<App> {
    apps.iter()
        .copied()
        .filter(|app| url_of(app).is_some())
        .collect()
}

/// Opens a folder with an app. Returns whether the app is on this Mac.
pub fn open_folder(folder: &Path, app: &App) -> bool {
    let Some(url) = url_of(app) else {
        return false;
    };
    let folders = NSArray::from_retained_slice(&[file_url(folder)]);
    NSWorkspace::sharedWorkspace().openURLs_withApplicationAtURL_configuration_completionHandler(
        &folders,
        &url,
        &NSWorkspaceOpenConfiguration::configuration(),
        None,
    );
    true
}

/// Selects a file or a folder in the Finder.
pub fn reveal_in_finder(file: &Path) {
    NSWorkspace::sharedWorkspace()
        .activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[file_url(file)]));
}

/// Returns the path of a URL that starts with `file:`.
pub fn file_from_url(url: &str) -> Option<PathBuf> {
    let url = NSURL::URLWithString(&NSString::from_str(url))?;
    let path = url.isFileURL().then(|| url.path())??;
    Some(PathBuf::from(path.to_string()))
}

fn url_of(app: &App) -> Option<Retained<NSURL>> {
    NSWorkspace::sharedWorkspace()
        .URLForApplicationWithBundleIdentifier(&NSString::from_str(app.identifier))
}

fn file_url(file: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&file.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_url_becomes_a_path() {
        assert_eq!(
            file_from_url("file:///Users/me/My%20project/"),
            Some(PathBuf::from("/Users/me/My project"))
        );
        assert_eq!(file_from_url("https://example.com/project"), None);
    }

    #[test]
    fn every_mac_has_a_terminal() {
        assert!(
            installed(TERMINALS)
                .iter()
                .any(|app| app.name == "Terminal")
        );
        assert!(installed(&[app("Missing", "io.github.seijikohara.missing")]).is_empty());
    }
}
