//! Region selection and in-place annotation over a frozen screen image.
// Key codes keep the names of Carbon's headers.
#![allow(non_upper_case_globals)]

use std::cell::{Cell, OnceCell, RefCell};
use std::ptr;
use std::rc::Rc;

use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel};
use objc2_app_kit::{
    NSColor, NSControl, NSControlTextEditingDelegate, NSCursor, NSCursorFrameResizeDirections,
    NSCursorFrameResizePosition, NSEvent, NSEventModifierFlags, NSFocusRingType, NSFont, NSFontAttributeName,
    NSFontWeight, NSFontWeightMedium, NSFontWeightSemibold, NSForegroundColorAttributeName, NSGraphicsContext,
    NSResponder, NSStringDrawing, NSTextField, NSTextFieldDelegate, NSTextView, NSTrackingArea, NSTrackingAreaOptions,
    NSView, NSViewLayerContentsRedrawPolicy, NSWindow,
};
use objc2_core_foundation::{CFRetained, CFType};
use objc2_core_graphics::{
    CGBitmapContextCreateImage, CGContext, CGImage, CGInterpolationQuality, CGPath, CGWarpMouseCursorPosition,
};
use objc2_foundation::{NSDictionary, NSNotification, NSObjectProtocol, NSRange, NSRect, NSString, ns_string};
use objc2_quartz_core::kCAGravityResize;

use super::annotation::{
    Annotation, AnnotationTool, AnnotatorAction, CursorSnapshot, Handle, RectHandle, TextAttributes,
};
use super::annotator::Annotator;
use super::{effects, render, toolbar};
use crate::core::prefs::Preferences;
use crate::platform::carbon::{
    kVK_ANSI_KeypadEnter, kVK_Delete, kVK_DownArrow, kVK_Escape, kVK_ForwardDelete, kVK_LeftArrow, kVK_Return,
    kVK_RightArrow, kVK_Space, kVK_UpArrow,
};
use crate::platform::geometry::{PointExt, RectExt, Vector, primary_height, rect};
use crate::platform::graphics::{Color, bitmap_context, draw_flipped, pixel_color, with_ns_context};
use crate::platform::observe::Subscription;
use crate::platform::{CGPoint, CGRect, CGSize, Image, task};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Purpose {
    Region,
    Window,
    ColorPicker,
    RecordRegion,
    OcrRegion,
    Editor,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct WindowTarget {
    pub id: u32,
    pub rect: CGRect,
}

define_class!(
    // SAFETY: NSView has no subclassing requirements beyond those met here; FrozenImageView does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    struct FrozenImageView;

    impl FrozenImageView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

/// A view that shows a frozen screen image through its layer (GPU-composited, never redrawn).
pub fn frozen_image_view(mtm: MainThreadMarker, frame: CGRect, image: &CGImage) -> Retained<NSView> {
    let this = FrozenImageView::alloc(mtm).set_ivars(());
    // SAFETY: `initWithFrame:` is NSView's designated initializer.
    let this: Retained<FrozenImageView> = unsafe { msg_send![super(this), initWithFrame: frame] };
    this.setWantsLayer(true);
    if let Some(layer) = this.layer() {
        let contents: &CFType = image;
        // SAFETY: a layer takes a CGImage as its contents, and the gravity is an immutable constant.
        unsafe {
            layer.setContents(Some(contents.as_ref()));
            layer.setContentsGravity(kCAGravityResize);
        }
    }
    this.into_super()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Selecting,
    Annotating,
}

#[derive(Clone)]
enum Drag {
    None,
    NewSelection(CGPoint),
    MoveSelection(CGPoint, CGRect),
    Resize(RectHandle, CGRect),
    Draw,
    MoveAnnotation(uuid::Uuid, CGPoint),
    /// The annotation as it was on mouse down, the handle that was grabbed, and where.
    Reshape(Rc<Annotation>, Handle, CGPoint),
}

type AreaHandler = dyn Fn(&CanvasView, CGRect, Option<u32>);
type CanvasHandler = dyn Fn(&CanvasView);
type ColorHandler = dyn Fn(Color);
type ActionHandler = dyn Fn(&CanvasView, AnnotatorAction);

pub struct CanvasIvars {
    image: Image,
    pixel_scale: f64,
    purpose: Purpose,
    annotator: Rc<Annotator>,
    annotator_changes: OnceCell<Subscription>,
    window_targets: RefCell<Vec<WindowTarget>>,
    screen_outline: RefCell<Option<CFRetained<CGPath>>>,
    captured_cursor: RefCell<Option<Rc<CursorSnapshot>>>,
    cursor_location: Cell<Option<CGPoint>>,
    phase: Cell<Phase>,
    selection: Cell<CGRect>,
    interactive: Cell<bool>,
    mouse: Cell<Option<CGPoint>>,
    hover_target: Cell<Option<WindowTarget>>,
    drag: RefCell<Drag>,
    did_drag: Cell<bool>,
    /// The shape that is being drawn.
    draft: RefCell<Option<Annotation>>,
    text_field: RefCell<Option<Retained<NSTextField>>>,
    text_anchor: Cell<CGPoint>,
    toolbar: RefCell<Option<Retained<NSView>>>,
    on_area_selected: RefCell<Option<Rc<AreaHandler>>>,
    on_annotation_started: RefCell<Option<Rc<CanvasHandler>>>,
    on_selection_reset: RefCell<Option<Rc<CanvasHandler>>>,
    on_color_picked: RefCell<Option<Rc<ColorHandler>>>,
    on_action: RefCell<Option<Rc<ActionHandler>>>,
}

define_class!(
    // SAFETY: NSView has no subclassing requirements beyond those met here; CanvasView does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = CanvasIvars]
    pub struct CanvasView;

    // The handlers that can end in a callback hold on to the canvas, because the callback may close its window.
    impl CanvasView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            self.pointer_moved(event);
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, event: &NSEvent) {
            self.pointer_moved(event);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.ivars().mouse.set(None);
            self.ivars().hover_target.set(None);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(cursorUpdate:))]
        fn cursor_update(&self, _event: &NSEvent) {
            self.update_cursor();
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            self.retain().press(event);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            self.drag_to(event);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {
            self.retain().release_mouse();
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, _event: &NSEvent) {
            self.retain().right_press();
        }

        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, event: &NSEvent) -> bool {
            let this = self.retain();
            let has_focus = this.ivars().text_field.borrow().is_none()
                && this.window().is_some_and(|window| this.is_first_responder(&window));
            // SAFETY: calls the overridden method with its own signature.
            (has_focus && this.handle_command_key(event))
                || unsafe { msg_send![super(self), performKeyEquivalent: event] }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            self.retain().handle_key(event);
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            if let Some(context) = NSGraphicsContext::currentContext() {
                self.draw(&context.CGContext());
            }
        }
    }

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for CanvasView {}

    // SAFETY: the methods have the signatures the protocol declares.
    unsafe impl NSControlTextEditingDelegate for CanvasView {
        #[unsafe(method(controlTextDidChange:))]
        fn control_text_did_change(&self, _notification: &NSNotification) {
            self.resize_text_field();
        }

        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn control_do_command(&self, _control: &NSControl, _text_view: &NSTextView, command: Sel) -> bool {
            let cancels = command == sel!(cancelOperation:);
            if cancels && let Some(field) = self.text_field() {
                field.setStringValue(ns_string!(""));
            }
            let ends = cancels || command == sel!(insertNewline:);
            if ends {
                self.commit_text();
            }
            ends
        }
    }

    // SAFETY: every method of the protocol is optional.
    unsafe impl NSTextFieldDelegate for CanvasView {}
);

