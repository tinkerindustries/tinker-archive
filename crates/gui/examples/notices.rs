//! Prints the licence notices of the app and `tka`, as the build put them into the app, for the release scripts:
//! `cargo run -p tinker-archive-gui --example notices`. Give it the release's target and features.

use std::io::{self, Write as _};

fn main() -> io::Result<()> {
    io::stdout().write_all(tinker_archive_gui::licences::NOTICES.as_bytes())
}
