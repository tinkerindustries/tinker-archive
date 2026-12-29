//! `tka`, the command line of tinker-archive. It is specified in
//! `docs/design/cli.md`.

mod args;
mod ask;
mod console;
mod help;
mod input;
mod json;
mod list;
mod password;
mod pattern;
mod progress;
mod report;
mod resolve;
mod run;
mod seen;
mod sink;
mod term;
mod text;

use std::process::ExitCode;

fn main() -> ExitCode {
    ExitCode::from(run::main(std::env::args_os().skip(1).collect()))
}
