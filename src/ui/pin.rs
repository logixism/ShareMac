//! Pins an image to the screen as an always-on-top floating window (ShareX "Pin to screen").

use std::cell::{Cell, RefCell};
use std::ptr;
use std::rc::{Rc, Weak};
use std::time::Duration;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSBackingStoreType, NSButton, NSColor, NSControlStateValueOn, NSEvent, NSEventModifierFlags, NSFloatingWindowLevel,
    NSImage, NSLayoutConstraint, NSMenu, NSMenuItem, NSPanel, NSTextAlignment, NSTextField, NSTrackingArea,
    NSTrackingAreaOptions, NSView, NSWindowCollectionBehavior, NSWindowDelegate, NSWindowStyleMask,
};
use objc2_core_foundation::CFType;
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSArray, NSNotification, NSObjectProtocol, NSString, ns_string};
use objc2_quartz_core::{kCACornerCurveContinuous, kCAGravityResizeAspect};

use super::editor;
use super::hud::{self, HudOptions};
use super::kit::Action;
use super::kit::controls::{ButtonSpec, ButtonStyle, Font, Ink, Weight, button, fix_size, label, menu_item};
use crate::core::context::CaptureContext;
use crate::core::{clipboard, export, services};
use crate::platform::carbon::kVK_Escape;
use crate::platform::geometry::{RectExt, rect, screen_with_mouse};
use crate::platform::task::{self, Task};
use crate::platform::{CGPoint, CGRect, CGSize, Image, mtm};

thread_local! {
    /// The pins on screen.
    static PINS: RefCell<Vec<Rc<Pin>>> = const { RefCell::new(Vec::new()) };
}

/// Pins `image` at `frame` (global Cocoa coordinates), or in the middle of the screen.
pub fn show(image: Image, scale: f64, frame: Option<CGRect>) {
    let pin = Pin::new(mtm(), image, scale, frame);
    PINS.with_borrow_mut(|pins| pins.push(pin.clone()));
    pin.panel.makeKeyAndOrderFront(None);
}

struct Pin {
    image: Image,
    scale: f64,
    panel: Retained<PinPanel>,
    view: Retained<PinView>,
    /// The size of the image in points.
    base_size: CGSize,
    zoom: Cell<f64>,
}

impl Pin {
    fn new(mtm: MainThreadMarker, image: Image, scale: f64, frame: Option<CGRect>) -> Rc<Self> {
        let pixels = export::pixel_size(&image);
        let base_size = CGSize { width: pixels.width / scale, height: pixels.height / scale };
        let frame = frame.unwrap_or_else(|| initial_frame(base_size));
        let panel = PinPanel::new(mtm, frame);
        Rc::new_cyclic(|pin| {
            let view = PinView::new(mtm, pin.clone(), &image);
            panel.setDelegate(Some(ProtocolObject::from_ref(&*view)));
            panel.setContentView(Some(&view));
            panel.makeFirstResponder(Some(&view));
            Pin { image, scale, panel, view, base_size, zoom: Cell::new(frame.width() / base_size.width) }
        })
    }

    fn close(&self) {
        self.panel.orderOut(None);
        self.forget();
    }

    /// Lets go of the pin once the current event is over: the panel, the view or its close button may be handling it.
    fn forget(&self) {
        let removed = PINS.with_borrow_mut(|pins| {
            let index = pins.iter().position(|pin| ptr::eq(&**pin, self))?;
            Some(pins.remove(index))
        });
        if let Some(pin) = removed {
            task::spawn(async move { drop(pin) });
        }
    }

    fn zoom_by(&self, delta: f64) {
        self.set_zoom(self.zoom.get() * (1.0 + delta));
    }

    /// Resizes the panel around its center.
    fn set_zoom(&self, value: f64) {
        let zoom = value.clamp(0.1, 6.0);
        self.zoom.set(zoom);
        let center = self.panel.frame().center();
        let (width, height) = ((self.base_size.width * zoom).round(), (self.base_size.height * zoom).round());
        self.panel.setFrame_display(rect(center.x - width / 2.0, center.y - height / 2.0, width, height), true);
        self.panel.invalidateShadow();
        self.view.show_zoom_badge((zoom * 100.0).round() as i64);
    }

    fn copy(&self) {
        clipboard::copy_image(&self.image, self.scale);
        hud::show("Copied to clipboard", "doc.on.clipboard", HudOptions::default());
    }

    /// An action that does nothing once the pin is gone.
    fn action(self: &Rc<Self>, f: impl Fn(&Pin) + 'static) -> Action {
        let pin = Rc::downgrade(self);
        Rc::new(move || {
            if let Some(pin) = pin.upgrade() {
                f(&pin);
            }
        })
    }

