//! The UI Automation client, and the child process it reads.

use std::io::{BufRead, BufReader, Write};
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use gui_spike::report;
use slint::ComponentHandle;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
};
use windows_core::{BOOL, Interface, Ref, implement};

use super::Scenes;
use crate::scenes;

const SECRET: &str = "hunter2-do-not-read";

pub fn main(args: &[String]) {
    if args.first().map(String::as_str) == Some("--show") {
        show();
    } else {
        client();
        std::process::exit(report::finish());
    }
}

/// The child: shows the windows and follows commands from stdin.
fn show() {
    gui_spike::select_backend("femtovg");
    let scenes = std::rc::Rc::new(Scenes::new());
    let say = |name: &'static str| {
        println!("EVENT {name}");
    };
    let app = &scenes.app;
    app.on_primary(move || say("primary"));
    app.on_row_toggled(move |_| say("row-toggled"));
    app.on_row_expanded(move |_| say("row-expanded"));
    app.on_sort(move |_| say("sort"));
    app.on_password_given(move |password, _| {
        say(if password == SECRET {
            "password-given-matches"
        } else {
            "password-given-differs"
        })
    });

    thread_local!(static SCENES: std::cell::RefCell<Option<std::rc::Rc<Scenes>>> = const { std::cell::RefCell::new(None) });
    SCENES.set(Some(scenes.clone()));
    std::thread::spawn(|| {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if line == "quit" {
                break;
            }
            let (tx, rx) = mpsc::channel();
            let _ = slint::invoke_from_event_loop(move || {
                SCENES.with_borrow(|s| {
                    if let Some(s) = s {
                        s.apply(&line);
                    }
                });
                let _ = tx.send(());
            });
            let _ = rx.recv();
            std::thread::sleep(Duration::from_millis(400));
            println!("ok");
        }
        let _ = slint::invoke_from_event_loop(|| {
            let _ = slint::quit_event_loop();
        });
    });
    // Never outlive a parent that has gone wrong.
    gui_spike::later(90_000, || std::process::exit(3));
    scenes.app.window().on_close_requested(|| {
        let _ = slint::quit_event_loop();
        slint::CloseRequestResponse::HideWindow
    });
    let _ = slint::run_event_loop();
}

struct Child {
    process: std::process::Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    events: Vec<String>,
}

