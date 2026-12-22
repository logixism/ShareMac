//! Full-screen frozen overlays (one per display) used for every interactive capture.

use std::cell::{Cell, RefCell};
use std::mem::ManuallyDrop;
use std::ptr;
use std::rc::{Rc, Weak};

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBackingStoreType, NSColor, NSCursor, NSEvent, NSScreenSaverWindowLevel, NSView,
    NSWindow, NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::NSMouseInRect;

use crate::annotation::annotation::AnnotatorAction;
use crate::annotation::canvas::{CanvasView, Purpose, WindowTarget, frozen_image_view};
use crate::core::screen_capture::{FrozenDisplay, WindowInfo};
use crate::platform::geometry::{RectExt, to_global, to_screen_local, visible_outline};
use crate::platform::graphics::Color;
use crate::platform::{CGPoint, CGRect, Image, activate_app, mtm, task};

pub enum Outcome {
    /// `screen_rect` is in global Cocoa coordinates.
    Annotated {
        image: Image,
        scale: f64,
        screen_rect: CGRect,
        action: AnnotatorAction,
    },
    /// `rect` is in the display's top-left-origin points.
    Area {
        display: FrozenDisplay,
        rect: CGRect,
        window_id: Option<u32>,
    },
    Color(Color),
    Cancelled,
}

thread_local! {
    /// The session on screen.
    ///
    /// Never destroyed: `exit` runs the main thread's destructors, and closing windows then could reach for state that
    /// is already gone.
    static CURRENT: RefCell<ManuallyDrop<Option<Rc<Session>>>> = const { RefCell::new(ManuallyDrop::new(None)) };
}

/// Shows the overlay; one that is still open is cancelled first.
pub fn begin(
    displays: Vec<FrozenDisplay>,
    windows: Vec<WindowInfo>,
    purpose: Purpose,
    completion: impl FnOnce(Outcome) + 'static,
) {
    let open = CURRENT.with_borrow(|current| (**current).clone());
    if let Some(open) = open {
        open.finish(Outcome::Cancelled);
    }
    let mtm = mtm();
    let session = Rc::new_cyclic(|session| Session {
        overlays: displays.into_iter().map(|display| Overlay::new(mtm, display, &windows, purpose, session)).collect(),
        completion: Cell::new(Some(Box::new(completion))),
    });
    CURRENT.with_borrow_mut(|current| **current = Some(Rc::clone(&session)));
    session.show();
}

pub fn is_active() -> bool {
    CURRENT.with_borrow(|current| current.is_some())
}

define_class!(
    // SAFETY: NSWindow has no subclassing requirements beyond those met here; OverlayWindow does not implement Drop.
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    struct OverlayWindow;

    impl OverlayWindow {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            true
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main(&self) -> bool {
            true
        }
    }
);

impl OverlayWindow {
    fn new(mtm: MainThreadMarker, frame: CGRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: this is NSWindow's designated initializer, with arguments of the declared types.
        let this: Retained<Self> = unsafe {
            msg_send![
                super(this),
                initWithContentRect: frame,
                styleMask: NSWindowStyleMask::Borderless,
                backing: NSBackingStoreType::Buffered,
                defer: false
            ]
        };
        this.setFrame_display(frame, false);
        this.setLevel(NSScreenSaverWindowLevel);
        this.setOpaque(true);
        this.setBackgroundColor(Some(&NSColor::blackColor()));
        this.setHasShadow(false);
        // SAFETY: the window is owned by its `Retained` references, so closing must not release it.
        unsafe { this.setReleasedWhenClosed(false) };
        this.setAnimationBehavior(NSWindowAnimationBehavior::None);
        this.setAcceptsMouseMovedEvents(true);
        this.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        this
    }
}

/// The overlay of one display.
struct Overlay {
    window: Retained<OverlayWindow>,
    canvas: Retained<CanvasView>,
}

