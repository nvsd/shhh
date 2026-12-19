//! macOS: the `NSApplication` CEF needs, and the window ([`Shell`]).

mod window;

use std::cell::Cell;

use cef::application_mac::{CefAppProtocol, CrAppControlProtocol, CrAppProtocol};
use cef::*;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObjectProtocol};
use objc2::{ClassType, DefinedClass, MainThreadMarker, define_class, extern_methods, msg_send};
use objc2_app_kit::{NSApp, NSApplication, NSApplicationActivationPolicy, NSEvent};

pub use window::Shell;

#[derive(Default)]
pub struct AppIvars {
    handling_send_event: Cell<Bool>,
}

define_class!(
    /// The application object, conforming to the protocols Chromium checks for.
    #[unsafe(super(NSApplication))]
    #[ivars = AppIvars]
    pub struct BrowserApplication;

    impl BrowserApplication {
        #[unsafe(method(sendEvent:))]
        unsafe fn send_event(&self, event: &NSEvent) {
            let was = self.ivars().handling_send_event.get();
            self.ivars().handling_send_event.set(Bool::YES);
            let _: () = unsafe { msg_send![super(self), sendEvent: event] };
            self.ivars().handling_send_event.set(was);
        }

        /// Quitting (from the Dock or a logout) closes the browser first; Chromium needs to
        /// leave its run loop on its own to shut down cleanly.
        #[unsafe(method(terminate:))]
        unsafe fn terminate(&self, _sender: Option<&AnyObject>) {
            crate::engine::quit_now();
        }
    }

    unsafe impl CrAppControlProtocol for BrowserApplication {
        #[unsafe(method(setHandlingSendEvent:))]
        unsafe fn _set_handling_send_event(&self, handling: Bool) {
            self.ivars().handling_send_event.set(handling);
        }
    }

    unsafe impl CrAppProtocol for BrowserApplication {
        #[unsafe(method(isHandlingSendEvent))]
        unsafe fn _is_handling_send_event(&self) -> Bool {
            self.ivars().handling_send_event.get()
        }
    }

    unsafe impl CefAppProtocol for BrowserApplication {}
);

impl BrowserApplication {
    extern_methods! {
        #[unsafe(method(sharedApplication))]
        fn shared_application() -> Retained<Self>;
    }
}

pub fn main() {
    let Ok(exe) = std::env::current_exe() else { std::process::exit(1) };
    let loader = library_loader::LibraryLoader::new(&exe, false);
    if !loader.load() {
        eprintln!("shhh-browser: couldn't load the Chromium Embedded Framework");
        std::process::exit(1);
    }
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);

    // The application object must be ours before anything else asks for `NSApp`.
    let Some(mtm) = MainThreadMarker::new() else { std::process::exit(1) };
    let _ = BrowserApplication::shared_application();
    let app = NSApp(mtm);
    if !app.isKindOfClass(BrowserApplication::class()) {
        eprintln!("shhh-browser: NSApp isn't the browser's application");
        std::process::exit(1);
    }
    // No Dock icon and no menu bar of its own: it belongs to Shhh.
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let args = args::Args::new();
    let code = execute_process(Some(args.as_main_args()), None, std::ptr::null_mut());
    if code >= 0 {
        std::process::exit(code);
    }
    crate::engine::run_browser(&args);
    drop(loader);
}
