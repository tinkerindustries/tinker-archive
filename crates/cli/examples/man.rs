//! Writes the man page, `tka(1)`, to the file named or to standard output:
//! `cargo run -p tinker-archive-cli --example man -- tka.1`. See `src/man.rs`.

// The command line's own modules, for its grammar and its help texts. Much of them is not needed here.
#[allow(dead_code)]
#[path = "../src/args.rs"]
mod args;
#[path = "../src/help.rs"]
mod help;
#[path = "../src/man.rs"]
mod man;
#[allow(dead_code)]
#[path = "../src/text.rs"]
mod text;

use std::io::{self, Write as _};

fn main() -> io::Result<()> {
    let page = man::page();
    match std::env::args_os().nth(1) {
        Some(file) => std::fs::write(file, page),
        None => io::stdout().write_all(page.as_bytes()),
    }
}