impl CanvasView {
    pub fn new(mtm: MainThreadMarker, frame: CGRect, image: Image, purpose: Purpose) -> Retained<Self> {
        let is_editor = purpose == Purpose::Editor;
        let annotator = Annotator::new();
        let this = Self::alloc(mtm).set_ivars(CanvasIvars {
            pixel_scale: CGImage::width(Some(&image)) as f64 / frame.width(),
            image,
            purpose,
            annotator: annotator.clone(),
            annotator_changes: OnceCell::new(),
            window_targets: RefCell::default(),
            screen_outline: RefCell::new(None),
            captured_cursor: RefCell::new(None),
            cursor_location: Cell::new(None),
            phase: Cell::new(if is_editor { Phase::Annotating } else { Phase::Selecting }),
            selection: Cell::new(if is_editor { rect(0.0, 0.0, frame.width(), frame.height()) } else { CGRect::ZERO }),
            interactive: Cell::new(true),
            mouse: Cell::new(None),
            hover_target: Cell::new(None),
            drag: RefCell::new(Drag::None),
            did_drag: Cell::new(false),
            draft: RefCell::new(None),
            text_field: RefCell::new(None),
            text_anchor: Cell::new(CGPoint::ZERO),
            toolbar: RefCell::new(None),
            on_area_selected: RefCell::new(None),
            on_annotation_started: RefCell::new(None),
            on_selection_reset: RefCell::new(None),
            on_color_picked: RefCell::new(None),
            on_action: RefCell::new(None),
        });
        // SAFETY: `initWithFrame:` is NSView's designated initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        this.setWantsLayer(true);
        this.setLayerContentsRedrawPolicy(NSViewLayerContentsRedrawPolicy::OnSetNeedsDisplay);
        let options = NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::ActiveAlways
            | NSTrackingAreaOptions::InVisibleRect
            | NSTrackingAreaOptions::CursorUpdate;
        // SAFETY: the owner is the view that holds the area, and there is no user info.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(mtm.alloc(), CGRect::ZERO, options, Some(&this), None)
        };
        this.addTrackingArea(&area);

        let canvas = Weak::from_retained(&this);
        let on_action = canvas.clone();
        annotator.action_handler.replace(Some(Rc::new(move |action: AnnotatorAction| {
            if let Some(canvas) = on_action.load() {
                canvas.trigger(action);
            }
        })));
        let on_refresh = canvas.clone();
        annotator.effect_refresher.replace(Some(Rc::new(move |annotation: &mut Annotation| {
            if let Some(canvas) = on_refresh.load() {
                canvas.refresh_effect(annotation);
            }
        })));
        let changes = annotator.changed.subscribe(move || {
            if let Some(canvas) = canvas.load() {
                canvas.annotator_changed();
            }
        });
        this.ivars().annotator_changes.get_or_init(|| changes);
        this
    }

    pub fn annotator(&self) -> Rc<Annotator> {
        self.ivars().annotator.clone()
    }

    pub fn selection(&self) -> CGRect {
        self.ivars().selection.get()
    }

    pub fn pixel_scale(&self) -> f64 {
        self.ivars().pixel_scale
    }

    pub fn set_window_targets(&self, targets: Vec<WindowTarget>) {
        self.ivars().window_targets.replace(targets);
    }

    /// Outline of the part of the display that shows pixels, in view coordinates, when it isn't the whole view.
    pub fn set_screen_outline(&self, outline: Option<CFRetained<CGPath>>) {
        self.ivars().screen_outline.replace(outline);
    }

    /// The pointer captured with the frozen image, and its hot spot on this display (if it was here).
    pub fn set_captured_cursor(&self, cursor: Option<Rc<CursorSnapshot>>, location: Option<CGPoint>) {
        self.ivars().captured_cursor.replace(cursor);
        self.ivars().cursor_location.set(location);
    }

    /// False on secondary displays once the selection has been made on another one.
    pub fn set_interactive(&self, interactive: bool) {
        self.ivars().interactive.set(interactive);
        self.setNeedsDisplay(true);
    }

    pub fn set_initial_mouse(&self, p: Option<CGPoint>) {
        self.ivars().mouse.set(p);
        self.update_hover();
        self.setNeedsDisplay(true);
    }

    pub fn set_on_area_selected(&self, f: impl Fn(&CanvasView, CGRect, Option<u32>) + 'static) {
        self.ivars().on_area_selected.replace(Some(Rc::new(f)));
    }

    pub fn set_on_annotation_started(&self, f: impl Fn(&CanvasView) + 'static) {
        self.ivars().on_annotation_started.replace(Some(Rc::new(f)));
    }

    pub fn set_on_selection_reset(&self, f: impl Fn(&CanvasView) + 'static) {
        self.ivars().on_selection_reset.replace(Some(Rc::new(f)));
    }

    pub fn set_on_color_picked(&self, f: impl Fn(Color) + 'static) {
        self.ivars().on_color_picked.replace(Some(Rc::new(f)));
    }

    pub fn set_on_action(&self, f: impl Fn(&CanvasView, AnnotatorAction) + 'static) {
        self.ivars().on_action.replace(Some(Rc::new(f)));
    }

    /// Flattens the selected area and its annotations into an image at full pixel resolution.
    pub fn render_output(&self) -> Option<Image> {
        self.commit_text();
        let image = Some(&*self.ivars().image);
        let s = self.pixel_scale();
        let selection = self.selection();
        let pixels = rect(selection.min_x() * s, selection.min_y() * s, selection.width() * s, selection.height() * s)
            .integral()
            .intersection(self.image_bounds());
        if pixels.width() < 1.0 || pixels.height() < 1.0 {
            return None;
        }
        let crop = CGImage::with_image_in_rect(image, pixels)?;
        let ctx = bitmap_context(pixels.width() as usize, pixels.height() as usize)?;
        let c = Some(&*ctx);
        CGContext::set_interpolation_quality(c, CGInterpolationQuality::High);
        CGContext::draw_image(c, rect(0.0, 0.0, pixels.width(), pixels.height()), Some(&crop));
        let annotations = self.ivars().annotator.annotations();
        if !annotations.is_empty() {
            // Switch to the canvas' top-left point space.
            CGContext::translate_ctm(c, 0.0, pixels.height());
            CGContext::scale_ctm(c, 1.0, -1.0);
            CGContext::scale_ctm(c, s, s);
            CGContext::translate_ctm(c, -pixels.min_x() / s, -pixels.min_y() / s);
            let area = rect(pixels.min_x() / s, pixels.min_y() / s, pixels.width() / s, pixels.height() / s);
            with_ns_context(&ctx, true, || render::draw(&annotations, &ctx, area));
        }
        CGBitmapContextCreateImage(c)
    }

    /// The extent of the image in pixels.
    fn image_bounds(&self) -> CGRect {
        let image = Some(&*self.ivars().image);
        rect(0.0, 0.0, CGImage::width(image) as f64, CGImage::height(image) as f64)
    }

    fn color_at(&self, p: CGPoint) -> Color {
        let s = self.pixel_scale();
        pixel_color(&self.ivars().image, (p.x * s).floor() as i64, (p.y * s).floor() as i64)
    }

    fn refresh_effect(&self, a: &mut Annotation) {
        a.effect_image = effects::render(a.tool, a.rect(), a.size, &self.ivars().image, self.pixel_scale());
    }

    fn annotator_changed(&self) {
        // Out of its window the canvas is done, and the pointer is no longer its business.
        let Some(window) = self.window() else { return };
        self.setNeedsDisplay(true);
        self.update_cursor();
        self.style_text_field();
        if self.text_field().is_none() && !self.is_first_responder(&window) {
            window.makeFirstResponder(Some(self));
        }
    }

    fn is_first_responder(&self, window: &NSWindow) -> bool {
        let this: &NSResponder = self;
        window.firstResponder().is_some_and(|responder| *responder == *this)
    }

    fn trigger(&self, action: AnnotatorAction) {
        self.commit_text();
        let handler = self.ivars().on_action.borrow().clone();
        if let Some(handler) = handler {
            handler(self, action);
        }
    }

    fn pick_color(&self, p: CGPoint) {
        let handler = self.ivars().on_color_picked.borrow().clone();
        if let Some(handler) = handler {
            handler(self.color_at(p));
        }
    }
}