impl Child {
    fn start() -> Self {
        let mut process = Command::new(std::env::current_exe().expect("own path"))
            .args(["a11y", "--show"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("child process");
        let stdin = process.stdin.take().expect("stdin");
        let stdout = BufReader::new(process.stdout.take().expect("stdout"));
        Self {
            process,
            stdin,
            stdout,
            events: Vec::new(),
        }
    }

    /// Runs a command in the child and returns once its window has had time to update.
    fn run(&mut self, command: &str) {
        let _ = writeln!(self.stdin, "{command}");
        let mut line = String::new();
        loop {
            line.clear();
            if self.stdout.read_line(&mut line).unwrap_or(0) == 0 || line.trim() == "ok" {
                return;
            }
            if let Some(event) = line.trim().strip_prefix("EVENT ") {
                self.events.push(event.to_string());
            }
        }
    }

    /// The callbacks that have run since the last call.
    fn take_events(&mut self) -> Vec<String> {
        self.run("sync");
        std::mem::take(&mut self.events)
    }
}

struct Find {
    pid: u32,
    found: Vec<(HWND, String)>,
}

fn windows_of(pid: u32) -> Vec<(HWND, String)> {
    unsafe extern "system" fn each(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: lparam is the `Find` that outlives the EnumWindows call below.
        let find = unsafe { &mut *(lparam.0 as *mut Find) };
        let mut pid = 0;
        let mut title = [0u16; 256];
        // SAFETY: plain queries about a window that the system just listed.
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == find.pid && IsWindowVisible(hwnd).as_bool() {
                let len = GetWindowTextW(hwnd, &mut title).max(0) as usize;
                find.found
                    .push((hwnd, String::from_utf16_lossy(&title[..len])));
            }
        }
        true.into()
    }
    let mut find = Find {
        pid,
        found: Vec::new(),
    };
    // SAFETY: the callback only runs during this call, while `find` is alive.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&raw mut find as isize)) };
    find.found
}

/// One element, as far as the checks care.
#[derive(Clone)]
struct Node {
    depth: usize,
    kind: &'static str,
    name: String,
    value: String,
    text: String,
    enabled: bool,
    focused: bool,
    password: bool,
    live: i32,
    selected: Option<bool>,
    expanded: Option<bool>,
    position: (i32, i32),
    element: IUIAutomationElement,
}

impl Node {
    fn line(&self) -> String {
        let mut s = format!("{}{} {:?}", "  ".repeat(self.depth), self.kind, self.name);
        if !self.value.is_empty() {
            s += &format!(" value={:?}", self.value);
        }
        if !self.enabled {
            s += " disabled";
        }
        if self.focused {
            s += " focused";
        }
        if self.password {
            s += " password";
        }
        if self.live != 0 {
            s += &format!(
                " live={}",
                ["off", "polite", "assertive"][self.live.clamp(0, 2) as usize]
            );
        }
        if let Some(on) = self.selected {
            s += if on { " selected" } else { " not-selected" };
        }
        if let Some(open) = self.expanded {
            s += if open { " expanded" } else { " collapsed" };
        }
        if self.position != (0, 0) {
            s += &format!(" {}/{}", self.position.0, self.position.1);
        }
        s
    }
}

#[allow(non_upper_case_globals)] // The names are the crate's.
fn kind_name(id: UIA_CONTROLTYPE_ID) -> &'static str {
    match id {
        UIA_ButtonControlTypeId => "Button",
        UIA_CheckBoxControlTypeId => "CheckBox",
        UIA_EditControlTypeId => "Edit",
        UIA_ListItemControlTypeId => "ListItem",
        UIA_ListControlTypeId => "List",
        UIA_ProgressBarControlTypeId => "ProgressBar",
        UIA_RadioButtonControlTypeId => "RadioButton",
        UIA_TextControlTypeId => "Text",
        UIA_CustomControlTypeId => "Custom",
        UIA_GroupControlTypeId => "Group",
        UIA_WindowControlTypeId => "Window",
        UIA_PaneControlTypeId => "Pane",
        UIA_TitleBarControlTypeId => "TitleBar",
        UIA_ImageControlTypeId => "Image",
        UIA_MenuBarControlTypeId => "MenuBar",
        UIA_MenuItemControlTypeId => "MenuItem",
        _ => "Other",
    }
}

fn int_property(e: &IUIAutomationElement, id: UIA_PROPERTY_ID) -> i32 {
    // SAFETY: reading a property of a live element.
    unsafe { e.GetCurrentPropertyValue(id) }
        .ok()
        .and_then(|v| i32::try_from(&v).ok())
        .unwrap_or(0)
}

fn pattern<T: Interface>(e: &IUIAutomationElement, id: UIA_PATTERN_ID) -> Option<T> {
    // SAFETY: asking a live element for one of its patterns.
    unsafe { e.GetCurrentPattern(id) }.ok()?.cast().ok()
}

