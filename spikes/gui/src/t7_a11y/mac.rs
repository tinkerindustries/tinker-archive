//! Walks the NSAccessibility tree of our own window, which is what VoiceOver reads. Calling it from
//! inside needs no accessibility permission.

use std::cell::Cell;
use std::rc::Rc;

use gui_spike::report;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{msg_send, sel};
use objc2_foundation::{NSArray, NSString};
use slint::ComponentHandle;
use slint::winit_030::WinitWindowAccessor;
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

use super::Scenes;
use crate::scenes;

struct Node {
    depth: usize,
    role: String,
    subrole: String,
    name: String,
    value: String,
    selected: bool,
}

impl Node {
    fn line(&self) -> String {
        format!(
            "{}{}{} {:?}{}{}",
            "  ".repeat(self.depth),
            self.role,
            if self.subrole.is_empty() {
                String::new()
            } else {
                format!("/{}", self.subrole)
            },
            self.name,
            if self.value.is_empty() {
                String::new()
            } else {
                format!(" value={:?}", self.value)
            },
            if self.selected { " selected" } else { "" },
        )
    }
}

fn responds(object: &AnyObject, selector: objc2::runtime::Sel) -> bool {
    // SAFETY: every object answers respondsToSelector:.
    unsafe { msg_send![object, respondsToSelector: selector] }
}

macro_rules! string_of {
    ($object:expr, $selector:ident) => {{
        let object: &AnyObject = $object;
        if responds(object, sel!($selector)) {
            // SAFETY: an NSAccessibility getter that returns an object or nil.
            let value: Option<Retained<AnyObject>> = unsafe { msg_send![object, $selector] };
            value.map(describe).unwrap_or_default()
        } else {
            String::new()
        }
    }};
}

/// Strings as they are; anything else (numbers) through `description`.
fn describe(object: Retained<AnyObject>) -> String {
    // SAFETY: every NSObject has a description.
    let text: Option<Retained<NSString>> = unsafe { msg_send![&*object, description] };
    text.map(|t| t.to_string()).unwrap_or_default()
}

fn walk(object: &AnyObject, depth: usize, out: &mut Vec<Node>) {
    if out.len() > 500 || depth > 12 {
        return;
    }
    let mut name = string_of!(object, accessibilityLabel);
    if name.is_empty() {
        name = string_of!(object, accessibilityTitle);
    }
    let selected = responds(object, sel!(isAccessibilitySelected))
        // SAFETY: an NSAccessibility getter that returns BOOL.
        && unsafe { msg_send![object, isAccessibilitySelected] };
    out.push(Node {
        depth,
        role: string_of!(object, accessibilityRole),
        subrole: string_of!(object, accessibilitySubrole),
        name,
        value: string_of!(object, accessibilityValue),
        selected,
    });
    if !responds(object, sel!(accessibilityChildren)) {
        return;
    }
    // SAFETY: returns an array of accessibility elements, or nil.
    let children: Option<Retained<NSArray<AnyObject>>> =
        unsafe { msg_send![object, accessibilityChildren] };
    for child in children.iter().flat_map(|c| c.iter()) {
        walk(&child, depth + 1, out);
    }
}

fn tree(window: &slint::Window) -> Vec<Node> {
    let view = window
        .with_winit_window(|w| match w.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::AppKit(h)) => Some(h.ns_view.as_ptr().cast::<AnyObject>()),
            _ => None,
        })
        .flatten();
    let mut out = Vec::new();
    if let Some(view) = view {
        // SAFETY: the handle is the window's content view, which lives as long as the window, and
        // this runs on the main thread.
        walk(unsafe { &*view }, 0, &mut out);
    }
    out
}

fn check_step(step: usize, s: &Scenes) {
    match step {
        // The first walk wakes AccessKit up.
        0 => {
            tree(s.app.window());
        }
        1 => {
            let nodes = tree(s.app.window());
            nodes.iter().for_each(|n| println!("{}", n.line()));
            let spoken: Vec<String> = scenes::tree()
                .iter()
                .map(|r| r.spoken.to_string())
                .collect();
            let found = spoken
                .iter()
                .filter(|s| nodes.iter().any(|n| n.name == **s || n.value == **s))
                .count();
            report::check(
                found == spoken.len(),
                "rows read as the design's sentence",
                format!("{found} of {}", spoken.len()),
            );
            report::check(
                nodes
                    .iter()
                    .any(|n| n.name == "Contents of Iceland trip.zip"),
                "the list is named",
                nodes
                    .iter()
                    .find(|n| n.name.starts_with("Contents of"))
                    .map_or("none".into(), Node::line),
            );
            report::info(
                "rows reported selected",
                nodes.iter().filter(|n| n.selected).count(),
            );
            s.apply("extracting");
        }
        2 => {
            let nodes = tree(s.app.window());
            let bar = nodes.iter().find(|n| n.role == "AXProgressIndicator");
            report::check(
                bar.is_some_and(|b| b.value.contains("36")),
                "progress is a progress indicator with its value",
                bar.map_or("none".into(), Node::line),
            );
            s.apply("archive");
            s.apply("sheet password");
        }
        3 => {
            let nodes = tree(s.app.window());
            println!("--- with the password sheet open");
            nodes.iter().for_each(|n| println!("{}", n.line()));
            let field = nodes
                .iter()
                .find(|n| n.name == "Password" && n.role.contains("Text"));
            report::check(
                field.is_some_and(|f| f.subrole.contains("Secure")),
                "the password field is a secure text field",
                field.map_or("no field".into(), Node::line),
            );
            report::check(
                nodes.iter().any(|n| n.name.contains("needs a password")),
                "the sheet's heading is exposed",
                "",
            );
            report::info(
                "rows still listed behind the sheet",
                nodes.iter().filter(|n| n.name.contains("level")).count(),
            );
            report::hands(
                "VoiceOver",
                "turn VoiceOver on (Cmd+F5), run `gui-spike a11y --hold`, and follow the steps in the hand-test list",
            );
            std::process::exit(report::finish());
        }
        _ => {}
    }
}

pub fn main(_args: &[String]) {
    gui_spike::select_backend("femtovg");
    let scenes = Rc::new(Scenes::new());
    let step = Rc::new(Cell::new(0usize));
    let timer = slint::Timer::default();
    let s = scenes.clone();
    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(700),
        move || check_step(step.replace(step.get() + 1), &s),
    );
    let _ = scenes.app.run();
}
