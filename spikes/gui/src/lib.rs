//! Shared parts of the GUI spike. Modules marked "COPY THIS" are meant for phase 5.

slint::include_modules!();

pub mod dragout;
pub mod dropin;
pub mod machine;
#[cfg(target_os = "macos")]
pub mod macos_open;
pub mod report;
pub mod single;
pub mod tree;

#[cfg(windows)]
pub mod textscale;
#[cfg(windows)]
pub mod win;

/// Chooses the winit backend with a renderer, `femtovg` or `software`. Call before any window.
pub fn select_backend(renderer: &str) {
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name(renderer.into())
        .select()
        .expect("cannot select the winit backend");
}

/// A temporary folder with `count` small files, for dragging and dropping.
pub fn sample_files(tag: &str, count: usize) -> (std::path::PathBuf, Vec<std::path::PathBuf>) {
    let dir = std::env::temp_dir().join(format!("tka-spike-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("cannot create the sample folder");
    let names = ["Budget 2026.txt", "Gullfoss – panorama ü.txt", "חוזה.txt"];
    let files = (0..count)
        .map(|i| {
            let name = match names.get(i) {
                Some(name) => (*name).to_string(),
                None => format!("file {i:02}.txt"),
            };
            let path = dir.join(name);
            std::fs::write(&path, format!("sample {i}\n")).expect("cannot write a sample file");
            path
        })
        .collect();
    (dir, files)
}

/// Runs `f` once, after `after`, on the UI thread.
pub fn later(after_ms: u64, f: impl FnOnce() + 'static) {
    slint::Timer::single_shot(std::time::Duration::from_millis(after_ms), f);
}
