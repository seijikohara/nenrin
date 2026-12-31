//! The window and its parts.

mod commands;
pub mod dialogs;
pub mod diff_view;
pub mod elements;
pub mod held_keys;
mod notices;
pub mod pages;
pub mod palette;
pub mod selection;
pub mod shell;
mod sidebar;
mod status_bar;
mod title_bar;
mod welcome;

pub use shell::Shell;
