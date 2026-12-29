//! What macOS needs that neither Slint nor winit does.
//!
//! Files opened from Finder, the Dock or `open` reach a Mac app as `application:openURLs:`. winit 0.30 installs its own
//! application delegate and panics if it is replaced, so the method is added to winit's class instead. This is from
//! spike test 3 (docs/design/gui-spike.md).

// The system has no safe interface for these. Each block says why it is sound.
#![allow(unsafe_code)]

use std::cell::RefCell;
use std::path::PathBuf;

use objc2::runtime::{AnyClass, AnyObject, Imp, ProtocolObject, Sel};
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{NSApplication, NSColorSpace, NSView};
use objc2_foundation::{NSArray, NSURL};
use slint::winit_030::WinitWindowAccessor;
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

type Callback = Box<dyn Fn(Vec<PathBuf>)>;

thread_local! {
    static ON_FILES: RefCell<Option<Callback>> = const { RefCell::new(None) };
}

unsafe extern "C-unwind" fn open_urls(
    _delegate: *const AnyObject,
    _selector: Sel,
    _application: *const AnyObject,
    urls: *const NSArray<NSURL>,
) {
    // SAFETY: AppKit passes an array of URLs that lives for the length of the call.
    let Some(urls) = (unsafe { urls.as_ref() }) else {
        return;
    };
    let paths: Vec<PathBuf> = urls
        .iter()
        .filter(|u| u.isFileURL())
        .filter_map(|u| u.path())
        .map(|p| PathBuf::from(p.to_string()))
        .collect();
    // Handed on in a later turn, so that nothing of the app's runs inside AppKit's call.
    let _ = slint::invoke_from_event_loop(move || {
        ON_FILES.with_borrow(|callback| {
            if let Some(callback) = callback {
                callback(paths);
            }
        });
    });
}

/// Calls `on_files` on the windows' thread with each group of files the system asks the app to open. Call after the
/// backend has been selected, by when the delegate exists, and before the event loop runs, as which the files that
/// started the app are delivered.
pub(crate) fn watch(on_files: impl Fn(Vec<PathBuf>) + 'static) -> Result<(), String> {
    let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    let application = NSApplication::sharedApplication(main);
    let delegate = application
        .delegate()
        .ok_or("no application delegate yet")?;
    ON_FILES.set(Some(Box::new(on_files)));

    let object: &ProtocolObject<_> = &delegate;
    // SAFETY: a protocol object is an Objective-C object.
    let object = unsafe { &*(object as *const ProtocolObject<_> as *const AnyObject) };
    let class: *const AnyClass = object.class();
    type OpenUrls =
        unsafe extern "C-unwind" fn(*const AnyObject, Sel, *const AnyObject, *const NSArray<NSURL>);
    // SAFETY: the runtime stores every method as `Imp` and calls it with the signature that the type string gives:
    // nothing returned; self, selector and two objects taken.
    let added = unsafe {
        let method = std::mem::transmute::<OpenUrls, Imp>(open_urls);
        objc2::ffi::class_addMethod(
            class.cast_mut(),
            sel!(application:openURLs:),
            method,
            c"v@:@@".as_ptr(),
        )
    };
    if !added.as_bool() {
        return Err("winit's delegate already has application:openURLs:".into());
    }
    // AppKit notes what a delegate responds to when it is set, so set it again.
    application.setDelegate(None);
    application.setDelegate(Some(&delegate));
    Ok(())
}

/// Says that the window's colours are sRGB. FemtoVG's reach a wide-gamut screen as that screen's own without this, so
/// that they look stronger than they are. The window must have been shown.
pub(crate) fn use_srgb(window: &slint::Window) {
    window.with_winit_window(|w| {
        let Ok(handle) = w.window_handle() else {
            return;
        };
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return;
        };
        // SAFETY: the view is winit's, which lives as long as the window borrowed here, and this is the main thread.
        let view: &NSView = unsafe { appkit.ns_view.cast().as_ref() };
        if let Some(window) = view.window() {
            window.setColorSpace(Some(&NSColorSpace::sRGBColorSpace()));
        }
    });
}