/// Mouse.
impl CanvasView {
    fn location(&self, event: &NSEvent) -> CGPoint {
        let p = self.convertPoint_fromView(event.locationInWindow(), None);
        let bounds = self.bounds();
        CGPoint { x: p.x.max(0.0).min(bounds.width()), y: p.y.max(0.0).min(bounds.height()) }
    }

    fn pointer_moved(&self, event: &NSEvent) {
        self.ivars().mouse.set(Some(self.location(event)));
        self.update_hover();
        self.update_cursor();
        self.setNeedsDisplay(true);
    }

    fn update_hover(&self) {
        let ivars = self.ivars();
        let target = match ivars.mouse.get() {
            Some(m)
                if ivars.phase.get() == Phase::Selecting
                    && ivars.purpose != Purpose::ColorPicker
                    && ivars.interactive.get() =>
            {
                ivars.window_targets.borrow().iter().find(|target| target.rect.contains(m)).copied()
            }
            _ => None,
        };
        ivars.hover_target.set(target);
    }

    fn set_drag(&self, drag: Drag) {
        self.ivars().drag.replace(drag);
    }

    fn press(&self, event: &NSEvent) {
        let ivars = self.ivars();
        if !ivars.interactive.get() {
            return;
        }
        let p = self.location(event);
        ivars.mouse.set(Some(p));
        ivars.did_drag.set(false);
        if self.text_field().is_some() {
            self.commit_text();
            return;
        }
        match ivars.phase.get() {
            Phase::Selecting => {
                if ivars.purpose == Purpose::ColorPicker {
                    self.pick_color(p);
                    return;
                }
                self.set_drag(Drag::NewSelection(p));
            }
            Phase::Annotating => {
                if !self.press_annotating(p, event.clickCount()) {
                    return;
                }
            }
        }
        self.setNeedsDisplay(true);
    }

    /// Whether the canvas has to be redrawn right away.
    fn press_annotating(&self, p: CGPoint, click_count: isize) -> bool {
        let ivars = self.ivars();
        let annotator = &ivars.annotator;
        let items = annotator.annotations();
        if let Some((a, handle)) = self.annotation_handle_at(&items, p) {
            self.set_drag(Drag::Reshape(Rc::new(a.clone()), handle, p));
            return false;
        }
        let selection = self.selection();
        if let Some(handle) = self.selection_handle_at(p) {
            self.set_drag(Drag::Resize(handle, selection));
            return false;
        }
        let (tool, color, size) = (annotator.tool(), annotator.color(), annotator.size());
        match tool {
            AnnotationTool::Select => {
                if let Some(a) = annotator.hit(p) {
                    annotator.set_selected(Some(a.id));
                    if click_count == 2 && a.tool == AnnotationTool::Text {
                        self.edit_text(&a);
                        return false;
                    }
                    self.set_drag(Drag::MoveAnnotation(a.id, p));
                } else {
                    annotator.set_selected(None);
                    if ivars.purpose != Purpose::Editor && selection.contains(p) {
                        if click_count == 2 {
                            self.trigger(AnnotatorAction::Done);
                            return false;
                        }
                        self.set_drag(Drag::MoveSelection(p, selection));
                    }
                }
            }
            AnnotationTool::Text => match annotator.hit(p) {
                Some(a) if a.tool == AnnotationTool::Text => self.edit_text(&a),
                _ => self.begin_text(p, ""),
            },
            AnnotationTool::Counter => {
                let number = annotator.next_counter_number();
                annotator.add(Annotation { number, ..Annotation::new(tool, p, p, color, size) });
            }
            AnnotationTool::Cursor => {
                let hit = items.iter().rev().find(|a| a.tool == AnnotationTool::Cursor && a.hit_test(p));
                if let Some(a) = hit {
                    annotator.set_selected(Some(a.id));
                    self.set_drag(Drag::MoveAnnotation(a.id, p));
                } else {
                    let captured = ivars.captured_cursor.borrow().clone();
                    let pointer = captured
                        .or_else(|| CursorSnapshot::new(&NSCursor::arrowCursor(), self.pixel_scale()).map(Rc::new));
                    if pointer.is_some() {
                        let a = Annotation { cursor: pointer, ..Annotation::new(tool, p, p, color, size) };
                        let id = a.id;
                        annotator.add(a);
                        annotator.set_selected(Some(id)); // so ⌫ removes it right away
                    }
                }
            }
            _ => {
                // The smart eraser paints with the screenshot's color under the first click (ShareX behavior).
                let ink = if tool.samples_color() { self.color_at(p) } else { color };
                ivars.draft.replace(Some(Annotation {
                    points: vec![p],
                    filled: annotator.filled() && tool.uses_fill(),
                    ..Annotation::new(tool, p, p, ink, size)
                }));
                self.set_drag(Drag::Draw);
            }
        }
        true
    }

    fn drag_to(&self, event: &NSEvent) {
        let ivars = self.ivars();
        if !ivars.interactive.get() {
            return;
        }
        let p = self.location(event);
        let shift = event.modifierFlags().contains(NSEventModifierFlags::Shift);
        ivars.mouse.set(Some(p));
        let annotator = &ivars.annotator;
        let drag = ivars.drag.borrow().clone();
        match drag {
            Drag::None => return,
            Drag::NewSelection(origin) => {
                if origin.distance(p) > 3.0 {
                    ivars.did_drag.set(true);
                }
                if ivars.did_drag.get() {
                    ivars.selection.set(self.snapped(CGRect::from_corners(origin, p)));
                }
            }
            Drag::MoveSelection(origin, original) => {
                ivars.did_drag.set(true);
                let bounds = self.bounds();
                let mut r = original.offset(p.x - origin.x, p.y - origin.y);
                r.origin.x = r.origin.x.max(0.0).min(bounds.width() - r.width());
                r.origin.y = r.origin.y.max(0.0).min(bounds.height() - r.height());
                ivars.selection.set(self.snapped(r));
            }
            Drag::Resize(handle, original) => ivars.selection.set(self.snapped(resized(original, handle, p))),
            Drag::Draw => {
                let mut draft = ivars.draft.borrow_mut();
                let Some(d) = draft.as_mut() else { return };
                if d.tool.is_freehand() {
                    if d.points.last().is_some_and(|last| last.distance(p) >= 1.0) {
                        d.points.push(p);
                    }
                } else {
                    d.end = if shift { Annotation::constrained(d.start, p, d.tool) } else { p };
                }
            }
            Drag::MoveAnnotation(id, last) => {
                if !ivars.did_drag.replace(true) {
                    annotator.checkpoint();
                }
                annotator.mutate(id, |a| a.offset(Vector::new(p.x - last.x, p.y - last.y)));
                self.set_drag(Drag::MoveAnnotation(id, p));
            }
            Drag::Reshape(original, handle, origin) => {
                if !ivars.did_drag.replace(true) {
                    annotator.checkpoint();
                }
                annotator.mutate(original.id, |a| {
                    *a = original.dragging(handle, Vector::new(p.x - origin.x, p.y - origin.y), shift);
                    // A stale pixelate/blur image would be stretched: show the placeholder until the mouse is
                    // released, as while drawing.
                    a.effect_image = None;
                });
            }
        }
        self.layout_toolbar();
        self.setNeedsDisplay(true);
    }

