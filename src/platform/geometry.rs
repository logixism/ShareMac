//! Rectangle and point arithmetic, and the conversions between screen coordinate systems.

use std::ptr;

use objc2::rc::Retained;
use objc2::runtime::NSObjectProtocol;
use objc2::sel;
use objc2_app_kit::{NSBezierPath, NSEvent, NSScreen};
use objc2_core_foundation::{CFRetained, CGAffineTransform};
use objc2_core_graphics::{
    CGPath, CGRectContainsPoint, CGRectContainsRect, CGRectGetHeight, CGRectGetMaxX, CGRectGetMaxY, CGRectGetMidX,
    CGRectGetMidY, CGRectGetMinX, CGRectGetMinY, CGRectGetWidth, CGRectInset, CGRectIntegral, CGRectIntersection,
    CGRectIntersectsRect, CGRectIsEmpty, CGRectOffset, CGRectUnion,
};
use objc2_foundation::{NSMouseInRect, NSNumber, NSObjectNSKeyValueCoding, ns_string};

use super::{CGPoint, CGRect, CGSize, mtm};

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub struct Vector {
    pub dx: f64,
    pub dy: f64,
}

impl Vector {
    pub const ZERO: Vector = Vector { dx: 0.0, dy: 0.0 };

    pub const fn new(dx: f64, dy: f64) -> Self {
        Vector { dx, dy }
    }
}

pub const fn rect(x: f64, y: f64, width: f64, height: f64) -> CGRect {
    CGRect { origin: CGPoint { x, y }, size: CGSize { width, height } }
}

/// `CGRect` arithmetic with CoreGraphics semantics, including the null rectangle.
pub trait RectExt: Copy {
    fn min_x(self) -> f64;
    fn mid_x(self) -> f64;
    fn max_x(self) -> f64;
    fn min_y(self) -> f64;
    fn mid_y(self) -> f64;
    fn max_y(self) -> f64;
    fn width(self) -> f64;
    fn height(self) -> f64;
    fn center(self) -> CGPoint;
    fn inset(self, dx: f64, dy: f64) -> CGRect;
    fn offset(self, dx: f64, dy: f64) -> CGRect;
    fn union(self, other: CGRect) -> CGRect;
    fn intersection(self, other: CGRect) -> CGRect;
    fn intersects(self, other: CGRect) -> bool;
    fn contains(self, point: CGPoint) -> bool;
    fn contains_rect(self, other: CGRect) -> bool;
    fn is_empty_rect(self) -> bool;
    fn integral(self) -> CGRect;
    /// The rectangle between two opposite corners, in any order.
    fn from_corners(a: CGPoint, b: CGPoint) -> CGRect;
}

pub trait PointExt {
    fn distance(self, other: CGPoint) -> f64;
    fn distance_to_segment(self, a: CGPoint, b: CGPoint) -> f64;
}

impl RectExt for CGRect {
    fn min_x(self) -> f64 {
        CGRectGetMinX(self)
    }
    fn mid_x(self) -> f64 {
        CGRectGetMidX(self)
    }
    fn max_x(self) -> f64 {
        CGRectGetMaxX(self)
    }
    fn min_y(self) -> f64 {
        CGRectGetMinY(self)
    }
    fn mid_y(self) -> f64 {
        CGRectGetMidY(self)
    }
    fn max_y(self) -> f64 {
        CGRectGetMaxY(self)
    }
    fn width(self) -> f64 {
        CGRectGetWidth(self)
    }
    fn height(self) -> f64 {
        CGRectGetHeight(self)
    }
    fn center(self) -> CGPoint {
        CGPoint { x: self.mid_x(), y: self.mid_y() }
    }
    fn inset(self, dx: f64, dy: f64) -> CGRect {
        CGRectInset(self, dx, dy)
    }
    fn offset(self, dx: f64, dy: f64) -> CGRect {
        CGRectOffset(self, dx, dy)
    }
    fn union(self, other: CGRect) -> CGRect {
        CGRectUnion(self, other)
    }
    fn intersection(self, other: CGRect) -> CGRect {
        CGRectIntersection(self, other)
    }
    fn intersects(self, other: CGRect) -> bool {
        CGRectIntersectsRect(self, other)
    }
    fn contains(self, point: CGPoint) -> bool {
        CGRectContainsPoint(self, point)
    }
    fn contains_rect(self, other: CGRect) -> bool {
        CGRectContainsRect(self, other)
    }
    fn is_empty_rect(self) -> bool {
        CGRectIsEmpty(self)
    }
    fn integral(self) -> CGRect {
        CGRectIntegral(self)
    }
    fn from_corners(a: CGPoint, b: CGPoint) -> CGRect {
        rect(a.x.min(b.x), a.y.min(b.y), (a.x - b.x).abs(), (a.y - b.y).abs())
    }
}