fn read(e: &IUIAutomationElement, depth: usize) -> Node {
    // SAFETY: every call below only reads from a live element or one of its patterns.
    unsafe {
        let value = pattern::<IUIAutomationValuePattern>(e, UIA_ValuePatternId)
            .and_then(|p| p.CurrentValue().ok())
            .map(|v| v.to_string())
            .unwrap_or_default();
        let text = pattern::<IUIAutomationTextPattern>(e, UIA_TextPatternId)
            .and_then(|p| p.DocumentRange().ok())
            .and_then(|r| r.GetText(-1).ok())
            .map(|v| v.to_string())
            .unwrap_or_default();
        Node {
            depth,
            kind: e.CurrentControlType().map(kind_name).unwrap_or("?"),
            name: e.CurrentName().map(|n| n.to_string()).unwrap_or_default(),
            value,
            text,
            enabled: e.CurrentIsEnabled().is_ok_and(|b| b.as_bool()),
            focused: e.CurrentHasKeyboardFocus().is_ok_and(|b| b.as_bool()),
            password: e.CurrentIsPassword().is_ok_and(|b| b.as_bool()),
            live: int_property(e, UIA_LiveSettingPropertyId),
            selected: pattern::<IUIAutomationSelectionItemPattern>(e, UIA_SelectionItemPatternId)
                .and_then(|p| p.CurrentIsSelected().ok())
                .map(|b| b.as_bool()),
            expanded: pattern::<IUIAutomationExpandCollapsePattern>(e, UIA_ExpandCollapsePatternId)
                .and_then(|p| p.CurrentExpandCollapseState().ok())
                .map(|s| s == ExpandCollapseState_Expanded),
            position: (
                int_property(e, UIA_PositionInSetPropertyId),
                int_property(e, UIA_SizeOfSetPropertyId),
            ),
            element: e.clone(),
        }
    }
}

fn walk(
    walker: &IUIAutomationTreeWalker,
    e: &IUIAutomationElement,
    depth: usize,
    out: &mut Vec<Node>,
) {
    if out.len() > 500 || depth > 12 {
        return;
    }
    out.push(read(e, depth));
    // SAFETY: moving a tree walker from a live element.
    let mut next = unsafe { walker.GetFirstChildElement(e) }.ok();
    while let Some(child) = next {
        walk(walker, &child, depth + 1, out);
        // SAFETY: as above.
        next = unsafe { walker.GetNextSiblingElement(&child) }.ok();
    }
}

type Log = Arc<Mutex<Vec<String>>>;

#[implement(IUIAutomationEventHandler)]
struct Handler(Log);

impl IUIAutomationEventHandler_Impl for Handler_Impl {
    fn HandleAutomationEvent(
        &self,
        sender: Ref<'_, IUIAutomationElement>,
        _event: UIA_EVENT_ID,
    ) -> windows_core::Result<()> {
        if let Some(sender) = sender.as_ref() {
            // SAFETY: the sender is alive for the length of this call.
            let name = unsafe { sender.CurrentName() }
                .map(|n| n.to_string())
                .unwrap_or_default();
            if let Ok(mut log) = self.0.lock() {
                log.push(name);
            }
        }
        Ok(())
    }
}