    fn release_mouse(&self) {
        let ivars = self.ivars();
        if !ivars.interactive.get() {
            return;
        }
        let drag = ivars.drag.borrow().clone();
        match drag {
            Drag::NewSelection(_) => {
                let selection = self.selection();
                if ivars.did_drag.get() && selection.width() >= 4.0 && selection.height() >= 4.0 {
                    self.finish_selection(selection, None);
                } else if let Some(target) = ivars.hover_target.get() {
                    self.finish_selection(self.snapped(target.rect.intersection(self.bounds())), Some(target.id));
                } else if ivars.purpose != Purpose::Window {
                    self.finish_selection(self.bounds(), None);
                } else {
                    ivars.selection.set(CGRect::ZERO);
                }
            }
            Drag::Draw => {
                if let Some(mut d) = ivars.draft.take().filter(Annotation::is_meaningful) {
                    let tool = d.tool;
                    if tool.is_effect() {
                        self.refresh_effect(&mut d);
                    }
                    ivars.annotator.add(d);
                    if tool.edits_image()
                        || matches!(
                            tool,
                            AnnotationTool::Spotlight | AnnotationTool::Rectangle | AnnotationTool::Ellipse
                        )
                    {
                        NSCursor::crosshairCursor().set();
                    }
                }
            }
            Drag::MoveAnnotation(id, _) => self.refresh_dragged_effect(id),
            Drag::Reshape(original, ..) => self.refresh_dragged_effect(original.id),
            Drag::None | Drag::MoveSelection(..) | Drag::Resize(..) => {}
        }
        self.set_drag(Drag::None);
        self.layout_toolbar();
        self.update_cursor();
        self.setNeedsDisplay(true);
    }

    fn refresh_dragged_effect(&self, id: uuid::Uuid) {
        if self.ivars().did_drag.get() {
            self.ivars().annotator.mutate(id, |a| {
                if a.tool.is_effect() {
                    self.refresh_effect(a);
                }
            });
        }
    }

    fn right_press(&self) {
        let ivars = self.ivars();
        if !ivars.interactive.get() {
            return;
        }
        match ivars.phase.get() {
            Phase::Selecting => {
                let is_selecting = matches!(*ivars.drag.borrow(), Drag::NewSelection(_));
                if is_selecting {
                    self.set_drag(Drag::None);
                    ivars.selection.set(CGRect::ZERO);
                    self.setNeedsDisplay(true);
                } else {
                    self.trigger(AnnotatorAction::Cancel);
                }
            }
            Phase::Annotating => {
                // Like ShareX: right-click drops the region so a new one can be drawn. Only the pointer may be lost.
                let annotator = &ivars.annotator;
                if ivars.purpose != Purpose::Region
                    || annotator.annotations().iter().any(|a| a.tool != AnnotationTool::Cursor)
                {
                    return;
                }
                annotator.reset();
                ivars.phase.set(Phase::Selecting);
                ivars.selection.set(CGRect::ZERO);
                let toolbar = ivars.toolbar.take();
                if let Some(toolbar) = toolbar {
                    toolbar.removeFromSuperview();
                }
                self.update_hover();
                let handler = ivars.on_selection_reset.borrow().clone();
                if let Some(handler) = handler {
                    handler(self);
                }
                self.setNeedsDisplay(true);
            }
        }
    }

    fn finish_selection(&self, r: CGRect, window_id: Option<u32>) {
        let ivars = self.ivars();
        ivars.selection.set(r);
        ivars.hover_target.set(None);
        if ivars.purpose != Purpose::Region {
            let handler = ivars.on_area_selected.borrow().clone();
            if let Some(handler) = handler {
                handler(self, r, window_id);
            }
            return;
        }
        ivars.phase.set(Phase::Annotating);
        let captured = ivars.captured_cursor.borrow().clone();
        if Preferences::shared().get().show_cursor
            && let (Some(cursor), Some(p)) = (captured, ivars.cursor_location.get())
            && cursor.frame_at(p).intersects(r)
        {
            let annotator = &ivars.annotator;
            annotator.seed(Annotation {
                cursor: Some(cursor),
                ..Annotation::new(AnnotationTool::Cursor, p, p, annotator.color(), annotator.size())
            });
        }
        self.show_toolbar();
        let handler = ivars.on_annotation_started.borrow().clone();
        if let Some(handler) = handler {
            handler(self);
        }
        if let Some(window) = self.window() {
            window.makeFirstResponder(Some(self));
        }
        self.update_cursor();
        self.setNeedsDisplay(true);
    }
}

/// Keyboard.
impl CanvasView {
    /// Runs the ⌘ shortcut of `event`, if it is one.
    fn handle_command_key(&self, event: &NSEvent) -> bool {
        let flags = event.modifierFlags();
        if !flags.contains(NSEventModifierFlags::Command) {
            return false;
        }
        let annotator = &self.ivars().annotator;
        let is_annotating = self.ivars().phase.get() == Phase::Annotating;
        match key_text(event).as_str() {
            "z" if is_annotating => {
                if flags.contains(NSEventModifierFlags::Shift) {
                    annotator.redo();
                } else {
                    annotator.undo();
                }
            }
            "c" if is_annotating => self.trigger(AnnotatorAction::Copy),
            "s" if is_annotating => self.trigger(AnnotatorAction::SaveAs),
            "w" | "." => self.trigger(AnnotatorAction::Cancel),
            _ => return false,
        }
        true
    }

    fn handle_key(&self, event: &NSEvent) {
        let ivars = self.ivars();
        let annotator = &ivars.annotator;
        let flags = event.modifierFlags();
        if flags.contains(NSEventModifierFlags::Command) {
            if !self.handle_command_key(event) {
                // SAFETY: calls the overridden method with its own signature.
                let _: () = unsafe { msg_send![super(self), keyDown: event] };
            }
            return;
        }
        let is_annotating = ivars.phase.get() == Phase::Annotating;
        match u32::from(event.keyCode()) {
            kVK_Escape => {
                if is_annotating && annotator.selected_id().is_some() {
                    annotator.set_selected(None);
                } else {
                    self.trigger(AnnotatorAction::Cancel);
                }
                return;
            }
            kVK_Return | kVK_ANSI_KeypadEnter => {
                if is_annotating {
                    self.trigger(AnnotatorAction::Done);
                }
                return;
            }
            kVK_Delete | kVK_ForwardDelete => {
                annotator.delete_selected();
                return;
            }
            kVK_Space => {
                if !is_annotating && ivars.purpose != Purpose::ColorPicker && ivars.interactive.get() {
                    self.finish_selection(self.bounds(), None);
                }
                return;
            }
            kVK_LeftArrow | kVK_RightArrow | kVK_UpArrow | kVK_DownArrow => {
                self.nudge(event);
                return;
            }
            _ => {}
        }
        if flags.intersects(NSEventModifierFlags::Option | NSEventModifierFlags::Control) {
            return;
        }
        let key = key_text(event);
        if is_annotating {
            if key == "f" {
                if annotator.fill_target().uses_fill() {
                    annotator.set_filled(!annotator.filled());
                }
                return;
            }
            let first = key.chars().next();
            if let Some(tool) = AnnotationTool::ALL.into_iter().find(|tool| Some(tool.key()) == first) {
                annotator.set_tool(tool);
                return;
            }
        }
        if ivars.purpose == Purpose::ColorPicker
            && key == "c"
            && let Some(m) = ivars.mouse.get()
        {
            self.pick_color(m);
        }
    }

