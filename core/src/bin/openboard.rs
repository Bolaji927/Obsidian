//! `openboard`: read and change OpenBoard work items from a shell or an agent. Run `openboard help`.
//! The app ships the same command inside its own executable; see `cli.rs`.

use std::process::ExitCode;

fn main() -> ExitCode {
    let status = openboard_core::cli::run(std::env::args().skip(1).collect());
    ExitCode::from(u8::try_from(status).unwrap_or(1))
}
