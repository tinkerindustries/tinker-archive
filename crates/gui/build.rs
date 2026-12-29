//! Compiles the interface, and writes the licence notices that the About sheet opens.

mod notices;

use std::env;

include!("../../packaging/windows/resources.rs");

fn main() {
    let release = env::var("PROFILE").is_ok_and(|p| p == "release");
    println!("cargo:rerun-if-changed=ui");
    println!("cargo:rerun-if-changed=app-icon.svg");
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent".into())
        // The tests look elements up by type and by id.
        .with_debug_info(!release)
        .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles);
    slint_build::compile_with_config("ui/app-window.slint", config).expect("Slint compile failed");
    notices::write();
    // 1 is the app's own, and 11 to 15 are the file types'. `integrate` names them by these numbers.
    windows_resources(
        "tinker-archive",
        "Tinker Archive",
        &[
            ("1", "tinker-archive.ico"),
            ("11", "file-zip.ico"),
            ("12", "file-7z.ico"),
            ("13", "file-rar.ico"),
            ("14", "file-tar.ico"),
            ("15", "file-gz.ico"),
        ],
    );
}