    fn nudge(&self, event: &NSEvent) {
        let ivars = self.ivars();
        let step = if event.modifierFlags().contains(NSEventModifierFlags::Shift) { 10.0 } else { 1.0 };
        let by = match u32::from(event.keyCode()) {
            kVK_LeftArrow => Vector::new(-step, 0.0),
            kVK_RightArrow => Vector::new(step, 0.0),
            kVK_UpArrow => Vector::new(0.0, -step),
            _ => Vector::new(0.0, step),
        };
        if ivars.phase.get() == Phase::Annotating {
            let annotator = &ivars.annotator;
            if let Some(id) = annotator.selected_id() {
                annotator.checkpoint();
                annotator.mutate(id, |a| {
                    a.offset(by);
                    if a.tool.is_effect() {
                        self.refresh_effect(a);
                    }
                });
            }
        } else if let Some(screen) = self.window().and_then(|window| window.screen()) {
            // Move the pointer for pixel-precise selection.
            let current = NSEvent::mouseLocation();
            let target = CGPoint { x: current.x + by.dx, y: current.y - by.dy };
            CGWarpMouseCursorPosition(CGPoint { x: target.x, y: primary_height() - target.y });
            let frame = screen.frame();
            ivars.mouse.set(Some(CGPoint { x: target.x - frame.min_x(), y: frame.max_y() - target.y }));
            self.update_hover();
            self.setNeedsDisplay(true);
        }
    }
}

/// Text.
impl CanvasView {
    fn text_field(&self) -> Option<Retained<NSTextField>> {
        self.ivars().text_field.borrow().clone()
    }

    fn begin_text(&self, p: CGPoint, text: &str) {
        let text = NSString::from_str(text);
        let field = NSTextField::textFieldWithString(&text, self.mtm());
        field.setBordered(false);
        field.setBezeled(false);
        field.setFocusRingType(NSFocusRingType::None);
        field.setPlaceholderString(Some(ns_string!("Type, then ↩")));
        if let Some(cell) = field.cell() {
            cell.setWraps(false);
            cell.setScrollable(true);
        }
        // SAFETY: the delegate is not retained; the canvas holds the field and outlives its editing.
        unsafe { field.setDelegate(Some(ProtocolObject::from_ref(self))) };
        self.ivars().text_anchor.set(p);
        self.addSubview(&field);
        self.ivars().text_field.replace(Some(field.clone()));
        self.style_text_field();
        if let Some(window) = self.window() {
            window.makeFirstResponder(Some(&field));
        }
        if let Some(editor) = field.currentEditor() {
            editor.setSelectedRange(NSRange::new(text.length(), 0));
        }
    }

    /// A text annotation at the text field's place, in the current style.
    fn new_text(&self, text: String) -> Annotation {
        let annotator = &self.ivars().annotator;
        let p = self.ivars().text_anchor.get();
        Annotation {
            text,
            filled: annotator.filled(),
            text_style: annotator.text_style(),
            ..Annotation::new(AnnotationTool::Text, p, p, annotator.color(), annotator.size())
        }
    }

    /// Matches the live text field to the toolbar style (font, color, background) as it changes while typing.
    fn style_text_field(&self) {
        let Some(field) = self.text_field() else { return };
        let style = self.new_text(String::new());
        field.setDrawsBackground(style.filled);
        field.setBackgroundColor(Some(&style.color.ns()));
        field.setFont(Some(&style.text_font()));
        field.setTextColor(Some(&style.text_color().ns()));
        self.resize_text_field();
    }

    fn edit_text(&self, a: &Annotation) {
        let annotator = &self.ivars().annotator;
        annotator.set_selected(Some(a.id));
        annotator.set_tool(AnnotationTool::Text);
        annotator.set_color(a.color);
        annotator.set_size(a.size);
        annotator.set_filled(a.filled);
        annotator.set_text_style(a.text_style);
        annotator.set_selected(Some(a.id));
        annotator.delete_selected();
        self.begin_text(a.start, &a.text);
    }

    fn resize_text_field(&self) {
        let Some(field) = self.text_field() else { return };
        let size = field.cell().map_or(CGSize::ZERO, |cell| cell.cellSize());
        let anchor = self.ivars().text_anchor.get();
        // NSTextField's cell insets its text by ~2pt; offset so the committed text lands in place.
        field.setFrame(rect(anchor.x - 2.0, anchor.y, (size.width + 20.0).max(120.0), size.height));
    }

    fn commit_text(&self) {
        let Some(field) = self.ivars().text_field.take() else { return };
        let typed = field.stringValue().to_string();
        let text = typed.trim_matches(|c: char| c.is_whitespace() || c == '\u{200B}');
        field.removeFromSuperview();
        if !text.is_empty() {
            self.ivars().annotator.add(self.new_text(text.to_owned()));
        }
        if let Some(window) = self.window() {
            window.makeFirstResponder(Some(self));
        }
        self.setNeedsDisplay(true);
    }
}

/// Geometry, toolbar and cursor.
impl CanvasView {
    /// Aligns a rect to the device pixel grid so the output has no half pixels.
    fn snapped(&self, r: CGRect) -> CGRect {
        let s = self.pixel_scale();
        let snap = |v: f64| (v * s).round() / s;
        let (x0, y0) = (snap(r.min_x()), snap(r.min_y()));
        rect(x0, y0, snap(r.max_x()) - x0, snap(r.max_y()) - y0)
    }

    /// The handle of the selected region at `p`.
    fn selection_handle_at(&self, p: CGPoint) -> Option<RectHandle> {
        let ivars = self.ivars();
        if ivars.purpose != Purpose::Region || ivars.phase.get() != Phase::Annotating {
            return None;
        }
        let selection = self.selection();
        RectHandle::ALL.into_iter().find(|handle| handle.point_on(selection).distance(p) <= 9.0)
    }

