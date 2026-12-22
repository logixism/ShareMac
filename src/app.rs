//! Application start-up: activation policy, menu bar item, main menu.

use std::cell::OnceCell;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSBezierPath, NSEventMask,
    NSEventModifierFlags, NSImage, NSLineCapStyle, NSLineJoinStyle, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength,
};
use objc2_foundation::{NSNotification, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, ns_string};

use crate::core::recorder::Recorder;
use crate::core::services;
use crate::platform::mtm;
use crate::platform::observe::Subscription;
use crate::ui::{menu_panel, settings};

/// Runs the app; returns when it quits.
pub fn run() {
    let mtm = mtm();
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    main_menu(&app);
    // The application doesn't retain its delegate; this reference lasts as long as it runs.
    let delegate = AppDelegate::new(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.run();
}

#[derive(Default)]
struct AppDelegateIvars {
    status_item: OnceCell<Retained<NSStatusItem>>,
    recording: OnceCell<Subscription>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; AppDelegate does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = AppDelegateIvars]
    struct AppDelegate;

    impl AppDelegate {
        #[unsafe(method(togglePanel:))]
        fn toggle_panel(&self, _sender: Option<&AnyObject>) {
            if let Some(button) = self.ivars().status_item.get().and_then(|item| item.button(self.mtm())) {
                menu_panel::toggle(&button);
            }
        }
    }

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for AppDelegate {}

    // SAFETY: the methods have the signatures the protocol declares.
    unsafe impl NSApplicationDelegate for AppDelegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _notification: &NSNotification) {
            self.add_status_item();
            services::start();
        }

        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn should_handle_reopen(&self, app: &NSApplication, _has_visible_windows: bool) -> bool {
            // A Dock click should return to the open windows, even when they're all minimized.
            if app.activationPolicy() == NSApplicationActivationPolicy::Regular {
                true
            } else {
                settings::show(None);
                false
            }
        }
    }
);

impl AppDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(AppDelegateIvars::default());
        // SAFETY: `init` is NSObject's initializer.
        unsafe { msg_send![super(this), init] }
    }

    fn add_status_item(&self) {
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        if let Some(button) = item.button(self.mtm()) {
            button.setAccessibilityLabel(Some(ns_string!("ShareMac")));
            // SAFETY: the target outlives the button, and implements `togglePanel:`.
            unsafe {
                button.setTarget(Some(self));
                button.setAction(Some(sel!(togglePanel:)));
            }
            // Opens on the press, as a menu does.
            button.sendActionOn(NSEventMask::LeftMouseDown);

            let recorder = Recorder::shared();
            let glyph = menu_bar_glyph();
            button.setImage(Some(&glyph));
            let recording = recorder.changed.subscribe(move || {
                if Recorder::shared().is_recording() {
                    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                        ns_string!("record.circle"),
                        Some(ns_string!("ShareMac")),
                    );
                    button.setImage(image.as_deref());
                } else {
                    button.setImage(Some(&glyph));
                }
            });
            let _ = self.ivars().recording.set(recording);
        }
        let _ = self.ivars().status_item.set(item);
    }
}

/// The app icon reduced to a template image: the Mac pointer folded into a paper plane, trailing a loop-de-loop. Same
/// geometry as Resources/AppIcon.icon, sized for a 16 pt bar item.
fn menu_bar_glyph() -> Retained<NSImage> {
    let draw = RcBlock::new(|_rect: NSRect| {
        draw_glyph();
        Bool::YES
    });
    let image = NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(16.2, 16.0), true, &draw);
    image.setTemplate(true);
    image
}

