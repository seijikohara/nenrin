//! Starts the app, or answers a question of Git.

use std::{env, process::ExitCode};

fn main() -> ExitCode {
    env_logger::init();
    if env::var_os(nenrin::ASKPASS_VARIABLE).is_some() {
        return nenrin::answer_question();
    }
    nenrin::run();
    ExitCode::SUCCESS
}