    fn selected_in<'a>(&self, items: &'a [Annotation]) -> Option<&'a Annotation> {
        let id = self.ivars().annotator.selected_id()?;
        items.iter().find(|a| a.id == id)
    }

    /// The handle of the selected annotation at `p`: the nearest one where several are in reach.
    fn annotation_handle_at<'a>(&self, items: &'a [Annotation], p: CGPoint) -> Option<(&'a Annotation, Handle)> {
        if self.ivars().phase.get() != Phase::Annotating {
            return None;
        }
        let a = self.selected_in(items)?;
        let mut best: Option<(Handle, f64)> = None;
        for &handle in a.handles() {
            let distance = handle_point(handle, a).distance(p);
            if distance <= 8.0 && best.is_none_or(|(_, nearest)| distance < nearest) {
                best = Some((handle, distance));
            }
        }
        best.map(|(handle, _)| (a, handle))
    }

    fn show_toolbar(&self) {
        let ivars = self.ivars();
        if ivars.purpose == Purpose::Editor {
            return;
        }
        if ivars.toolbar.borrow().is_none() {
            let canvas = Weak::new(self);
            // The toolbar reports a change before its new layout is in place, so its size is read a turn later.
            let on_resize = Rc::new(move || {
                let canvas = canvas.clone();
                task::spawn(async move {
                    if let Some(canvas) = canvas.load() {
                        canvas.layout_toolbar();
                    }
                });
            });
            let toolbar = toolbar::build(self.mtm(), &ivars.annotator, on_resize);
            // Placed by its frame.
            toolbar.setTranslatesAutoresizingMaskIntoConstraints(true);
            self.addSubview(&toolbar);
            ivars.toolbar.replace(Some(toolbar));
        }
        self.layout_toolbar();
    }

    fn layout_toolbar(&self) {
        let toolbar = self.ivars().toolbar.borrow().clone();
        let Some(toolbar) = toolbar else { return };
        let size = toolbar.fittingSize();
        let (selection, bounds) = (self.selection(), self.bounds());
        let x = (selection.mid_x() - size.width / 2.0).max(0.0).min(bounds.width() - size.width);
        let y = if selection.max_y() + size.height <= bounds.height() {
            selection.max_y() - 4.0
        } else if selection.min_y() - size.height >= 0.0 {
            selection.min_y() - size.height + 4.0
        } else {
            (selection.max_y() - size.height - 8.0).max(0.0)
        };
        toolbar.setFrame(rect(x, y, size.width, size.height));
    }

    fn update_cursor(&self) {
        let ivars = self.ivars();
        let Some(m) = ivars.mouse.get() else { return };
        if !ivars.interactive.get() {
            return;
        }
        let toolbar = ivars.toolbar.borrow().clone();
        if toolbar.is_some_and(|toolbar| toolbar.frame().contains(m)) {
            NSCursor::arrowCursor().set();
            return;
        }
        self.cursor_at(m).set();
    }

    fn cursor_at(&self, m: CGPoint) -> Retained<NSCursor> {
        let ivars = self.ivars();
        if ivars.phase.get() == Phase::Selecting {
            return NSCursor::crosshairCursor();
        }
        let annotator = &ivars.annotator;
        let items = annotator.annotations();
        // A handle that is being dragged keeps its cursor, also where Shift takes it away from the pointer.
        let (grabbed, is_moving) = match *ivars.drag.borrow() {
            Drag::Reshape(_, handle, _) => (Some(handle), false),
            Drag::MoveAnnotation(..) => (None, true),
            _ => (None, false),
        };
        let grabbed = grabbed.or_else(|| self.annotation_handle_at(&items, m).map(|(_, handle)| handle));
        match grabbed {
            Some(Handle::Box(side)) => return resize_cursor(side),
            Some(Handle::Start | Handle::End | Handle::Bend) => return NSCursor::crosshairCursor(),
            None => {}
        }
        if let Some(side) = self.selection_handle_at(m) {
            return resize_cursor(side);
        }
        match annotator.tool() {
            AnnotationTool::Select | AnnotationTool::Cursor if is_moving => NSCursor::closedHandCursor(),
            AnnotationTool::Select => {
                let is_over_selection = ivars.purpose != Purpose::Editor && self.selection().contains(m);
                if is_over_selection || items.iter().any(|a| a.hit_test(m)) {
                    NSCursor::openHandCursor()
                } else {
                    NSCursor::arrowCursor()
                }
            }
            AnnotationTool::Text => NSCursor::IBeamCursor(),
            AnnotationTool::Cursor if items.iter().any(|a| a.tool == AnnotationTool::Cursor && a.hit_test(m)) => {
                NSCursor::openHandCursor()
            }
            _ => NSCursor::crosshairCursor(),
        }
    }
}

/// Drawing.
impl CanvasView {
    /// The part of the canvas that is not dimmed.
    fn hole(&self) -> Option<CGRect> {
        let ivars = self.ivars();
        let is_selecting = ivars.did_drag.get() && matches!(*ivars.drag.borrow(), Drag::NewSelection(_));
        if ivars.phase.get() == Phase::Annotating || is_selecting {
            return Some(self.selection());
        }
        ivars.hover_target.get().map(|target| target.rect)
    }

    fn draw(&self, ctx: &CGContext) {
        let ivars = self.ivars();
        let c = Some(ctx);
        let is_editor = ivars.purpose == Purpose::Editor;
        let is_interactive = ivars.interactive.get();
        let phase = ivars.phase.get();
        let hole = if is_interactive { self.hole() } else { None };
        let visible_hole = hole.filter(|hole| !hole.is_empty_rect());

        if !is_editor {
            CGContext::save_g_state(c);
            CGContext::add_rect(c, self.bounds());
            if let Some(hole) = visible_hole {
                CGContext::add_rect(c, hole);
            }
            let dimming = if phase == Phase::Selecting && hole.is_none() { 0.18 } else { 0.42 };
            CGContext::set_fill_color_with_color(c, Some(&Color::BLACK.with_alpha(dimming).cg()));
            CGContext::eo_fill_path(c);
            CGContext::restore_g_state(c);
        }

        if phase == Phase::Annotating {
            self.draw_annotations(ctx);
        }

        if is_editor || !is_interactive {
            return;
        }

        if let Some(hole) = visible_hole {
            CGContext::save_g_state(c);
            if phase == Phase::Selecting && ivars.hover_target.get().is_some_and(|target| target.rect == hole) {
                self.draw_hover_highlight(ctx, hole);
            } else {
                CGContext::set_stroke_color_with_color(c, Some(&Color::BLACK.with_alpha(0.35).cg()));
                CGContext::set_line_width(c, 3.0);
                CGContext::stroke_rect(c, hole.inset(-1.0, -1.0));
                CGContext::set_stroke_color_with_color(c, Some(&Color::WHITE.cg()));
                CGContext::set_line_width(c, 1.0);
                CGContext::stroke_rect(c, hole.inset(-0.5, -0.5));
            }
            CGContext::restore_g_state(c);
            self.draw_size_label(ctx, hole);
        }

        if phase == Phase::Annotating && ivars.purpose == Purpose::Region {
            for handle in RectHandle::ALL {
                draw_handle(ctx, handle.point_on(self.selection()), 9.0, false);
            }
        }

        if phase == Phase::Selecting
            && let Some(m) = ivars.mouse.get()
        {
            let prefs = Preferences::shared().get();
            if prefs.show_crosshair {
                self.draw_crosshair(ctx, m);
            }
            if prefs.show_magnifier || ivars.purpose == Purpose::ColorPicker {
                self.draw_loupe(ctx, m);
            }
        }
    }

    fn draw_annotations(&self, ctx: &CGContext) {
        let ivars = self.ivars();
        let annotator = &ivars.annotator;
        let c = Some(ctx);
        let selection = self.selection();
        let mut items = annotator.annotations();
        let draft = ivars.draft.borrow().clone();
        let preview = if annotator.is_previewing_size() { self.size_preview(&items) } else { None };
        if draft.is_some() || preview.is_some() {
            Rc::make_mut(&mut items).extend(draft.into_iter().chain(preview));
        }
        CGContext::save_g_state(c);
        CGContext::clip_to_rect(c, selection);
        render::draw(&items, ctx, selection);
        CGContext::restore_g_state(c);

        let Some(selected) = self.selected_in(&items) else { return };
        CGContext::save_g_state(c);
        CGContext::set_stroke_color_with_color(c, Some(&NSColor::controlAccentColor().CGColor()));
        CGContext::set_line_width(c, 1.0);
        set_line_dash(ctx, 0.0, &[5.0, 3.0]);
        CGContext::stroke_rect(c, selection_outline(selected));
        CGContext::restore_g_state(c);
        for &handle in selected.handles() {
            // The bend handle is filled in, to tell it from the ones that move an end.
            draw_handle(ctx, handle_point(handle, selected), 8.0, handle == Handle::Bend);
        }
    }