impl Overlay {
    fn new(
        mtm: MainThreadMarker,
        display: FrozenDisplay,
        windows: &[WindowInfo],
        purpose: Purpose,
        session: &Weak<Session>,
    ) -> Self {
        let frame = display.frame();
        let local = CGRect::new(CGPoint::ZERO, frame.size);
        let window = OverlayWindow::new(mtm, frame);
        let canvas = CanvasView::new(mtm, local, display.image.clone(), purpose);
        canvas.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        canvas.set_captured_cursor(display.cursor.clone(), display.cursor_location);
        let targets = windows.iter().filter_map(|info| {
            let rect = to_screen_local(info.frame, &display.screen).intersection(local);
            (rect.width() > 20.0 && rect.height() > 20.0).then_some(WindowTarget { id: info.id, rect })
        });
        canvas.set_window_targets(targets.collect());
        canvas.set_screen_outline(visible_outline(&display.screen));

        let container = NSView::initWithFrame(NSView::alloc(mtm), local);
        container.addSubview(&frozen_image_view(mtm, local, &display.image));
        container.addSubview(&canvas);
        window.setContentView(Some(&container));
        wire(&canvas, display, session);
        Overlay { window, canvas }
    }
}

/// Connects the canvas to its session, which owns it.
fn wire(canvas: &CanvasView, display: FrozenDisplay, session: &Weak<Session>) {
    let weak = Weak::clone(session);
    canvas.set_on_annotation_started(move |active| {
        let Some(session) = weak.upgrade() else { return };
        for overlay in &session.overlays {
            if !ptr::eq(&*overlay.canvas, active) {
                overlay.canvas.set_interactive(false);
            }
        }
        if let Some(window) = active.window().filter(|window| !window.isKeyWindow()) {
            window.makeKeyAndOrderFront(None);
        }
    });

    let weak = Weak::clone(session);
    canvas.set_on_selection_reset(move |_| {
        let Some(session) = weak.upgrade() else { return };
        for overlay in &session.overlays {
            overlay.canvas.set_interactive(true);
        }
    });

    let weak = Weak::clone(session);
    canvas.set_on_color_picked(move |color| {
        if let Some(session) = weak.upgrade() {
            session.finish(Outcome::Color(color));
        }
    });

    let weak = Weak::clone(session);
    let screen = display.screen.clone();
    canvas.set_on_action(move |canvas, action| {
        let Some(session) = weak.upgrade() else { return };
        let image = if matches!(action, AnnotatorAction::Cancel) { None } else { canvas.render_output() };
        session.finish(match image {
            Some(image) => Outcome::Annotated {
                image,
                scale: canvas.pixel_scale(),
                screen_rect: to_global(canvas.selection(), &screen),
                action,
            },
            None => Outcome::Cancelled,
        });
    });

    let weak = Weak::clone(session);
    canvas.set_on_area_selected(move |_, rect, window_id| {
        if let Some(session) = weak.upgrade() {
            session.finish(Outcome::Area { display: display.clone(), rect, window_id });
        }
    });
}

struct Session {
    overlays: Vec<Overlay>,
    /// Taken when the session ends.
    completion: Cell<Option<Box<dyn FnOnce(Outcome)>>>,
}

impl Session {
    fn show(&self) {
        let mouse = NSEvent::mouseLocation();
        let mut under_mouse = None;
        for overlay in &self.overlays {
            let frame = overlay.window.frame();
            if NSMouseInRect(mouse, frame, false) {
                let location = CGPoint::new(mouse.x - frame.min_x(), frame.max_y() - mouse.y);
                overlay.canvas.set_initial_mouse(Some(location));
                under_mouse = Some(overlay);
            }
        }
        for overlay in &self.overlays {
            overlay.window.orderFrontRegardless();
        }
        activate_app();
        if let Some(key) = under_mouse.or(self.overlays.first()) {
            key.window.makeKeyAndOrderFront(None);
            key.window.makeFirstResponder(Some(&key.canvas));
        }
        NSCursor::crosshairCursor().set();
    }

    /// Takes the overlay off the screen and reports `outcome`. Does nothing when the session already ended.
    fn finish(&self, outcome: Outcome) {
        let ended = CURRENT.with_borrow_mut(|current| current.take_if(|session| ptr::eq(Rc::as_ptr(session), self)));
        let Some(session) = ended else { return };
        for overlay in &session.overlays {
            overlay.window.orderOut(None);
            overlay.window.setContentView(None);
        }
        NSCursor::arrowCursor().set();
        if let Some(completion) = session.completion.take() {
            completion(outcome);
        }
        // A canvas usually gets here from its own event handler, so it and its window have to outlive this call. Queued
        // after the completion, because that one may run a modal loop, which can drain the main queue.
        task::spawn(async move { drop(session) });
    }
}
