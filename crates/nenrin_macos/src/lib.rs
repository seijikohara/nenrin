//! The macOS functions that Nenrin needs.
//!
//! This crate contains all calls to the frameworks of macOS and therefore all
//! `unsafe` code of the app. It does not depend on a user interface framework.

mod apps;
mod defaults;
mod folder_watcher;
mod instance;
mod keyboard;
mod question;
mod termination;
mod window_frame;

pub use apps::{App, EDITORS, TERMINALS, file_from_url, installed, open_folder, reveal_in_finder};
pub use defaults::{read_text, write_text};
pub use folder_watcher::FolderWatcher;
pub use instance::show_earlier_instance;
pub use keyboard::repeats_key;
pub use question::ask;
pub use termination::ask_before_quit;
pub use window_frame::WindowFrame;
