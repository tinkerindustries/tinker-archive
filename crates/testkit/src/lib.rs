//! Test fixtures: builders for hostile and odd archives, and helpers for looking
//! at what extraction left on disk. Never shipped.
//!
//! The ZIP, 7z and RAR modules each belong to one phase, so that they can be
//! written at the same time.

pub mod damage;
mod fs;
pub mod gzip;
pub mod rar;
pub mod sevenz;
pub mod tar;
pub mod zip;

pub use fs::{Node, link_dir, symlinks_work, tree};

/// 7-Zip, if this machine has it: the program `TKA_7Z` names, else `7zz` or `7z`
/// on the `PATH`, else where its installer puts it on Windows.
pub fn seven_zip() -> Option<std::path::PathBuf> {
    let candidates = [
        std::env::var_os("TKA_7Z").map(Into::into),
        Some("7zz".into()),
        Some("7z".into()),
        Some(std::path::PathBuf::from(r"C:\Program Files\7-Zip\7z.exe")),
    ];
    candidates.into_iter().flatten().find(|program| {
        std::process::Command::new(program)
            .arg("i")
            .output()
            .is_ok_and(|output| output.status.success())
    })
}

/// Says that a test could not run here, where `cargo test` shows it even though
/// the test passes.
///
/// ```
/// # fn has_7z() -> bool { true }
/// if !has_7z() {
///     return tinker_archive_testkit::skip("there is no 7z on this machine");
/// }
/// ```
pub fn skip(why: &str) {
    use std::io::Write;

    // The print macros are captured by the test harness; this is not.
    let test = std::thread::current();
    let _ = writeln!(
        std::io::stderr(),
        "SKIPPED {}: {why}",
        test.name().unwrap_or("a test")
    );
}