fn draw_glyph() {
    const OUTLINE: [(f64, f64); 7] =
        [(13.66, 1.95), (6.13, 5.95), (8.77, 6.9), (6.58, 9.66), (7.75, 10.59), (9.91, 7.93), (11.15, 10.26)];
    let pointer = polyline(OUTLINE.into_iter().map(|(x, y)| NSPoint::new(x, y)));
    pointer.closePath();
    pointer.setLineJoinStyle(NSLineJoinStyle::Round);
    pointer.setLineWidth(0.56);
    pointer.fill();
    pointer.stroke();

    // Prolate cycloid (x = t − d·sin t, y = 1 − d·cos t): one self-crossing loop, rotated and scaled so it runs from
    // the lower left into the plane's tail.
    const D: f64 = 2.5;
    const RANGE: f64 = 3.2987;
    let trail = polyline((0..=120).map(|i| {
        let t = -RANGE + 2.0 * RANGE * f64::from(i) / 120.0;
        let (x, y) = (t - D * t.sin(), 1.0 - D * t.cos());
        NSPoint::new(0.6456 * x + 0.5811 * y + 2.4, -0.5811 * x + 0.6456 * y + 10.3623)
    }));
    trail.setLineWidth(1.1);
    trail.setLineCapStyle(NSLineCapStyle::Round);
    trail.setLineJoinStyle(NSLineJoinStyle::Round);
    trail.stroke();
}

fn polyline(points: impl Iterator<Item = NSPoint>) -> Retained<NSBezierPath> {
    let path = NSBezierPath::bezierPath();
    for (index, point) in points.enumerate() {
        if index == 0 {
            path.moveToPoint(point);
        } else {
            path.lineToPoint(point);
        }
    }
    path
}

/// The menu also supplies keyboard shortcuts while ShareMac is a menu bar accessory.
/// There is no Close item: its ⌘W would keep pinned images and the annotation canvas from handling theirs.
fn main_menu(app: &NSApplication) {
    let mtm = app.mtm();
    let command = NSEventModifierFlags::Command;
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), ns_string!(""));
    add_submenu(
        mtm,
        &menu,
        "ShareMac",
        &[
            Some(("Hide ShareMac", sel!(hide:), "h", command)),
            Some(("Hide Others", sel!(hideOtherApplications:), "h", command | NSEventModifierFlags::Option)),
            Some(("Show All", sel!(unhideAllApplications:), "", command)),
            None,
            Some(("Quit ShareMac", sel!(terminate:), "q", command)),
        ],
    );
    add_submenu(
        mtm,
        &menu,
        "Edit",
        &[
            Some(("Undo", sel!(undo:), "z", command)),
            Some(("Redo", sel!(redo:), "z", command | NSEventModifierFlags::Shift)),
            None,
            Some(("Cut", sel!(cut:), "x", command)),
            Some(("Copy", sel!(copy:), "c", command)),
            Some(("Paste", sel!(paste:), "v", command)),
            Some(("Delete", sel!(delete:), "", command)),
            Some(("Select All", sel!(selectAll:), "a", command)),
        ],
    );
    let windows = add_submenu(
        mtm,
        &menu,
        "Window",
        &[
            Some(("Minimize", sel!(performMiniaturize:), "m", command)),
            Some(("Zoom", sel!(performZoom:), "", command)),
            None,
            Some(("Bring All to Front", sel!(arrangeInFront:), "", command)),
        ],
    );
    app.setMainMenu(Some(&menu));
    app.setWindowsMenu(Some(&windows));
}

/// Title, action, key equivalent and its modifiers; `None` is a separator.
type MenuEntry = Option<(&'static str, Sel, &'static str, NSEventModifierFlags)>;

fn add_submenu(mtm: MainThreadMarker, menu: &NSMenu, title: &str, entries: &[MenuEntry]) -> Retained<NSMenu> {
    let submenu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
    for entry in entries {
        let Some((title, action, key, modifiers)) = *entry else {
            submenu.addItem(&NSMenuItem::separatorItem(mtm));
            continue;
        };
        // SAFETY: these are standard actions, sent along the responder chain to an object that implements them.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(title),
                Some(action),
                &NSString::from_str(key),
            )
        };
        item.setKeyEquivalentModifierMask(modifiers);
        submenu.addItem(&item);
    }
    let holder = NSMenuItem::new(mtm);
    holder.setSubmenu(Some(&submenu));
    menu.addItem(&holder);
    submenu
}