fn client() {
    // SAFETY: first COM use on this thread. UI Automation event handlers need the multithreaded
    // apartment.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    // SAFETY: creating the system's UI Automation object.
    let automation: IUIAutomation =
        match unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) } {
            Ok(a) => a,
            Err(e) => return report::fail("UI Automation", e),
        };
    // SAFETY: reading the built-in control view walker.
    let walker = unsafe { automation.ControlViewWalker() }.expect("walker");

    let mut child = Child::start();
    child.run("sync");
    std::thread::sleep(Duration::from_millis(800));
    let found = windows_of(child.process.id());
    let app = found.iter().find(|w| w.1.starts_with("Iceland"));
    let live = found.iter().find(|w| w.1.contains("live regions"));
    let (Some(app), Some(live)) = (app, live) else {
        report::fail(
            "windows",
            format!(
                "not found: {:?}",
                found.iter().map(|w| &w.1).collect::<Vec<_>>()
            ),
        );
        let _ = child.process.kill();
        return;
    };
    // SAFETY: the windows belong to the child, which is running.
    let root = unsafe { automation.ElementFromHandle(app.0) }.expect("element");
    // SAFETY: as above.
    let live_root = unsafe { automation.ElementFromHandle(live.0) }.expect("element");
    let tree = |root: &IUIAutomationElement| {
        let mut out = Vec::new();
        walk(&walker, root, 0, &mut out);
        out
    };
    // The first request wakes AccessKit up; the tree follows.
    tree(&root);
    std::thread::sleep(Duration::from_millis(600));

    // The archive view.
    let nodes = tree(&root);
    println!("--- the archive view, as UI Automation has it");
    nodes.iter().for_each(|n| println!("{}", n.line()));
    println!("---");
    let of = |kind: &str| nodes.iter().filter(|n| n.kind == kind).collect::<Vec<_>>();
    let rows = of("ListItem");
    let spoken: Vec<String> = scenes::tree()
        .iter()
        .map(|r| r.spoken.to_string())
        .collect();
    report::check(
        rows.iter().map(|r| r.name.clone()).collect::<Vec<_>>() == spoken,
        "rows are list items that read as the design's sentence",
        format!("{} of {} rows", rows.len(), spoken.len()),
    );
    let list = nodes.iter().find(|n| n.kind == "List");
    report::check(
        list.is_some_and(|l| l.name == "Contents of Iceland trip.zip"),
        "the list is named",
        list.map_or("no list".into(), Node::line),
    );
    let places: Vec<(i32, i32)> = rows.iter().map(|r| r.position).collect();
    report::check(
        places.iter().all(|p| p.1 == spoken.len() as i32),
        "rows say how many rows there are",
        format!("{places:?}"),
    );
    report::check(
        places.iter().enumerate().all(|(i, p)| p.0 == i as i32 + 1),
        "rows say which row they are (`3 of 8`)",
        format!("(position, size) {places:?}"),
    );
    let selected: Vec<bool> = rows.iter().map(|r| r.selected == Some(true)).collect();
    report::check(
        selected == [false, false, false, true, true, false, false, false],
        "selected rows are reported as selected",
        format!("{selected:?}"),
    );
    let open: Vec<Option<bool>> = rows.iter().map(|r| r.expanded).collect();
    report::check(
        open[..3] == [Some(false), Some(true), Some(false)]
            && open[3..].iter().all(Option::is_none),
        "folders are reported as open or closed, files as neither",
        format!("{open:?}"),
    );
    let headings: Vec<&str> = of("Button")
        .iter()
        .filter(|n| n.name.to_lowercase().contains("sort"))
        .map(|n| n.name.as_str())
        .collect();
    report::check(
        headings.len() == 3,
        "column headings are buttons",
        format!("{headings:?}"),
    );
    report::check(
        of("Edit").iter().any(|n| n.name == "Find in this archive"),
        "the find field is a named text field",
        format!(
            "{:?}",
            of("Edit").iter().map(|n| &n.name).collect::<Vec<_>>()
        ),
    );
    let unnamed = nodes
        .iter()
        .filter(|n| n.kind == "Custom" && n.name.is_empty())
        .count();
    report::info("unnamed custom elements in the control view", unnamed);
    report::info(
        "keyboard focus",
        nodes
            .iter()
            .find(|n| n.focused)
            .map_or("no element says it has focus".into(), Node::line),
    );

    let numbered: Vec<(i32, i32)> = tree(&live_root)
        .iter()
        .filter(|n| n.name == "Numbered row")
        .map(|n| n.position)
        .collect();
    report::check(
        numbered == [(1, 3), (2, 3), (3, 3)],
        "with accessible-item-index set, rows say which row they are",
        format!("{numbered:?}"),
    );

    // Acting through UI Automation.
    let row = |name: &str| {
        rows.iter()
            .find(|r| r.name.starts_with(name))
            .map(|r| r.element.clone())
    };
    if let Some(p) = row("Day 1").and_then(|e| {
        pattern::<IUIAutomationExpandCollapsePattern>(&e, UIA_ExpandCollapsePatternId)
    }) {
        // SAFETY: a pattern of a live element.
        let result = unsafe { p.Expand() };
        std::thread::sleep(Duration::from_millis(300));
        let events = child.take_events();
        report::check(
            events == ["row-expanded"],
            "Expand on a folder row reaches the app",
            format!("{result:?}, callbacks {events:?}"),
        );
    } else {
        report::fail(
            "Expand on a folder row reaches the app",
            "no ExpandCollapse pattern",
        );
    }
    let button = nodes.iter().find(|n| n.name == "Extract 2 items");
    let invoked = button
        .and_then(|b| pattern::<IUIAutomationInvokePattern>(&b.element, UIA_InvokePatternId))
        // SAFETY: a pattern of a live element.
        .map(|p| unsafe { p.Invoke() });
    std::thread::sleep(Duration::from_millis(300));
    let events = child.take_events();
    report::check(
        events == ["primary"],
        "Invoke on the main button reaches the app",
        format!("{invoked:?}, callbacks {events:?}"),
    );

    // Live regions.
    let log: Log = Log::default();
    let handler: IUIAutomationEventHandler = Handler(log.clone()).into();
    for element in [&root, &live_root] {
        // SAFETY: the handler outlives the subscription, which is removed below.
        let added = unsafe {
            automation.AddAutomationEventHandler(
                UIA_LiveRegionChangedEventId,
                element,
                TreeScope_Subtree,
                None,
                &handler,
            )
        };
        if let Err(e) = added {
            report::fail("listening for live regions", e);
        }
    }
    std::thread::sleep(Duration::from_millis(500));
    let announced = |child: &mut Child, command: &str| {
        log.lock().expect("log").clear();
        child.run(command);
        std::thread::sleep(Duration::from_millis(400));
        std::mem::take(&mut *log.lock().expect("log"))
    };
    let got = announced(&mut child, "facts 412 of 1,284 files");
    report::check(
        !got.is_empty(),
        "a change to the facts is announced",
        format!("{got:?}"),
    );
    let mut count = 0;
    for i in 0..5 {
        count += announced(&mut child, &format!("facts {i}00 files so far")).len();
    }
    report::info(
        "5 changes to the facts",
        format!("{count} announcements, so the facts cannot be the live region"),
    );
    let got = announced(&mut child, "plain Text without a live region");
    report::check(
        got.is_empty(),
        "text with no live region is not announced",
        format!("{got:?}"),
    );
    for (variant, how) in [
        ("opacity", "opacity 0, 1px high"),
        ("invisible", "visible: false"),
        ("zero", "0px wide, clipped"),
    ] {
        let first = announced(&mut child, &format!("{variant} {variant} 25 percent"));
        let second = announced(&mut child, &format!("{variant} {variant} 50 percent"));
        report::info(
            &format!("hidden live text, {how}"),
            format!("announcements: {first:?} then {second:?}"),
        );
    }
    let live_nodes = tree(&live_root);
    live_nodes
        .iter()
        .for_each(|n| println!("  live window: {}", n.line()));

    // Progress.
    child.run("extracting");
    let nodes = tree(&root);
    let bar = nodes.iter().find(|n| n.kind == "ProgressBar");
    report::check(
        bar.is_some_and(|b| b.value == "36 percent" && !b.name.is_empty()),
        "progress is a named progress bar with the value `36 percent`",
        bar.map_or("no progress bar".into(), Node::line),
    );
    child.run("archive");

    // Focus, moved with Tab, and then a sheet opening over it. Slint tells a reader which control
    // has focus only while its window has the keyboard.
    child.take_events();
    child.run("front");
    child.run("front");
    let has_keyboard = child
        .take_events()
        .last()
        .is_some_and(|e| e == "focus-true");
    let has_focus = |nodes: &[Node]| {
        nodes
            .iter()
            .filter(|n| n.focused)
            .map(|n| format!("{} {:?}", n.kind, n.name))
            .collect::<Vec<_>>()
    };
    let mut focus = Vec::new();
    for _ in 0..if has_keyboard { 12 } else { 0 } {
        child.run("tab");
        focus = has_focus(&tree(&root));
        if focus.iter().any(|f| f.starts_with("List ")) {
            break;
        }
    }
    if has_keyboard {
        report::check(
            focus.iter().any(|f| f.starts_with("List ")),
            "keyboard focus on the list is reported",
            format!("{focus:?}"),
        );
        child.run("sheet password");
        let focus = has_focus(&tree(&root));
        report::check(
            focus.iter().any(|f| f.contains("Password")),
            "opening the password sheet moves the reader's focus to the field",
            format!("{focus:?}"),
        );
    } else {
        report::hands(
            "keyboard focus as a reader sees it",
            "the test window could not take the keyboard from this session",
        );
        child.run("sheet password");
    }
    let nodes = tree(&root);
    println!("--- with the password sheet open");
    nodes.iter().for_each(|n| println!("{}", n.line()));
    println!("---");
    let region = nodes
        .iter()
        .find(|n| n.name.contains("needs a password") && n.kind != "Text");
    report::check(
        region.is_some(),
        "the sheet is exposed with its heading as name",
        region.map_or("none".into(), Node::line),
    );
    let field = nodes
        .iter()
        .find(|n| n.kind == "Edit" && n.name == "Password");
    report::check(
        field.is_some_and(|f| f.password),
        "the password field says it is a password field",
        field.map_or("no field".into(), Node::line),
    );
    if let Some(p) =
        field.and_then(|f| pattern::<IUIAutomationValuePattern>(&f.element, UIA_ValuePatternId))
    {
        // SAFETY: a pattern of a live element.
        let result = unsafe { p.SetValue(&windows_core::BSTR::from(SECRET)) };
        std::thread::sleep(Duration::from_millis(400));
        report::info("SetValue on the password field", format!("{result:?}"));
    }
    let typed = tree(&root);
    let leaks: Vec<String> = typed
        .iter()
        .filter(|n| {
            n.name.contains("hunter2") || n.value.contains("hunter2") || n.text.contains("hunter2")
        })
        .map(|n| format!("{} (text={:?})", n.line(), n.text))
        .collect();
    let field = typed
        .iter()
        .find(|n| n.kind == "Edit" && n.name == "Password");
    report::check(
        leaks.is_empty(),
        "the password cannot be read back through UI Automation",
        field.map_or("no field".into(), |f| {
            format!(
                "value {:?}, text pattern {:?}; leaks: {leaks:?}",
                f.value, f.text
            )
        }),
    );
    let unlock = typed.iter().find(|n| n.name == "Unlock");
    if let Some(p) =
        unlock.and_then(|b| pattern::<IUIAutomationInvokePattern>(&b.element, UIA_InvokePatternId))
    {
        child.take_events();
        // SAFETY: a pattern of a live element.
        let _ = unsafe { p.Invoke() };
        std::thread::sleep(Duration::from_millis(300));
        let events = child.take_events();
        report::info("Unlock after SetValue", format!("callbacks {events:?}"));
    }
    let behind: Vec<&Node> = typed
        .iter()
        .filter(|n| {
            n.kind == "ListItem" || n.name == "Find in this archive" || n.name.starts_with("Sort")
        })
        .collect();
    report::info(
        "behind the sheet",
        format!(
            "{} rows and controls are still listed; {} of them say they are enabled",
            behind.len(),
            behind.iter().filter(|n| n.enabled).count()
        ),
    );
    let got = announced(&mut child, "wrong");
    let message = tree(&root)
        .into_iter()
        .find(|n| n.name.starts_with("That password"));
    report::check(
        message.as_ref().is_some_and(|m| m.live == 2) && !got.is_empty(),
        "the wrong-password message is assertive and announced when it appears",
        format!(
            "{}; announcements {got:?}",
            message.map_or("no message".into(), |m| m.line())
        ),
    );

    // SAFETY: removing the handlers added above.
    let _ = unsafe { automation.RemoveAllEventHandlers() };
    let _ = writeln!(child.stdin, "quit");
    let status = child.process.wait();
    report::info("child exit", format!("{status:?}"));
}