    /// Half of a 6 pt line is clipped away, leaving a 3 pt band along the inside of the target. Where the display's own
    /// outline cuts the target short, the band follows it instead of running off the panel.
    fn draw_hover_highlight(&self, ctx: &CGContext, target: CGRect) {
        let c = Some(ctx);
        CGContext::set_stroke_color_with_color(c, Some(&NSColor::controlAccentColor().CGColor()));
        CGContext::set_line_width(c, 6.0);
        CGContext::clip_to_rect(c, target);
        if let Some(outline) = &*self.ivars().screen_outline.borrow() {
            CGContext::add_path(c, Some(outline));
            CGContext::clip(c);
            CGContext::add_path(c, Some(outline));
        }
        CGContext::add_rect(c, target);
        CGContext::stroke_path(c);
    }

    /// What the current size produces, centered in the selection, for the tool the size applies to.
    /// Drawn only on screen while the size slider is in use; never part of the output.
    fn size_preview(&self, items: &[Annotation]) -> Option<Annotation> {
        let annotator = &self.ivars().annotator;
        let selected = self.selected_in(items);
        let tool = selected.map_or(annotator.tool(), |a| a.tool);
        let selection = self.selection();
        let center = selection.center();
        let mut a = Annotation {
            points: vec![center],
            filled: annotator.filled() && tool.uses_fill(),
            text_style: annotator.text_style(),
            ..Annotation::new(tool, center, center, annotator.color(), annotator.size())
        };
        match tool {
            // A single-point stroke: a round dot exactly as wide as the line.
            AnnotationTool::Rectangle
            | AnnotationTool::Ellipse
            | AnnotationTool::Line
            | AnnotationTool::Arrow
            | AnnotationTool::Pen => a.tool = AnnotationTool::Pen,
            // A single-point stroke: one square of the marker's width.
            AnnotationTool::Highlighter => {}
            AnnotationTool::Text => {
                a.text = "Aa".to_owned();
                let size = a.text_size();
                a.start = CGPoint { x: center.x - size.width / 2.0, y: center.y - size.height / 2.0 };
            }
            AnnotationTool::Counter => {
                a.number = selected.map_or_else(|| annotator.next_counter_number(), |a| a.number);
            }
            AnnotationTool::Pixelate | AnnotationTool::Blur => {
                let half = selection.width().min(selection.height()).min(120.0) / 2.0;
                a.start = CGPoint { x: center.x - half, y: center.y - half };
                a.end = CGPoint { x: center.x + half, y: center.y + half };
                self.refresh_effect(&mut a);
            }
            // Size has no visible effect.
            AnnotationTool::Select
            | AnnotationTool::Spotlight
            | AnnotationTool::SmartEraser
            | AnnotationTool::Cursor => return None,
        }
        Some(a)
    }

    fn draw_crosshair(&self, ctx: &CGContext, m: CGPoint) {
        let c = Some(ctx);
        let bounds = self.bounds();
        let (x, y) = (m.x.floor() + 0.5, m.y.floor() + 0.5);
        let lines = [
            CGPoint { x: 0.0, y },
            CGPoint { x: bounds.width(), y },
            CGPoint { x, y: 0.0 },
            CGPoint { x, y: bounds.height() },
        ];
        CGContext::save_g_state(c);
        CGContext::set_line_width(c, 1.0);
        for (color, phase) in [(Color::BLACK.with_alpha(0.4), 0.0), (Color::WHITE.with_alpha(0.85), 4.0)] {
            CGContext::set_stroke_color_with_color(c, Some(&color.cg()));
            set_line_dash(ctx, phase, &[4.0, 4.0]);
            stroke_lines(ctx, &lines);
        }
        CGContext::restore_g_state(c);
    }

    fn draw_size_label(&self, ctx: &CGContext, r: CGRect) {
        let c = Some(ctx);
        let s = self.pixel_scale();
        let (width, height) = ((r.width() * s).round() as i64, (r.height() * s).round() as i64);
        let text = NSString::from_str(&format!("{width} × {height}"));
        // SAFETY: the constant is immutable.
        let attributes = label_attributes(11.0, unsafe { NSFontWeightSemibold }, Color::WHITE);
        // SAFETY: the attributes hold a font and a color under their own keys.
        let size = unsafe { text.sizeWithAttributes(Some(&attributes)) };
        let mut frame = rect(r.min_x(), r.min_y() - size.height - 10.0, size.width + 14.0, size.height + 6.0);
        if frame.min_y() < 2.0 {
            frame.origin.y = r.min_y() + 6.0;
            frame.origin.x += 6.0;
        }
        frame.origin.x = frame.origin.x.max(2.0).min(self.bounds().width() - frame.width() - 2.0);
        CGContext::save_g_state(c);
        CGContext::add_path(c, Some(&rounded_rect(frame, frame.height() / 2.0)));
        CGContext::set_fill_color_with_color(c, Some(&Color::BLACK.with_alpha(0.72).cg()));
        CGContext::fill_path(c);
        CGContext::restore_g_state(c);
        draw_text(&text, CGPoint { x: frame.min_x() + 7.0, y: frame.min_y() + 3.0 }, &attributes);
    }

