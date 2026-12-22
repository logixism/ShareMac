//! Standalone windows put ShareMac in the Dock and app switcher. Floating panels and capture overlays don't.

use std::cell::Cell;

use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSWindow, NSWindowCollectionBehavior,
    NSWindowStyleMask, NSWindowTabbingMode,
};

use crate::platform::CGRect;

thread_local! {
    // Count open windows, not visible ones: hiding the app or minimizing a window shouldn't remove it from ⌘Tab.
    static OPEN: Cell<usize> = const { Cell::new(0) };
}

#[derive(Default)]
pub(super) struct AppWindowIvars {
    open: Cell<bool>,
}

define_class!(
    // SAFETY: NSWindow has no subclassing requirements beyond those met here; AppWindow does not implement Drop.
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    #[ivars = AppWindowIvars]
    pub(super) struct AppWindow;

    impl AppWindow {
        #[unsafe(method(close))]
        fn close_window(&self) {
            let was_open = self.ivars().open.replace(false);
            // SAFETY: calls NSWindow's implementation with its declared signature.
            let _: () = unsafe { msg_send![super(self), close] };
            if was_open {
                let remaining = OPEN.get() - 1;
                OPEN.set(remaining);
                if remaining == 0 {
                    let app = NSApplication::sharedApplication(self.mtm());
                    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
                }
            }
        }
    }
);

impl AppWindow {
    pub(super) fn new(mtm: MainThreadMarker, frame: CGRect, extra_style: NSWindowStyleMask) -> Retained<Self> {
        let style =
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable | extra_style;
        let this = Self::alloc(mtm).set_ivars(AppWindowIvars::default());
        // SAFETY: NSWindow's designated initializer. The owner holds a Retained, so closing must not release it.
        let this = unsafe {
            let window: Retained<Self> = msg_send![
                super(this),
                initWithContentRect: frame,
                styleMask: style,
                backing: NSBackingStoreType::Buffered,
                defer: false
            ];
            window.setReleasedWhenClosed(false);
            window
        };
        this.setTabbingMode(NSWindowTabbingMode::Disallowed);
        this.setCollectionBehavior(NSWindowCollectionBehavior::ParticipatesInCycle);
        this
    }

    pub(super) fn show(&self) {
        let app = NSApplication::sharedApplication(self.mtm());
        if !self.ivars().open.replace(true) {
            let count = OPEN.get();
            OPEN.set(count + 1);
            if count == 0 {
                app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
            }
        }
        app.activate();
        self.makeKeyAndOrderFront(None);
    }
}
