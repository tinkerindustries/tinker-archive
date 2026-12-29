//! One program for all the tests: `gui-spike <test> [options]`.
//! Each module says what it needs and prints PASS, FAIL or NEEDS HANDS.

use gui_spike::report;

mod scenes;
#[cfg(windows)]
mod t10_scale;
mod t1_drop;
#[cfg(any(windows, target_os = "macos"))]
mod t2_dragout;
#[cfg(target_os = "macos")]
mod t3_openfile;
mod t5_behind;
mod t5_frames;
mod t6_snap;
mod t6_startup;
mod t7_a11y;
mod t8_second;
mod t9_focus;

fn main() {
    let mut args = std::env::args().skip(1);
    let test = args.next().unwrap_or_default();
    // `open` starts a bundle with no arguments.
    #[cfg(target_os = "macos")]
    let test = if test.is_empty()
        && std::env::current_exe()
            .is_ok_and(|p| p.to_string_lossy().contains(".app/Contents/MacOS"))
    {
        "openfile".to_string()
    } else {
        test
    };
    let args: Vec<String> = args.collect();
    match test.as_str() {
        "drop" => t1_drop::main(&args),
        #[cfg(target_os = "macos")]
        "openfile" => t3_openfile::main(&args),
        #[cfg(any(windows, target_os = "macos"))]
        "dragout" => t2_dragout::main(&args),
        "frames" => t5_frames::main(&args),
        "behind" => t5_behind::main(&args),
        "startup" => t6_startup::main(&args),
        "snap" => t6_snap::main(&args),
        "focus" => t9_focus::main(&args),
        "a11y" => t7_a11y::main(&args),
        "second" => t8_second::main(&args),
        #[cfg(windows)]
        "scale" => t10_scale::main(&args),
        // Files dropped on the program in Explorer arrive as plain arguments.
        path if std::path::Path::new(path).is_file() => {
            let mut files = vec![path.to_string()];
            files.extend(args);
            t8_second::main(&files);
        }
        other => {
            report::fail(
                "usage",
                format!("no test called `{other}` on this platform"),
            );
            std::process::exit(report::finish());
        }
    }
}
