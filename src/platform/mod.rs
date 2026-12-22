//! What the Swift runtime and its overlays supplied: an executor, change notification, geometry, C bindings.

pub mod carbon;
pub mod crypto;
pub mod files;
pub mod geometry;
pub mod graphics;
pub mod observe;
pub mod task;

use objc2::MainThreadMarker;
use objc2_app_kit::NSApplication;
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSString, ns_string};

pub use objc2_core_foundation::{CGPoint, CGRect, CGSize};

/// An immutable bitmap.
pub type Image = CFRetained<CGImage>;

/// Carries an immutable CoreFoundation or Objective-C object to another queue.
///
/// Take the value out with `into_inner`: naming `.0` inside a closure captures the bare field, which is not `Send`.
pub struct SendBox<T>(pub T);

// SAFETY: only used for objects that are immutable or handed over, never shared while being mutated.
unsafe impl<T> Send for SendBox<T> {}

impl<T> SendBox<T> {
    pub fn into_inner(self) -> T {
        self.0
    }
}

/// The main thread marker, for code that is only ever reached from the main thread.
pub fn mtm() -> MainThreadMarker {
    MainThreadMarker::new().expect("ShareMac's UI state is main-thread only")
}

/// Brings ShareMac to the front.
pub fn activate_app() {
    NSApplication::sharedApplication(mtm()).activate();
}

/// Writes "ShareMac: `message`" to the system log.
pub fn log(message: &str) {
    unsafe extern "C" {
        fn NSLog(format: &NSString, ...);
    }
    let text = NSString::from_str(message);
    // SAFETY: the format takes exactly one object, which outlives the call.
    unsafe { NSLog(ns_string!("ShareMac: %@"), &*text) }
}
