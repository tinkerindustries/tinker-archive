//! Test 7: what a screen reader is told. On Windows the program reads its own UI Automation tree
//! from a second process, as Narrator and NVDA do. On macOS it walks the NSAccessibility tree from
//! inside. Neither runs a screen reader, so neither says what is actually spoken.

#[cfg(target_os = "macos")]
mod mac;
#[cfg(windows)]
mod windows_client;

#[cfg(any(windows, target_os = "macos"))]
use gui_spike::{AppWindow, LiveWindow, SheetKind};
#[cfg(any(windows, target_os = "macos"))]
use slint::platform::WindowEvent;
#[cfg(any(windows, target_os = "macos"))]
use slint::winit_030::WinitWindowAccessor;
#[cfg(any(windows, target_os = "macos"))]
use slint::{ComponentHandle, SharedString};

#[cfg(any(windows, target_os = "macos"))]
use crate::scenes;

/// The windows under test.
#[cfg(any(windows, target_os = "macos"))]
struct Scenes {
    app: AppWindow,
    live: LiveWindow,
}

#[cfg(any(windows, target_os = "macos"))]
impl Scenes {
    fn new() -> Self {
        let app = AppWindow::new().expect("window");
        scenes::archive(&app);
        app.show().expect("show");
        let live = LiveWindow::new().expect("window");
        live.set_facts("Facts".into());
        live.show().expect("show");
        Self { app, live }
    }

    /// Changes the windows as one line of the test script says.
    fn apply(&self, command: &str) {
        let (verb, rest) = command.split_once(' ').unwrap_or((command, ""));
        let text = SharedString::from(rest);
        match verb {
            "archive" => {
                self.app.set_sheet(SheetKind::None);
                self.app.set_sheet_wrong(false);
                scenes::archive(&self.app);
            }
            "extracting" => scenes::extracting(&self.app),
            "sheet" => {
                if let Some(&(name, kind)) = scenes::SHEETS.iter().find(|s| s.0 == rest) {
                    scenes::open_sheet(&self.app, name, kind);
                }
            }
            "wrong" => self.app.set_sheet_wrong(true),
            "facts" => {
                let mut label = self.app.get_label();
                label.facts = text;
                self.app.set_label(label);
            }
            "plain" => self.live.set_facts(text),
            "opacity" => self.live.set_spoken_opacity(text),
            "invisible" => self.live.set_spoken_invisible(text),
            "zero" => self.live.set_spoken_zero(text),
            // A Tab press, handed to the window as the keyboard would hand it.
            "tab" => {
                let key = SharedString::from(slint::platform::Key::Tab);
                let window = self.app.window();
                window.dispatch_event(WindowEvent::KeyPressed { text: key.clone() });
                window.dispatch_event(WindowEvent::KeyReleased { text: key });
            }
            // Asks for the keyboard, and says whether the window has it.
            "front" => {
                let has = self.app.window().with_winit_window(|w| {
                    w.focus_window();
                    w.has_focus()
                });
                println!("EVENT focus-{}", has == Some(true));
            }
            _ => {}
        }
    }
}

/// For Narrator, NVDA or VoiceOver by hand: the facts change, then the password sheet opens, then
/// the wrong-password message appears, a step every eight seconds.
#[cfg(any(windows, target_os = "macos"))]
fn hold() {
    gui_spike::select_backend("femtovg");
    let scenes = std::rc::Rc::new(Scenes::new());
    scenes.live.hide().ok();
    let timer = slint::Timer::default();
    let s = scenes.clone();
    let mut step = 0;
    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_secs(8),
        move || {
            let command = match step {
                0 => "facts 25 percent",
                1 => "facts 50 percent",
                2 => "sheet password",
                3 => "wrong",
                _ => return,
            };
            step += 1;
            println!("now: {command}");
            s.apply(command);
        },
    );
    let _ = scenes.app.run();
}

pub fn main(args: &[String]) {
    #[cfg(any(windows, target_os = "macos"))]
    if args.first().is_some_and(|a| a == "--hold") {
        return hold();
    }
    #[cfg(windows)]
    windows_client::main(args);
    #[cfg(target_os = "macos")]
    mac::main(args);
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = args;
        gui_spike::report::hands("a11y", "not part of the Linux spike");
        std::process::exit(gui_spike::report::finish());
    }
}
