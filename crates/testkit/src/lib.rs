//! Test fixtures: builders for hostile and odd archives, and helpers for looking
//! at what extraction left on disk. Never shipped.
//!
//! The ZIP, 7z and RAR modules each belong to one phase, so that they can be
//! written at the same time.

mod fs;
pub mod gzip;
pub mod rar;
pub mod sevenz;
pub mod tar;
pub mod zip;

pub use fs::{Node, link_dir, symlinks_work, tree};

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
