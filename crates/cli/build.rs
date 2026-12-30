//! Gives `tka.exe` its icon, version details and manifest.

include!("../../packaging/windows/resources.rs");

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    windows_resources(
        "tka",
        "tka, the command line of Tinker Archive",
        &[("1", "tinker-archive.ico")],
    );
}
