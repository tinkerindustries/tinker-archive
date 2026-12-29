//! Files opened from Finder, the Dock or `open` reach a Mac app as `application:openURLs:`.
//! COPY THIS into phase 5.
//!
//! winit 0.30 installs its own application delegate and panics if it is replaced, so the method is
//! added to winit's class instead. Call [`watch`] after the backend has been selected (the
//! delegate exists by then) and before the event loop runs (the files that launched the app are
//! delivered as it starts).

use std::cell::RefCell;
use std::path::PathBuf;

use objc2::runtime::{AnyClass, AnyObject, Imp, ProtocolObject, Sel};
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::NSApplication;
use objc2_foundation::{NSArray, NSURL};

type Callback = Box<dyn FnMut(Vec<PathBuf>)>;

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
    // Handed on in a later turn, so that the callback runs outside AppKit's call.
    let _ = slint::invoke_from_event_loop(move || {
        ON_FILES.with_borrow_mut(|callback| {
            if let Some(callback) = callback {
                callback(paths);
            }
        });
    });
}

/// Calls `on_files` on the UI thread with each group of files the system asks the app to open.
pub fn watch(on_files: impl FnMut(Vec<PathBuf>) + 'static) -> Result<(), String> {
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
    // SAFETY: the runtime stores every method as `Imp` and calls it with the signature that the
    // type string gives: nothing returned; self, selector and two objects taken.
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
