//! The Nenrin user interface.
#![allow(
    missing_docs,
    missing_debug_implementations,
    reason = "the library exists only for the app and its tests"
)]

pub mod actions;
pub mod assets;
pub mod drafts;
pub mod format;
pub mod model;
pub mod quit;
pub mod settings;
pub mod theme;
pub mod ui;

use std::{
    env,
    ffi::OsString,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    process::ExitCode,
};

use futures_channel::mpsc;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Entity, Pixels, QuitMode, Result, Size,
    TaskExt as _, TitlebarOptions, Window, WindowBounds, WindowOptions, component::TitleBar, point,
    px, size,
};
use nenrin_macos::WindowFrame;

use crate::{assets::Assets, quit::QuitQuestion, settings::Settings, ui::Shell};

/// Git starts the app with this variable to ask for a password.
pub const ASKPASS_VARIABLE: &str = "NENRIN_ASKPASS";

/// The running app locks the file, which is in the folder of the drafts.
const LOCK_FILE: &str = "lock";

const WINDOW_SIZE: Size<Pixels> = size(px(1_280.), px(800.));
const MIN_WINDOW_SIZE: Size<Pixels> = size(px(960.), px(600.));
/// The distance of the window buttons from the corner. The buttons are in the
/// middle of the title bar.
const WINDOW_BUTTONS: (f32, f32) = (16., 17.);

/// Shows a question of Git or SSH, and prints the answer.
pub fn answer_question() -> ExitCode {
    let question = env::args().nth(1).unwrap_or_default();
    match nenrin_macos::ask(&question) {
        Some(answer) => {
            println!("{answer}");
            ExitCode::SUCCESS
        }
        // The exit code tells Git that the user canceled the dialog.
        None => ExitCode::FAILURE,
    }
}

/// Runs the app until the user closes its window.
///
/// The arguments of the command line are folders to open. A second start shows
/// the window of the first one, and passes its folders on.
pub fn run() {
    let arguments = folders(env::args_os().skip(1));
    let lock = || match drafts::file() {
        Some(file) => open_lock(&file.with_file_name(LOCK_FILE)),
        None => Err(io::ErrorKind::NotFound.into()),
    };
    if nenrin_macos::show_earlier_instance(&arguments, lock) {
        return;
    }
    let (sender, folders) = mpsc::unbounded();
    for folder in arguments {
        // The receiver exists until the window closes.
        let _ = sender.unbounded_send(folder);
    }
    let app = gpui_kit::application()
        .with_assets(Assets)
        .with_quit_mode(QuitMode::Explicit);
    // The Dock and the Finder send folders, also at the start of the app.
    app.on_open_urls(move |urls| {
        for folder in urls
            .iter()
            .filter_map(|url| nenrin_macos::file_from_url(url))
        {
            // The receiver exists until the window closes.
            let _ = sender.unbounded_send(folder);
        }
    });
    let question = QuitQuestion::default();
    question.install();
    app.run(move |cx| {
        gpui_kit::init(cx);
        theme::init(cx);
        Settings::load(cx);
        actions::init(cx);
        let window = gpui_kit::open_window(window_options(cx), cx, |window, cx| {
            cx.new(|cx| {
                let mut shell = Shell::new(None, window, cx);
                if let Some(file) = drafts::file() {
                    shell.keep_drafts(file);
                }
                shell
            })
        });
        cx.spawn(async move |cx| {
            let (window, shell) = window.await?;
            cx.update(|cx| question.follow(window, &shell, cx));
            show(window, &shell, cx)?;
            open_folders(folders, window, &shell, cx).await
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

/// Opens the file that the running app locks, and keeps its content.
fn open_lock(file: &Path) -> io::Result<File> {
    drafts::create_folder(file)?;
    File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(file)
}

/// Returns the absolute paths of the arguments that are folders.
fn folders(arguments: impl Iterator<Item = OsString>) -> Vec<PathBuf> {
    arguments
        .filter_map(|argument| match fs::canonicalize(&argument) {
            Ok(folder) if folder.is_dir() => Some(folder),
            Ok(_) => {
                log::error!("{} is not a folder", argument.display());
                None
            }
            Err(error) => {
                log::error!("{} is not a folder: {error}", argument.display());
                None
            }
        })
        .collect()
}

/// Shows the window at its previous position, and saves all later positions.
fn show(window: AnyWindowHandle, shell: &Entity<Shell>, cx: &mut AsyncApp) -> Result<()> {
    let frame = window.update(cx, |_, window, _| WindowFrame::new(window))?;
    if let Some(frame) = frame {
        let minimum = (
            f64::from(MIN_WINDOW_SIZE.width),
            f64::from(MIN_WINDOW_SIZE.height),
        );
        frame.restore(minimum);
        frame.show();
    }
    window.update(cx, |_, window, cx| {
        shell.update(cx, |_, cx| {
            cx.observe_window_bounds(window, |_, window, _| save_frame(window))
                .detach();
        });
    })
}

/// A window in full-screen mode has no position, so the last frame stays saved.
fn save_frame(window: &Window) {
    if !window.is_fullscreen()
        && let Some(frame) = WindowFrame::new(window)
    {
        frame.save();
    }
}

/// Opens the folders of the command line, and the folders that the user drops on
/// the icon in the Dock.
async fn open_folders(
    mut folders: mpsc::UnboundedReceiver<PathBuf>,
    window: AnyWindowHandle,
    shell: &Entity<Shell>,
    cx: &mut AsyncApp,
) -> Result<()> {
    while let Ok(folder) = folders.recv().await {
        window.update(cx, |_, window, cx| {
            shell.update(cx, |shell, cx| shell.open(folder, window, cx));
            window.activate_window();
        })?;
    }
    Ok(())
}

fn window_options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, WINDOW_SIZE, cx)),
        // The window appears after it has the position of the previous start.
        show: false,
        window_min_size: Some(MIN_WINDOW_SIZE),
        titlebar: Some(TitlebarOptions {
            title: Some("Nenrin".into()),
            traffic_light_position: Some(point(px(WINDOW_BUTTONS.0), px(WINDOW_BUTTONS.1))),
            ..TitleBar::title_bar_options()
        }),
        ..TitleBar::window_options()
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    #[test]
    fn another_start_keeps_the_content_of_the_lock_file() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("Nenrin").join(LOCK_FILE);
        // The first start also creates the folder.
        open_lock(&file).unwrap().write_all(b"1").unwrap();
        let content = io::read_to_string(open_lock(&file).unwrap()).unwrap();
        assert_eq!(content, "1");
    }

    #[test]
    fn the_arguments_are_folders() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("file");
        fs::write(&file, "").unwrap();
        let arguments = [folder.path().into(), file.into(), "--unknown".into()];
        let expected = fs::canonicalize(folder.path()).unwrap();
        assert_eq!(folders(arguments.into_iter()), [expected]);
    }
}
