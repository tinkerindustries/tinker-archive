// The icons, version details and manifest of a Windows program. Included by the build scripts of both programs, which
// are two levels below the repository.

/// Adds them to `binary` alone, not to the tests or examples beside it. Each icon is its resource id and its file in
/// `packaging/icons`. Nothing for another system.
fn windows_resources(binary: &str, description: &str, icons: &[(&str, &str)]) {
    // Not the whole folder: the installer's script beside these is no part of the programs.
    for file in ["app.manifest", "resources.rs"] {
        println!("cargo:rerun-if-changed=../../packaging/windows/{file}");
    }
    for (_, file) in icons {
        println!("cargo:rerun-if-changed=../../packaging/icons/{file}");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resources = winresource::WindowsResource::new();
    for (id, file) in icons {
        resources.set_icon_with_id(&format!("../../packaging/icons/{file}"), id);
    }
    resources
        .set("ProductName", "Tinker Archive")
        // Windows shows this as the program's name, in `Open with` for one.
        .set("FileDescription", description)
        .set("OriginalFilename", &format!("{binary}.exe"))
        .set_manifest_file("../../packaging/windows/app.manifest")
        .compile_for(binary)
        .expect("the resource compiler of the Windows SDK runs");
}