impl PointExt for CGPoint {
    fn distance(self, other: CGPoint) -> f64 {
        (self.x - other.x).hypot(self.y - other.y)
    }
    fn distance_to_segment(self, a: CGPoint, b: CGPoint) -> f64 {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let length_squared = dx * dx + dy * dy;
        if length_squared <= 0.0 {
            return self.distance(a);
        }
        let t = (((self.x - a.x) * dx + (self.y - a.y) * dy) / length_squared).clamp(0.0, 1.0);
        self.distance(CGPoint { x: a.x + t * dx, y: a.y + t * dy })
    }
}

/// Height of the primary display, where the Cocoa and CoreGraphics coordinate systems meet.
pub fn primary_height() -> f64 {
    NSScreen::screens(mtm()).firstObject().map_or(0.0, |screen| screen.frame().height())
}

/// CoreGraphics global coordinates (top-left origin) to Cocoa (bottom-left origin).
pub fn cocoa_rect_from_cg(r: CGRect) -> CGRect {
    rect(r.min_x(), primary_height() - r.max_y(), r.width(), r.height())
}

/// A Cocoa global rect in the top-left-origin space of `screen`.
pub fn to_screen_local(r: CGRect, screen: &NSScreen) -> CGRect {
    let frame = screen.frame();
    rect(r.min_x() - frame.min_x(), frame.max_y() - r.max_y(), r.width(), r.height())
}

/// A top-left-origin rect local to `screen` as a Cocoa global rect.
pub fn to_global(r: CGRect, screen: &NSScreen) -> CGRect {
    let frame = screen.frame();
    rect(frame.min_x() + r.min_x(), frame.max_y() - r.max_y(), r.width(), r.height())
}

pub fn display_id(screen: &NSScreen) -> Option<u32> {
    let number = screen.deviceDescription().objectForKey(ns_string!("NSScreenNumber"))?;
    number.downcast_ref::<NSNumber>().map(NSNumber::as_u32)
}

/// The screen under the mouse pointer, else the main one.
pub fn screen_with_mouse() -> Option<Retained<NSScreen>> {
    let mouse = NSEvent::mouseLocation();
    NSScreen::screens(mtm())
        .iter()
        .find(|screen| NSMouseInRect(mouse, screen.frame(), false))
        .or_else(|| NSScreen::mainScreen(mtm()))
}

/// The outline of the part of the display that shows pixels (rounded corners, camera housing), in the screen's
/// top-left-origin points. `None` when that is the whole rectangle, or when AppKit doesn't say.
pub fn visible_outline(screen: &NSScreen) -> Option<CFRetained<CGPath>> {
    // AppKit knows the panel's shape but has no public API for it; without this the screen counts as a rectangle.
    if !screen.respondsToSelector(sel!(bezelPath)) {
        return None;
    }
    let path = screen.valueForKey(ns_string!("bezelPath"))?.downcast::<NSBezierPath>().ok()?.CGPath();
    // SAFETY: a null pointer means the rectangle itself is not wanted.
    if unsafe { CGPath::is_rect(Some(&path), ptr::null_mut()) } {
        return None;
    }
    // Whether the path is in screen or global coordinates, its bounding box is the screen.
    let bounds = CGPath::path_bounding_box(Some(&path));
    let frame = screen.frame();
    if (bounds.width() - frame.width()).abs() >= 1.0 || (bounds.height() - frame.height()).abs() >= 1.0 {
        return None;
    }
    let to_local = CGAffineTransform { a: 1.0, b: 0.0, c: 0.0, d: -1.0, tx: -bounds.min_x(), ty: bounds.max_y() };
    // SAFETY: the transform outlives the call.
    unsafe { CGPath::new_copy_by_transforming_path(Some(&path), &to_local) }
}
