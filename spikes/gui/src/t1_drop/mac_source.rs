//! Calls the drop methods of winit's window delegate as AppKit does, with a pasteboard of our own.
//! AppKit's drag session itself (what Finder starts) is not part of this; that is a hand test.

use std::path::PathBuf;

use gui_spike::AppWindow;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send, sel};
use objc2_app_kit::{NSPasteboard, NSView};
use objc2_foundation::{NSArray, NSString};
use slint::ComponentHandle;
use slint::winit_030::WinitWindowAccessor;
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub const NAME: &str = "winit's NSDraggingDestination methods, private pasteboard";

define_class!(
    // SAFETY: NSObject has no rules for subclasses, and the class does not implement Drop.
    #[unsafe(super(NSObject))]
    #[ivars = Retained<NSPasteboard>]
    struct FakeDrag;

    impl FakeDrag {
        // All that winit asks of an NSDraggingInfo.
        #[unsafe(method_id(draggingPasteboard))]
        fn dragging_pasteboard(&self) -> Retained<NSPasteboard> {
            self.ivars().clone()
        }

        // Run from the run loop, so that winit is not already busy, as in a real drag.
        #[unsafe(method(run:))]
        fn run(&self, delegate: &AnyObject) {
            // SAFETY: winit's window delegate implements both, taking the dragging info and
            // returning BOOL.
            let entered: bool = unsafe { msg_send![delegate, draggingEntered: self] };
            // SAFETY: as above.
            let performed: bool = unsafe { msg_send![delegate, performDragOperation: self] };
            println!("INFO        drag source: entered {entered}, performed {performed}");
            // SAFETY: frees the named pasteboard made for this test; nothing returned.
            let _: () = unsafe { msg_send![&**self.ivars(), releaseGlobally] };
        }
    }
);

#[allow(deprecated)] // NSFilenamesPboardType is what winit 0.30 reads.
pub fn inject(ui: &AppWindow, files: &[PathBuf]) -> Result<(), String> {
    let view = ui
        .window()
        .with_winit_window(|w| match w.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::AppKit(h)) => Some(h.ns_view.as_ptr().cast::<NSView>()),
            _ => None,
        })
        .flatten()
        .ok_or("no NSView")?;
    // SAFETY: the window's content view, on the main thread, while the window exists.
    let window = unsafe { &*view }.window().ok_or("the view has no window")?;
    let delegate = window.delegate().ok_or("the window has no delegate")?;

    let pasteboard = NSPasteboard::pasteboardWithUniqueName();
    // SAFETY: a constant string that AppKit exports.
    let filenames = unsafe { objc2_app_kit::NSFilenamesPboardType };
    let paths: Vec<Retained<NSString>> = files
        .iter()
        .map(|f| NSString::from_str(&f.to_string_lossy()))
        .collect();
    let paths = NSArray::from_retained_slice(&paths);
    // SAFETY: no owner object, and an array of strings is the property list this type holds.
    let stored = unsafe {
        pasteboard.declareTypes_owner(&NSArray::from_slice(&[filenames]), None);
        pasteboard.setPropertyList_forType(&paths, filenames)
    };
    if !stored {
        return Err("the pasteboard refused the file names".into());
    }
    let info = FakeDrag::alloc().set_ivars(pasteboard);
    // SAFETY: NSObject's init.
    let info: Retained<FakeDrag> = unsafe { msg_send![super(info), init] };
    let delegate: *const AnyObject = Retained::as_ptr(&delegate).cast();
    // SAFETY: performSelector keeps both objects alive until it has run.
    let _: () = unsafe {
        msg_send![&*info, performSelector: sel!(run:), withObject: &*delegate, afterDelay: 0.05f64]
    };
    Ok(())
}

pub fn source_process(_args: &[String]) {}