    fn menu(self: &Rc<Self>, mtm: MainThreadMarker) -> Retained<NSMenu> {
        let menu = NSMenu::new(mtm);
        let add = |title: &str, symbol: &str, action: Action| {
            menu.addItem(&menu_item(mtm, title, Some(symbol), action));
        };
        add("Copy", "doc.on.doc", self.action(Pin::copy));
        add(
            "Save As…",
            "square.and.arrow.down",
            self.action(|pin| export::save_as(&pin.image, pin.scale, &CaptureContext::default())),
        );
        add(
            "Annotate",
            "pencil.and.scribble",
            self.action(|pin| editor::open(pin.image.clone(), pin.scale, None, None, None)),
        );
        add("Recognize Text", "text.viewfinder", self.action(|pin| services::recognize_text(pin.image.clone())));
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add("Actual Size", "1.magnifyingglass", self.action(|pin| pin.set_zoom(1.0)));
        menu.addItem(&self.opacity_item(mtm));
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add("Close", "xmark", self.action(Pin::close));
        menu
    }

    fn opacity_item(self: &Rc<Self>, mtm: MainThreadMarker) -> Retained<NSMenuItem> {
        let choices = NSMenu::new(mtm);
        let current = (self.panel.alphaValue() * 100.0).round() as i32;
        for percent in [100, 80, 60, 40] {
            let action = self.action(move |pin| pin.panel.setAlphaValue(f64::from(percent) / 100.0));
            let item = menu_item(mtm, &format!("{percent}%"), None, action);
            if percent == current {
                item.setState(NSControlStateValueOn);
            }
            choices.addItem(&item);
        }
        let item = NSMenuItem::new(mtm);
        item.setTitle(ns_string!("Opacity"));
        let icon =
            NSImage::imageWithSystemSymbolName_accessibilityDescription(ns_string!("circle.lefthalf.filled"), None);
        item.setImage(icon.as_deref());
        item.setSubmenu(Some(&choices));
        item
    }
}

/// In the middle of the screen with the mouse, at most 60 % of its width and height.
fn initial_frame(size: CGSize) -> CGRect {
    let Some(screen) = screen_with_mouse() else { return CGRect { origin: CGPoint::ZERO, size } };
    let visible = screen.visibleFrame();
    let fit = (visible.width() * 0.6 / size.width).min(visible.height() * 0.6 / size.height).min(1.0);
    let (width, height) = (size.width * fit, size.height * fit);
    rect(visible.mid_x() - width / 2.0, visible.mid_y() - height / 2.0, width, height)
}

define_class!(
    // SAFETY: NSPanel has no subclassing requirements beyond those met here; PinPanel does not implement Drop.
    #[unsafe(super(NSPanel))]
    #[thread_kind = MainThreadOnly]
    struct PinPanel;

    impl PinPanel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            true
        }
    }
);

impl PinPanel {
    fn new(mtm: MainThreadMarker, frame: CGRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
        // SAFETY: this is NSPanel's designated initializer, with arguments of the declared types.
        let this: Retained<Self> = unsafe {
            msg_send![
                super(this),
                initWithContentRect: frame,
                styleMask: style,
                backing: NSBackingStoreType::Buffered,
                defer: false
            ]
        };
        this.setOpaque(false);
        this.setBackgroundColor(Some(&NSColor::clearColor()));
        this.setHasShadow(true);
        this.setLevel(NSFloatingWindowLevel);
        // SAFETY: the panel is owned by its `Retained` references, so closing must not release it.
        unsafe { this.setReleasedWhenClosed(false) };
        this.setHidesOnDeactivate(false);
        this.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        this
    }
}

struct PinViewIvars {
    pin: Weak<Pin>,
    /// There while the pointer is on the image.
    close_button: RefCell<Option<Retained<NSButton>>>,
    /// The zoom level, shown for a moment after it changed.
    badge: Retained<NSTextField>,
    badge_timer: RefCell<Option<Task>>,
}

define_class!(
    /// The image, and everything the user does with it.
    // SAFETY: NSView has no subclassing requirements beyond those met here; PinView does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = PinViewIvars]
    struct PinView;

    impl PinView {
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.add_close_button();
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            let button = self.ivars().close_button.take();
            if let Some(button) = button {
                button.removeFromSuperview();
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let Some(pin) = self.pin() else { return };
            if event.clickCount() == 2 {
                pin.close();
            } else {
                pin.panel.performWindowDragWithEvent(event);
            }
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &NSEvent) {
            let Some(menu) = self.pin().map(|pin| pin.menu(self.mtm())) else { return };
            NSMenu::popUpContextMenu_withEvent_forView(&menu, event, self);
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            let Some(pin) = self.pin() else { return };
            let delta = event.scrollingDeltaY() * if event.hasPreciseScrollingDeltas() { 0.005 } else { 0.05 };
            if event.modifierFlags().contains(NSEventModifierFlags::Option) {
                pin.panel.setAlphaValue((pin.panel.alphaValue() + delta).clamp(0.15, 1.0));
            } else {
                pin.zoom_by(delta);
            }
        }

        #[unsafe(method(magnifyWithEvent:))]
        fn magnify(&self, event: &NSEvent) {
            if let Some(pin) = self.pin() {
                pin.zoom_by(event.magnification());
            }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if self.pin().is_some_and(|pin| handle_key(&pin, event)) {
                return;
            }
            // SAFETY: calls the overridden method with its own signature.
            let _: () = unsafe { msg_send![super(self), keyDown: event] };
        }
    }

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for PinView {}

    // SAFETY: the method has the signature the protocol declares.
    unsafe impl NSWindowDelegate for PinView {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _notification: &NSNotification) {
            if let Some(pin) = self.pin() {
                pin.forget();
            }
        }
    }
);