    fn draw_loupe(&self, ctx: &CGContext, m: CGPoint) {
        const CELLS: i64 = 15;
        const HALF: i64 = CELLS / 2;
        const CELL: f64 = 8.0;
        const SIDE: f64 = CELLS as f64 * CELL;
        const INFO_HEIGHT: f64 = 40.0;

        let c = Some(ctx);
        let s = self.pixel_scale();
        let bounds = self.bounds();
        let (px, py) = ((m.x * s).floor() as i64, (m.y * s).floor() as i64);
        let mut origin = CGPoint { x: m.x + 24.0, y: m.y + 24.0 };
        if origin.x + SIDE > bounds.width() {
            origin.x = m.x - 24.0 - SIDE;
        }
        if origin.y + SIDE + INFO_HEIGHT > bounds.height() {
            origin.y = m.y - 24.0 - SIDE - INFO_HEIGHT;
        }
        let frame = rect(origin.x, origin.y, SIDE, SIDE);
        let outline = rounded_rect(frame, 14.0);

        CGContext::save_g_state(c);
        let shadow = Color::BLACK.with_alpha(0.5).cg();
        CGContext::set_shadow_with_color(c, CGSize { width: 0.0, height: 4.0 }, 12.0, Some(&shadow));
        CGContext::add_path(c, Some(&outline));
        CGContext::set_fill_color_with_color(c, Some(&Color::BLACK.cg()));
        CGContext::fill_path(c);
        CGContext::set_shadow(c, CGSize::ZERO, 0.0);
        CGContext::add_path(c, Some(&outline));
        CGContext::clip(c);
        let wanted = rect((px - HALF) as f64, (py - HALF) as f64, CELLS as f64, CELLS as f64);
        let available = wanted.intersection(self.image_bounds());
        if !available.is_empty_rect()
            && let Some(crop) = CGImage::with_image_in_rect(Some(&self.ivars().image), available)
        {
            CGContext::set_interpolation_quality(c, CGInterpolationQuality::None);
            let area = rect(
                frame.min_x() + (available.min_x() - wanted.min_x()) * CELL,
                frame.min_y() + (available.min_y() - wanted.min_y()) * CELL,
                available.width() * CELL,
                available.height() * CELL,
            );
            draw_flipped(ctx, &crop, area);
        }
        // Pixel grid
        CGContext::set_stroke_color_with_color(c, Some(&Color::WHITE.with_alpha(0.08).cg()));
        CGContext::set_line_width(c, 0.5);
        for i in 1..CELLS {
            let (x, y) = (frame.min_x() + i as f64 * CELL, frame.min_y() + i as f64 * CELL);
            stroke_lines(
                ctx,
                &[
                    CGPoint { x, y: frame.min_y() },
                    CGPoint { x, y: frame.max_y() },
                    CGPoint { x: frame.min_x(), y },
                    CGPoint { x: frame.max_x(), y },
                ],
            );
        }
        let center = rect(frame.min_x() + HALF as f64 * CELL, frame.min_y() + HALF as f64 * CELL, CELL, CELL);
        CGContext::set_stroke_color_with_color(c, Some(&Color::BLACK.cg()));
        CGContext::set_line_width(c, 2.0);
        CGContext::stroke_rect(c, center.inset(-1.0, -1.0));
        CGContext::set_stroke_color_with_color(c, Some(&Color::WHITE.cg()));
        CGContext::set_line_width(c, 1.0);
        CGContext::stroke_rect(c, center.inset(-0.5, -0.5));
        CGContext::restore_g_state(c);

        CGContext::save_g_state(c);
        CGContext::add_path(c, Some(&outline));
        CGContext::set_stroke_color_with_color(c, Some(&Color::WHITE.with_alpha(0.85).cg()));
        CGContext::set_line_width(c, 1.5);
        CGContext::stroke_path(c);
        CGContext::restore_g_state(c);

        // Info: coordinates + color
        let color = self.color_at(m);
        let info = rect(frame.min_x(), frame.max_y() + 6.0, SIDE, INFO_HEIGHT - 6.0);
        CGContext::save_g_state(c);
        CGContext::add_path(c, Some(&rounded_rect(info, 10.0)));
        CGContext::set_fill_color_with_color(c, Some(&Color::BLACK.with_alpha(0.75).cg()));
        CGContext::fill_path(c);
        CGContext::restore_g_state(c);
        let swatch = rect(info.min_x() + 8.0, info.mid_y() - 8.0, 16.0, 16.0);
        CGContext::set_fill_color_with_color(c, Some(&color.cg()));
        CGContext::add_path(c, Some(&rounded_rect(swatch, 4.0)));
        CGContext::fill_path(c);
        // SAFETY: the constant is immutable.
        let weight = unsafe { NSFontWeightMedium };
        let x = swatch.max_x() + 6.0;
        let hex = NSString::from_str(&color.hex());
        draw_text(&hex, CGPoint { x, y: info.min_y() + 3.0 }, &label_attributes(10.0, weight, Color::WHITE));
        let position = NSString::from_str(&format!("{px}, {py}"));
        let attributes = label_attributes(10.0, weight, Color::WHITE.with_alpha(0.7));
        draw_text(&position, CGPoint { x, y: info.min_y() + 17.0 }, &attributes);
    }
}

/// The key of `event` without its modifiers, in lower case.
fn key_text(event: &NSEvent) -> String {
    event.charactersIgnoringModifiers().map_or_else(String::new, |text| text.to_string().to_lowercase())
}

/// `r` after `handle` is dragged to `p`, at least a point wide and high.
fn resized(r: CGRect, handle: RectHandle, p: CGPoint) -> CGRect {
    let (a, b) = handle.drag_corners(r, p);
    let r = CGRect::from_corners(a, b);
    rect(r.min_x(), r.min_y(), r.width().max(1.0), r.height().max(1.0))
}

/// The dashed frame around a selected annotation. Its box handles sit on it.
fn selection_outline(a: &Annotation) -> CGRect {
    a.bounds().inset(-5.0, -5.0)
}

fn handle_point(handle: Handle, a: &Annotation) -> CGPoint {
    match handle {
        Handle::Start => a.start,
        Handle::End => a.end,
        Handle::Bend => a.bend_point(),
        Handle::Box(side) => side.point_on(selection_outline(a)),
    }
}

fn resize_cursor(handle: RectHandle) -> Retained<NSCursor> {
    let position = match handle {
        RectHandle::TopLeft => NSCursorFrameResizePosition::TopLeft,
        RectHandle::Top => NSCursorFrameResizePosition::Top,
        RectHandle::TopRight => NSCursorFrameResizePosition::TopRight,
        RectHandle::Right => NSCursorFrameResizePosition::Right,
        RectHandle::BottomRight => NSCursorFrameResizePosition::BottomRight,
        RectHandle::Bottom => NSCursorFrameResizePosition::Bottom,
        RectHandle::BottomLeft => NSCursorFrameResizePosition::BottomLeft,
        RectHandle::Left => NSCursorFrameResizePosition::Left,
    };
    NSCursor::frameResizeCursorFromPosition_inDirections(position, NSCursorFrameResizeDirections::All)
}

fn draw_handle(ctx: &CGContext, center: CGPoint, diameter: f64, filled: bool) {
    let c = Some(ctx);
    let r = rect(center.x - diameter / 2.0, center.y - diameter / 2.0, diameter, diameter);
    let (accent, white) = (NSColor::controlAccentColor(), NSColor::whiteColor());
    let (fill, stroke) = if filled { (accent, white) } else { (white, accent) };
    CGContext::save_g_state(c);
    CGContext::set_shadow_with_color(c, CGSize::ZERO, 2.0, Some(&Color::BLACK.with_alpha(0.5).cg()));
    CGContext::set_fill_color_with_color(c, Some(&fill.CGColor()));
    CGContext::fill_ellipse_in_rect(c, r);
    CGContext::set_shadow(c, CGSize::ZERO, 0.0);
    CGContext::set_stroke_color_with_color(c, Some(&stroke.CGColor()));
    CGContext::set_line_width(c, 1.5);
    CGContext::stroke_ellipse_in_rect(c, r.inset(1.0, 1.0));
    CGContext::restore_g_state(c);
}

fn rounded_rect(r: CGRect, radius: f64) -> CFRetained<CGPath> {
    // SAFETY: a null transform stands for the identity.
    unsafe { CGPath::with_rounded_rect(r, radius, radius, ptr::null()) }
}

fn set_line_dash(ctx: &CGContext, phase: f64, lengths: &[f64]) {
    // SAFETY: the pointer and the count describe `lengths`, which CoreGraphics copies.
    unsafe { CGContext::set_line_dash(Some(ctx), phase, lengths.as_ptr(), lengths.len()) };
}

/// Strokes a line between the points of each pair.
fn stroke_lines(ctx: &CGContext, points: &[CGPoint]) {
    // SAFETY: the pointer and the count describe `points`.
    unsafe { CGContext::stroke_line_segments(Some(ctx), points.as_ptr(), points.len()) };
}

fn label_attributes(size: f64, weight: NSFontWeight, color: Color) -> TextAttributes {
    let font = NSFont::monospacedDigitSystemFontOfSize_weight(size, weight);
    let color = color.ns();
    let values: [&AnyObject; 2] = [&font, &color];
    // SAFETY: AppKit's constants are valid for the life of the process.
    let keys = unsafe { [NSFontAttributeName, NSForegroundColorAttributeName] };
    NSDictionary::from_slices(&keys, &values)
}

fn draw_text(text: &NSString, at: CGPoint, attributes: &TextAttributes) {
    // SAFETY: the attributes hold a font and a color under their own keys.
    unsafe { text.drawAtPoint_withAttributes(at, Some(attributes)) };
}
