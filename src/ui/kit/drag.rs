//! A view whose content can be dragged to other apps.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send};
use objc2_app_kit::{
    NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession, NSDraggingSource, NSEvent, NSImage, NSMenu,
    NSPasteboardWriting, NSView,
};
use objc2_foundation::{NSArray, NSObjectProtocol, NSPoint};

use super::Action;
use super::controls::{Insets, fill, is_in_button, keep_for_event, track_hover};
use crate::platform::CGPoint;
use crate::platform::geometry::PointExt;

/// What a drag puts on the pasteboard; `None` starts no drag.
pub type DragWriter = Rc<dyn Fn() -> Option<Retained<ProtocolObject<dyn NSPasteboardWriting>>>>;

/// How far the pointer moves before a press becomes a drag.
const DRAG_THRESHOLD: f64 = 4.0;

pub struct DragViewIvars {
    writer: DragWriter,
    click: Option<Action>,
    double_click: Option<Action>,
    menu: Option<Rc<dyn Fn() -> Retained<NSMenu>>>,
    on_hover: RefCell<Option<Rc<dyn Fn(bool)>>>,
    /// Where the button went down, until the press turns into a drag or ends.
    pressed_at: Cell<Option<CGPoint>>,
}

define_class!(
    // SAFETY: NSView has no subclassing requirements beyond those met here; DragView does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DragViewIvars]
    pub struct DragView;

    impl DragView {
        // Images and labels would swallow the press, so only buttons get their own.
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            // SAFETY: calls the overridden method with its own signature.
            let hit: Option<Retained<NSView>> = unsafe { msg_send![super(self), hitTest: point] };
            hit.map(|hit| if is_in_button(&hit, self) { hit } else { self.retain().into_super() })
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            false
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            self.ivars().pressed_at.set(Some(event.locationInWindow()));
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            let ivars = self.ivars();
            let Some(start) = ivars.pressed_at.get() else { return };
            if event.locationInWindow().distance(start) >= DRAG_THRESHOLD {
                ivars.pressed_at.set(None);
                self.start_drag(event);
            }
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let ivars = self.ivars();
            if ivars.pressed_at.take().is_none() {
                return;
            }
            let action = match event.clickCount() {
                1 => ivars.click.clone(),
                2 => ivars.double_click.clone(),
                _ => None,
            };
            if let Some(action) = action {
                keep_for_event(self);
                action();
            }
        }

        #[unsafe(method_id(menuForEvent:))]
        fn menu_for_event(&self, _event: &NSEvent) -> Option<Retained<NSMenu>> {
            self.ivars().menu.as_ref().map(|menu| menu())
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.report_hover(true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.report_hover(false);
        }
    }

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for DragView {}

    // SAFETY: the method has the signature the protocol declares.
    unsafe impl NSDraggingSource for DragView {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn source_operation_mask(&self, _session: &NSDraggingSession, _context: NSDraggingContext) -> NSDragOperation {
            NSDragOperation::Copy
        }
    }
);

impl DragView {
    /// Wraps `content`, which keeps its size. Clicks on buttons inside it still reach them.
    pub fn new(
        mtm: MainThreadMarker,
        content: &NSView,
        writer: DragWriter,
        click: Option<Action>,
        double_click: Option<Action>,
        menu: Option<Rc<dyn Fn() -> Retained<NSMenu>>>,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DragViewIvars {
            writer,
            click,
            double_click,
            menu,
            on_hover: RefCell::new(None),
            pressed_at: Cell::new(None),
        });
        // SAFETY: `init` is NSView's initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.setTranslatesAutoresizingMaskIntoConstraints(false);
        fill(&this, content, Insets::default());
        track_hover(&this);
        this
    }

    /// Called with true when the pointer enters the view and false when it leaves.
    pub fn set_on_hover(&self, f: impl Fn(bool) + 'static) {
        self.ivars().on_hover.replace(Some(Rc::new(f)));
    }

    fn report_hover(&self, inside: bool) {
        let handler = self.ivars().on_hover.borrow().clone();
        if let Some(handler) = handler {
            handler(inside);
        }
    }

    fn start_drag(&self, event: &NSEvent) {
        let Some(snapshot) = self.snapshot() else { return };
        let Some(writer) = (self.ivars().writer)() else { return };
        let item = NSDraggingItem::initWithPasteboardWriter(self.mtm().alloc(), &writer);
        // SAFETY: an NSImage is one of the documented kinds of contents.
        unsafe { item.setDraggingFrame_contents(self.bounds(), Some(&snapshot)) };
        self.beginDraggingSessionWithItems_event_source(
            &NSArray::from_retained_slice(&[item]),
            event,
            ProtocolObject::from_ref(self),
        );
    }

    fn snapshot(&self) -> Option<Retained<NSImage>> {
        let bounds = self.bounds();
        let bitmap = self.bitmapImageRepForCachingDisplayInRect(bounds)?;
        self.cacheDisplayInRect_toBitmapImageRep(bounds, &bitmap);
        let image = NSImage::initWithSize(self.mtm().alloc(), bounds.size);
        image.addRepresentation(&bitmap);
        Some(image)
    }
}