/// Whether the key did something.
fn handle_key(pin: &Pin, event: &NSEvent) -> bool {
    if u32::from(event.keyCode()) == kVK_Escape {
        pin.close();
        return true;
    }
    if !event.modifierFlags().contains(NSEventModifierFlags::Command) {
        return false;
    }
    let Some(key) = event.charactersIgnoringModifiers() else { return false };
    if key.isEqualToString(ns_string!("c")) {
        pin.copy();
    } else if key.isEqualToString(ns_string!("w")) {
        pin.close();
    } else {
        return false;
    }
    true
}

impl PinView {
    fn new(mtm: MainThreadMarker, pin: Weak<Pin>, image: &CGImage) -> Retained<Self> {
        let badge = label(mtm, "", Font::system(11.0, Weight::Semibold).with_fixed_digits(), Ink::White);
        badge.setAlignment(NSTextAlignment::Center);
        badge.setWantsLayer(true);
        if let Some(layer) = badge.layer() {
            layer.setBackgroundColor(Some(&NSColor::blackColor().colorWithAlphaComponent(0.6).CGColor()));
            layer.setCornerRadius(9.0);
        }
        badge.setHidden(true);
        fix_size(&badge, Some(60.0), Some(18.0));

        let this = Self::alloc(mtm).set_ivars(PinViewIvars {
            pin,
            close_button: RefCell::new(None),
            badge: badge.clone(),
            badge_timer: RefCell::new(None),
        });
        // SAFETY: `init` is NSView's initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.setWantsLayer(true);
        if let Some(layer) = this.layer() {
            let contents: &CFType = image;
            // SAFETY: a CGImage is one of the documented kinds of contents.
            unsafe { layer.setContents(Some(contents.as_ref())) };
            // SAFETY: the constant is immutable.
            layer.setContentsGravity(unsafe { kCAGravityResizeAspect });
            layer.setCornerRadius(8.0);
            // SAFETY: the constant is immutable.
            layer.setCornerCurve(unsafe { kCACornerCurveContinuous });
            layer.setMasksToBounds(true);
            layer.setBorderWidth(0.5);
            layer.setBorderColor(Some(&NSColor::whiteColor().colorWithAlphaComponent(0.35).CGColor()));
        }
        let options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::ActiveAlways
            | NSTrackingAreaOptions::InVisibleRect;
        // SAFETY: the owner is the view that holds the area, and there is no user info.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                CGRect::ZERO,
                options,
                Some(&this),
                None,
            )
        };
        this.addTrackingArea(&area);

        this.addSubview(&badge);
        NSLayoutConstraint::activateConstraints(&NSArray::from_retained_slice(&[
            badge.centerXAnchor().constraintEqualToAnchor(&this.centerXAnchor()),
            badge.centerYAnchor().constraintEqualToAnchor(&this.centerYAnchor()),
        ]));
        this
    }

    fn pin(&self) -> Option<Rc<Pin>> {
        self.ivars().pin.upgrade()
    }

    fn add_close_button(&self) {
        let ivars = self.ivars();
        if ivars.close_button.borrow().is_some() {
            return;
        }
        let Some(pin) = self.pin() else { return };
        let button = button(
            self.mtm(),
            ButtonSpec {
                font: Font::system(11.0, Weight::Bold),
                label_size: Some((18.0, 18.0)),
                ..ButtonSpec::icon("xmark", "Close (Esc)", ButtonStyle::Glass, pin.action(Pin::close))
            },
        );
        self.addSubview(&button);
        // The middle of the 40×40 pt corner.
        NSLayoutConstraint::activateConstraints(&NSArray::from_retained_slice(&[
            button.centerXAnchor().constraintEqualToAnchor_constant(&self.trailingAnchor(), -20.0),
            button.centerYAnchor().constraintEqualToAnchor_constant(&self.topAnchor(), 20.0),
        ]));
        ivars.close_button.replace(Some(button));
    }

    fn show_zoom_badge(&self, percent: i64) {
        let ivars = self.ivars();
        ivars.badge.setStringValue(&NSString::from_str(&format!("{percent}%")));
        ivars.badge.setHidden(false);
        let badge = objc2::rc::Weak::from_retained(&ivars.badge);
        let timer = task::after_main(Duration::from_millis(800), move || {
            if let Some(badge) = badge.load() {
                badge.setHidden(true);
            }
        });
        let old = ivars.badge_timer.replace(Some(timer));
        if let Some(old) = old {
            old.cancel();
        }
    }
}
