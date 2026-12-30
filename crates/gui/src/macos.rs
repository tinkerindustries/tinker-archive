//! What macOS needs that neither Slint nor winit does.
//!
//! Files opened from Finder, the Dock or `open` reach a Mac app as `application:openURLs:`. winit 0.30 installs its own
//! application delegate and panics if it is replaced, so the method is added to winit's class instead. This is from
//! spike test 3 (docs/design/gui-spike.md).
//!
//! Finder's two commands are Services (docs/design/packaging.md, section 4). `Info.plist` names them, and the object
//! here is the application's services provider, which answers them.

// The system has no safe interface for these. Each block says why it is sound.
#![allow(unsafe_code)]

use std::cell::RefCell;
use std::path::PathBuf;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Imp, NSObject, ProtocolObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationDidFinishLaunchingNotification, NSColorSpace, NSPasteboard,
    NSPasteboardTypeFileURL, NSView,
};
use objc2_foundation::{
    NSAppleEventDescriptor, NSAppleEventManager, NSArray, NSNotification, NSNotificationCenter,
    NSString, NSURL,
};
use slint::winit_030::WinitWindowAccessor;
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::launch::{self, StartEvent};
use crate::single::{Command, Request};

/// What the system tells the app.
pub(crate) enum Heard {
    /// Files to open, or one of the two services with its files.
    Asked(Request),
    /// The app has finished starting. `plain` is false if it was started for files or for a service, among other
    /// things.
    Launched { plain: bool },
}

type Callback = Box<dyn Fn(Heard)>;

thread_local! {
    static HEARD: RefCell<Option<Callback>> = const { RefCell::new(None) };
    /// The services provider, which the notification centre does not keep alive.
    static PROVIDER: RefCell<Option<Retained<Provider>>> = const { RefCell::new(None) };
}

/// Handed on in a later turn, so that nothing of the app's runs inside AppKit's call.
fn hand_on(heard: Heard) {
    let _ = slint::invoke_from_event_loop(move || {
        HEARD.with_borrow(|callback| {
            if let Some(callback) = callback {
                callback(heard);
            }
        });
    });
}

/// The files a service was asked about. Finder puts one item with a file URL on the pasteboard for each.
fn files(pasteboard: &NSPasteboard) -> Vec<PathBuf> {
    // SAFETY: a constant of AppKit's.
    let file_url = unsafe { NSPasteboardTypeFileURL };
    let Some(items) = pasteboard.pasteboardItems() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| item.stringForType(file_url))
        .filter_map(|url| NSURL::URLWithString(&url))
        .filter(|url| url.isFileURL())
        .filter_map(|url| url.path())
        .map(|path| PathBuf::from(path.to_string()))
        .collect()
}

fn service(command: Command, pasteboard: &NSPasteboard) {
    let paths = files(pasteboard);
    // A request without files would open the empty window.
    if !paths.is_empty() {
        hand_on(Heard::Asked(Request { command, paths }));
    }
}

/// What the current Apple event says of this start, or `None` if there is none, as in most starts for files or for a
/// service (macOS 26.5.1). Only in `didFinishLaunching` is it the event of the start.
///
/// `NSApplicationLaunchIsDefaultLaunchKey` would be the obvious thing to ask instead. But it is 0 for a plain `open`
/// too when a kill or a crash left saved window state behind, and the empty window would then be three seconds late.
fn start_event() -> Option<StartEvent> {
    let event = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent()?;
    // SAFETY: NSAppleEventDescriptor's `eventClass` and `eventID` take nothing and return a four-character code, which
    // is a `u32`.
    let (class, id): (u32, u32) =
        unsafe { (msg_send![&event, eventClass], msg_send![&event, eventID]) };
    // SAFETY: `paramDescriptorForKeyword:` takes a four-character code and returns a descriptor or nil.
    let data: Option<Retained<NSAppleEventDescriptor>> =
        unsafe { msg_send![&event, paramDescriptorForKeyword: launch::PROPERTY_DATA] };
    Some(StartEvent {
        class,
        id,
        data: data.map(|data| data.enumCodeValue()),
    })
}

define_class!(
    // SAFETY: NSObject asks nothing of its subclasses, and this one has no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "TinkerArchiveServices"]
    struct Provider;

    impl Provider {
        // The names are those of `NSMessage` in Info.plist. AppKit calls each with these three arguments. Nothing is
        // written to `error`, which would only be logged.
        #[unsafe(method(extractHere:userData:error:))]
        fn extract_here(
            &self,
            pasteboard: &NSPasteboard,
            _data: Option<&NSString>,
            _error: *mut *mut NSString,
        ) {
            service(Command::ExtractHere, pasteboard);
        }

        #[unsafe(method(extractToFolder:userData:error:))]
        fn extract_to_folder(
            &self,
            pasteboard: &NSPasteboard,
            _data: Option<&NSString>,
            _error: *mut *mut NSString,
        ) {
            service(Command::ExtractTo, pasteboard);
        }

        #[unsafe(method(didFinishLaunching:))]
        fn did_finish_launching(&self, _notification: &NSNotification) {
            let plain = launch::plain_start(start_event());
            hand_on(Heard::Launched { plain });
        }
    }
);

/// Makes the services' provider, and has it told when the app has started.
fn provide_services(main: MainThreadMarker, application: &NSApplication) {
    let this = Provider::alloc(main).set_ivars(());
    // SAFETY: the signature of NSObject's `init`.
    let provider: Retained<Provider> = unsafe { msg_send![super(this), init] };
    // SAFETY: the object answers the messages that Info.plist names, and AppKit keeps it.
    unsafe { application.setServicesProvider(Some(&provider)) };
    // SAFETY: the selector is a method above that takes the notification, the name is AppKit's, and the observer is
    // kept for as long as the program runs.
    unsafe {
        NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
            &provider,
            sel!(didFinishLaunching:),
            Some(NSApplicationDidFinishLaunchingNotification),
            None,
        );
    }
    PROVIDER.set(Some(provider));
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
    hand_on(Heard::Asked(Request {
        command: Command::Open,
        paths,
    }));
}

/// Calls `heard` on the windows' thread with what the system asks of the app: files to open, the two services, and that
/// it has started. Call after the backend has been selected, by when the delegate exists, and before the event loop
/// runs, as which the files that started the app are delivered.
pub(crate) fn watch(heard: impl Fn(Heard) + 'static) -> Result<(), String> {
    let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    let application = NSApplication::sharedApplication(main);
    HEARD.set(Some(Box::new(heard)));
    provide_services(main, &application);
    let delegate = application
        .delegate()
        .ok_or("no application delegate yet")?;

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
