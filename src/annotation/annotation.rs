//! The shapes drawn on a capture. Coordinates are in canvas points with a top-left origin.

use std::f64::consts::FRAC_PI_4;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSCursor, NSFont, NSFontAttributeName, NSFontDescriptorSystemDesignDefault, NSFontDescriptorSystemDesignMonospaced,
    NSFontDescriptorSystemDesignRounded, NSFontDescriptorSystemDesignSerif, NSFontWeightSemibold,
    NSForegroundColorAttributeName, NSStringDrawing,
};
use objc2_core_graphics::{CGBitmapContextCreateImage, CGContext};
use objc2_foundation::{NSAttributedStringKey, NSDictionary, NSString};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::platform::geometry::{PointExt, RectExt, Vector, rect};
use crate::platform::graphics::{Color, bitmap_context, with_ns_context};
use crate::platform::{CGPoint, CGRect, CGSize, Image};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum AnnotationTool {
    Select,
    Rectangle,
    Ellipse,
    Line,
    Arrow,
    Pen,
    Highlighter,
    Text,
    Counter,
    Spotlight,
    Pixelate,
    Blur,
    SmartEraser,
    Cursor,
}

impl AnnotationTool {
    pub const ALL: [AnnotationTool; 14] = [
        AnnotationTool::Select,
        AnnotationTool::Rectangle,
        AnnotationTool::Ellipse,
        AnnotationTool::Line,
        AnnotationTool::Arrow,
        AnnotationTool::Pen,
        AnnotationTool::Highlighter,
        AnnotationTool::Text,
        AnnotationTool::Counter,
        AnnotationTool::Spotlight,
        AnnotationTool::Pixelate,
        AnnotationTool::Blur,
        AnnotationTool::SmartEraser,
        AnnotationTool::Cursor,
    ];

    /// The name saved in the settings: "select", "smartEraser".
    pub fn raw(self) -> &'static str {
        match self {
            AnnotationTool::Select => "select",
            AnnotationTool::Rectangle => "rectangle",
            AnnotationTool::Ellipse => "ellipse",
            AnnotationTool::Line => "line",
            AnnotationTool::Arrow => "arrow",
            AnnotationTool::Pen => "pen",
            AnnotationTool::Highlighter => "highlighter",
            AnnotationTool::Text => "text",
            AnnotationTool::Counter => "counter",
            AnnotationTool::Spotlight => "spotlight",
            AnnotationTool::Pixelate => "pixelate",
            AnnotationTool::Blur => "blur",
            AnnotationTool::SmartEraser => "smartEraser",
            AnnotationTool::Cursor => "cursor",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            AnnotationTool::Select => "Select & Move",
            AnnotationTool::Rectangle => "Rectangle",
            AnnotationTool::Ellipse => "Ellipse",
            AnnotationTool::Line => "Line",
            AnnotationTool::Arrow => "Arrow",
            AnnotationTool::Pen => "Pen",
            AnnotationTool::Highlighter => "Highlighter",
            AnnotationTool::Text => "Text",
            AnnotationTool::Counter => "Step Counter",
            AnnotationTool::Spotlight => "Spotlight",
            AnnotationTool::Pixelate => "Pixelate",
            AnnotationTool::Blur => "Blur",
            AnnotationTool::SmartEraser => "Smart Eraser",
            AnnotationTool::Cursor => "Mouse Pointer",
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            AnnotationTool::Select => "cursorarrow",
            AnnotationTool::Rectangle => "rectangle",
            AnnotationTool::Ellipse => "circle",
            AnnotationTool::Line => "line.diagonal",
            AnnotationTool::Arrow => "arrow.up.right",
            AnnotationTool::Pen => "pencil.tip",
            AnnotationTool::Highlighter => "highlighter",
            AnnotationTool::Text => "textformat",
            AnnotationTool::Counter => "1.circle",
            AnnotationTool::Spotlight => "flashlight.on.fill",
            AnnotationTool::Pixelate => "square.grid.3x3.fill",
            AnnotationTool::Blur => "drop.halffull",
            AnnotationTool::SmartEraser => "eraser",
            AnnotationTool::Cursor => "cursorarrow.rays",
        }
    }

    /// Single-key shortcut while annotating, in lower case.
    pub fn key(self) -> char {
        match self {
            AnnotationTool::Select => 'v',
            AnnotationTool::Rectangle => 'r',
            AnnotationTool::Ellipse => 'e',
            AnnotationTool::Line => 'l',
            AnnotationTool::Arrow => 'a',
            AnnotationTool::Pen => 'p',
            AnnotationTool::Highlighter => 'h',
            AnnotationTool::Text => 't',
            AnnotationTool::Counter => 'n',
            AnnotationTool::Spotlight => 's',
            AnnotationTool::Pixelate => 'x',
            AnnotationTool::Blur => 'b',
            AnnotationTool::SmartEraser => 'd',
            AnnotationTool::Cursor => 'm',
        }
    }

    pub fn is_effect(self) -> bool {
        matches!(self, AnnotationTool::Pixelate | AnnotationTool::Blur)
    }

    /// Paints over the screenshot itself, so it renders beneath every other annotation.
    pub fn edits_image(self) -> bool {
        self.is_effect() || self == AnnotationTool::SmartEraser
    }

    pub fn is_freehand(self) -> bool {
        matches!(self, AnnotationTool::Pen | AnnotationTool::Highlighter)
    }

    /// Rectangles/ellipses fill solid, arrows get a solid head, text gets a background.
    pub fn uses_fill(self) -> bool {
        matches!(
            self,
            AnnotationTool::Rectangle | AnnotationTool::Ellipse | AnnotationTool::Arrow | AnnotationTool::Text
        )
    }

    /// Takes its color from the screenshot instead of the palette.
    pub fn samples_color(self) -> bool {
        self == AnnotationTool::SmartEraser
    }

    /// Drawn in the palette color (the eraser samples the screenshot, the pointer is an image).
    pub fn uses_palette(self) -> bool {
        !matches!(self, AnnotationTool::SmartEraser | AnnotationTool::Cursor)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Typeface {
    Standard,
    Rounded,
    Serif,
    Mono,
}

impl Typeface {
    pub const ALL: [Typeface; 4] = [Typeface::Standard, Typeface::Rounded, Typeface::Serif, Typeface::Mono];

    pub fn title(self) -> &'static str {
        match self {
            Typeface::Standard => "Standard",
            Typeface::Rounded => "Rounded",
            Typeface::Serif => "Serif",
            Typeface::Mono => "Monospaced",
        }
    }

    /// The semibold system font in this design.
    pub fn font(self, size: f64) -> Retained<NSFont> {
        // SAFETY: AppKit's constants are valid for the life of the process.
        let (weight, design) = unsafe {
            let design = match self {
                Typeface::Standard => NSFontDescriptorSystemDesignDefault,
                Typeface::Rounded => NSFontDescriptorSystemDesignRounded,
                Typeface::Serif => NSFontDescriptorSystemDesignSerif,
                Typeface::Mono => NSFontDescriptorSystemDesignMonospaced,
            };
            (NSFontWeightSemibold, design)
        };
        let base = NSFont::systemFontOfSize_weight(size, weight);
        base.fontDescriptor()
            .fontDescriptorWithDesign(design)
            .and_then(|descriptor| NSFont::fontWithDescriptor_size(&descriptor, size))
            .unwrap_or(base)
    }
}

/// Styling of text annotations, remembered between captures.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct TextStyle {
    pub typeface: Typeface,
    pub outline: bool,
    pub shadow: bool,
}

impl Default for TextStyle {
    fn default() -> Self {
        TextStyle { typeface: Typeface::Standard, outline: false, shadow: true }
    }
}

/// The mouse pointer's look, captured as an image so it can be placed, moved or removed while annotating.
#[derive(Clone, Debug)]
pub struct CursorSnapshot {
    pub image: Image,
    /// Size and hot spot in points; the hot spot is measured from the top-left corner.
    pub size: CGSize,
    pub hot_spot: CGPoint,
}

impl CursorSnapshot {
    /// Renders `cursor` at `scale` pixels per point.
    pub fn new(cursor: &NSCursor, scale: f64) -> Option<Self> {
        let cursor_image = cursor.image();
        let size = cursor_image.size();
        let (width, height) = ((size.width * scale).ceil() as usize, (size.height * scale).ceil() as usize);
        if width == 0 || height == 0 {
            return None;
        }
        let ctx = bitmap_context(width, height)?;
        CGContext::scale_ctm(Some(&ctx), scale, scale);
        with_ns_context(&ctx, false, || cursor_image.drawInRect(CGRect { origin: CGPoint::ZERO, size }));
        let image = CGBitmapContextCreateImage(Some(&ctx))?;
        Some(CursorSnapshot { image, size, hot_spot: cursor.hotSpot() })
    }

    /// Where the image goes when the pointer's hot spot is at `p`.
    pub fn frame_at(&self, p: CGPoint) -> CGRect {
        rect(p.x - self.hot_spot.x, p.y - self.hot_spot.y, self.size.width, self.size.height)
    }
}

/// One shape drawn on a capture.
#[derive(Clone, Debug)]
pub struct Annotation {
    pub id: Uuid,
    pub tool: AnnotationTool,
    pub start: CGPoint,
    pub end: CGPoint,
    /// How far a line or an arrow's shaft is bent: where its middle sits relative to the middle of the straight line,
    /// in units of the start-to-end vector (dx along it, dy across it). Being relative, the bend turns and scales with
    /// the line when an end is moved. Zero is straight.
    pub bend: Vector,
    pub points: Vec<CGPoint>,
    pub color: Color,
    pub size: f64,
    pub filled: bool,
    pub text: String,
    pub text_style: TextStyle,
    pub number: i64,
    /// Pre-rendered pixelate/blur result for `rect`.
    pub effect_image: Option<Image>,
    /// The pointer image of a `Cursor` annotation, whose hot spot sits at `start`.
    pub cursor: Option<Rc<CursorSnapshot>>,
}

/// Attributes for drawing a string.
pub type TextAttributes = Retained<NSDictionary<NSAttributedStringKey, AnyObject>>;

impl Annotation {
    pub const TEXT_PADDING: f64 = 6.0;

    /// A shape with a new id and default styling.
    pub fn new(tool: AnnotationTool, start: CGPoint, end: CGPoint, color: Color, size: f64) -> Self {
        Annotation {
            id: Uuid::new_v4(),
            tool,
            start,
            end,
            bend: Vector::ZERO,
            points: Vec::new(),
            color,
            size,
            filled: false,
            text: String::new(),
            text_style: TextStyle::default(),
            number: 0,
            effect_image: None,
            cursor: None,
        }
    }

    pub fn rect(&self) -> CGRect {
        CGRect::from_corners(self.start, self.end)
    }

    /// The middle of a line or an arrow's shaft, where its bend handle sits.
    pub fn bend_point(&self) -> CGPoint {
        let (start, end, bend) = (self.start, self.end, self.bend);
        let v = Vector::new(end.x - start.x, end.y - start.y);
        CGPoint {
            x: (start.x + end.x) / 2.0 + bend.dx * v.dx - bend.dy * v.dy,
            y: (start.y + end.y) / 2.0 + bend.dx * v.dy + bend.dy * v.dx,
        }
    }

    /// A bent line, or the shaft of a bent arrow; a straight one has none.
    pub fn curve(&self) -> Option<QuadCurve> {
        if self.bend == Vector::ZERO || self.start == self.end {
            return None;
        }
        Some(QuadCurve::through(self.start, self.bend_point(), self.end))
    }

    pub fn stroke_width(&self) -> f64 {
        self.size
    }

    pub fn font_size(&self) -> f64 {
        12.0 + self.size * 2.5
    }

    pub fn counter_radius(&self) -> f64 {
        10.0 + self.size * 1.6
    }

    pub fn text_font(&self) -> Retained<NSFont> {
        self.text_style.typeface.font(self.font_size())
    }

    /// The color of the glyphs: the annotation's own, or what reads well on it when it is the background.
    pub fn text_color(&self) -> Color {
        if self.filled { self.color.contrasting_text() } else { self.color }
    }

    pub fn text_attributes(&self) -> TextAttributes {
        let font = self.text_font();
        let color = self.text_color().ns();
        let values: [&AnyObject; 2] = [&font, &color];
        // SAFETY: AppKit's constants are valid for the life of the process.
        let keys = unsafe { [NSFontAttributeName, NSForegroundColorAttributeName] };
        NSDictionary::from_slices(&keys, &values)
    }

    /// Width of the outline outside the glyphs.
    pub fn text_outline_width(&self) -> f64 {
        if self.text_style.outline { (self.font_size() * 0.09).max(1.5) } else { 0.0 }
    }

    pub fn text_size(&self) -> CGSize {
        let text = NSString::from_str(if self.text.is_empty() { " " } else { &self.text });
        // SAFETY: the attributes hold a font and a color under their own keys.
        let size = unsafe { text.sizeWithAttributes(Some(&self.text_attributes())) };
        CGSize { width: size.width.ceil(), height: size.height.ceil() }
    }

    pub fn bounds(&self) -> CGRect {
        match self.tool {
            AnnotationTool::Pen | AnnotationTool::Highlighter => {
                self.path_bounds().inset(-self.stroke_width(), -self.stroke_width())
            }
            AnnotationTool::Text => {
                let pad = if self.filled { Self::TEXT_PADDING } else { self.text_outline_width() };
                CGRect { origin: self.start, size: self.text_size() }.inset(-pad, -pad)
            }
            AnnotationTool::Counter => {
                let r = self.counter_radius();
                rect(self.start.x - r, self.start.y - r, r * 2.0, r * 2.0)
            }
            AnnotationTool::Line | AnnotationTool::Arrow => {
                let margin = self.stroke_width() * 3.0;
                self.curve().map_or_else(|| self.rect(), |curve| curve.bounds()).inset(-margin, -margin)
            }
            AnnotationTool::Cursor => self.cursor.as_ref().map_or(CGRect::ZERO, |cursor| cursor.frame_at(self.start)),
            _ => self.rect(),
        }
    }

    /// The smallest rectangle around the points of a freehand stroke.
    fn path_bounds(&self) -> CGRect {
        let Some(&first) = self.points.first() else { return CGRect::ZERO };
        self.points.iter().fold(point_rect(first), |r, &p| r.union(point_rect(p)))
    }

    pub fn hit_test(&self, p: CGPoint) -> bool {
        let tolerance = self.stroke_width().max(6.0);
        match self.tool {
            AnnotationTool::Line | AnnotationTool::Arrow => {
                let distance = match self.curve() {
                    Some(curve) => curve.distance_to(p),
                    None => p.distance_to_segment(self.start, self.end),
                };
                distance <= tolerance
            }
            AnnotationTool::Pen | AnnotationTool::Highlighter => {
                let tolerance = if self.tool == AnnotationTool::Highlighter {
                    tolerance.max(self.stroke_width() * 2.0)
                } else {
                    tolerance
                };
                match self.points[..] {
                    [only] => p.distance(only) <= tolerance,
                    _ => self.points.windows(2).any(|w| p.distance_to_segment(w[0], w[1]) <= tolerance),
                }
            }
            AnnotationTool::Rectangle | AnnotationTool::Ellipse => {
                let r = self.rect();
                if !r.inset(-tolerance, -tolerance).contains(p) {
                    return false;
                }
                let inner = r.inset(tolerance, tolerance);
                self.filled || inner.is_empty_rect() || !inner.contains(p)
            }
            _ => self.bounds().contains(p),
        }
    }

    pub fn offset(&mut self, by: Vector) {
        for p in [&mut self.start, &mut self.end].into_iter().chain(&mut self.points) {
            p.x += by.dx;
            p.y += by.dy;
        }
    }

    /// Whether the annotation is big enough to keep after the mouse is released.
    pub fn is_meaningful(&self) -> bool {
        match self.tool {
            AnnotationTool::Pen | AnnotationTool::Highlighter => self.points.len() > 1,
            AnnotationTool::Text => !self.text.is_empty(),
            AnnotationTool::Counter | AnnotationTool::Cursor => true,
            AnnotationTool::Line | AnnotationTool::Arrow => self.start.distance(self.end) > 3.0,
            _ => self.rect().width() > 3.0 && self.rect().height() > 3.0,
        }
    }

    /// The handles the annotation shows while selected. Text and step counters are sized by the size slider, and the
    /// mouse pointer has one size.
    pub fn handles(&self) -> &'static [Handle] {
        match self.tool {
            AnnotationTool::Line | AnnotationTool::Arrow => &[Handle::Start, Handle::End, Handle::Bend],
            AnnotationTool::Rectangle
            | AnnotationTool::Ellipse
            | AnnotationTool::Spotlight
            | AnnotationTool::Pixelate
            | AnnotationTool::Blur
            | AnnotationTool::SmartEraser
            | AnnotationTool::Pen
            | AnnotationTool::Highlighter => &[
                Handle::Box(RectHandle::TopLeft),
                Handle::Box(RectHandle::Top),
                Handle::Box(RectHandle::TopRight),
                Handle::Box(RectHandle::Right),
                Handle::Box(RectHandle::BottomRight),
                Handle::Box(RectHandle::Bottom),
                Handle::Box(RectHandle::BottomLeft),
                Handle::Box(RectHandle::Left),
            ],
            AnnotationTool::Select | AnnotationTool::Text | AnnotationTool::Counter | AnnotationTool::Cursor => &[],
        }
    }

    /// Shift while drawing or reshaping: a line or arrow keeps to 45° steps around `from`, any other shape becomes a
    /// square.
    pub fn constrained(from: CGPoint, to: CGPoint, tool: AnnotationTool) -> CGPoint {
        let (dx, dy) = (to.x - from.x, to.y - from.y);
        match tool {
            AnnotationTool::Line | AnnotationTool::Arrow => {
                let angle = (dy.atan2(dx) / FRAC_PI_4).round() * FRAC_PI_4;
                let length = dx.hypot(dy);
                CGPoint { x: from.x + angle.cos() * length, y: from.y + angle.sin() * length }
            }
            _ => {
                let side = dx.abs().max(dy.abs());
                CGPoint {
                    x: from.x + if dx < 0.0 { -side } else { side },
                    y: from.y + if dy < 0.0 { -side } else { side },
                }
            }
        }
    }

    /// The annotation after `handle` is dragged by `by`. `constrained` (Shift) keeps a line or arrow on 45° steps and a
    /// box that is resized from a corner in proportion.
    pub fn dragging(&self, handle: Handle, by: Vector, constrained: bool) -> Annotation {
        let mut a = self.clone();
        let (start, end) = (self.start, self.end);
        match handle {
            Handle::Start => {
                let p = CGPoint { x: start.x + by.dx, y: start.y + by.dy };
                a.start = if constrained { Self::constrained(end, p, self.tool) } else { p };
            }
            Handle::End => {
                let p = CGPoint { x: end.x + by.dx, y: end.y + by.dy };
                a.end = if constrained { Self::constrained(start, p, self.tool) } else { p };
            }
            Handle::Bend => {
                let v = Vector::new(end.x - start.x, end.y - start.y);
                let length2 = v.dx * v.dx + v.dy * v.dy;
                if length2 > 0.0 {
                    // The dragged middle relative to the middle of the straight line, then in units of `v`.
                    let from = self.bend_point();
                    let w =
                        Vector::new(from.x + by.dx - (start.x + end.x) / 2.0, from.y + by.dy - (start.y + end.y) / 2.0);
                    let across = (v.dx * w.dy - v.dy * w.dx) / length2;
                    // Within a few points of the straight line the arrow snaps back to straight.
                    a.bend = if across.abs() * length2.sqrt() <= 4.0 {
                        Vector::ZERO
                    } else {
                        Vector::new((v.dx * w.dx + v.dy * w.dy) / length2, across)
                    };
                }
            }
            Handle::Box(handle) => {
                let frame = if self.tool.is_freehand() { self.path_bounds() } else { self.rect() };
                let (width, height) = (frame.width(), frame.height());
                let (edge_x, edge_y) = handle.edges();
                let mut p = handle.point_on(frame);
                p.x += by.dx;
                p.y += by.dy;
                if constrained && edge_x != 0 && edge_y != 0 && width > 0.0 && height > 0.0 {
                    // Both sides scale by the larger of the two factors, measured from the opposite corner.
                    let anchor = CGPoint {
                        x: if edge_x < 0 { frame.max_x() } else { frame.min_x() },
                        y: if edge_y < 0 { frame.max_y() } else { frame.min_y() },
                    };
                    let (dx, dy) = (p.x - anchor.x, p.y - anchor.y);
                    let f = (dx.abs() / width).max(dy.abs() / height);
                    p = CGPoint {
                        x: anchor.x + if dx < 0.0 { -f } else { f } * width,
                        y: anchor.y + if dy < 0.0 { -f } else { f } * height,
                    };
                }
                let (c0, c1) = handle.drag_corners(frame, p);
                if self.tool.is_freehand() {
                    // The stroke scales from the old box into the new one. Along a side without length (a perfectly
                    // straight stroke) there is nothing to scale, and the stroke stays where it is.
                    let (fx, ox) = if width > 0.0 { ((c1.x - c0.x) / width, c0.x) } else { (1.0, frame.min_x()) };
                    let (fy, oy) = if height > 0.0 { ((c1.y - c0.y) / height, c0.y) } else { (1.0, frame.min_y()) };
                    for q in &mut a.points {
                        q.x = ox + (q.x - frame.min_x()) * fx;
                        q.y = oy + (q.y - frame.min_y()) * fy;
                    }
                } else {
                    a.start = c0;
                    a.end = c1;
                }
            }
        }
        a
    }
}

/// A corner or edge that a rectangle is resized from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RectHandle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

impl RectHandle {
    pub const ALL: [RectHandle; 8] = [
        RectHandle::TopLeft,
        RectHandle::Top,
        RectHandle::TopRight,
        RectHandle::Right,
        RectHandle::BottomRight,
        RectHandle::Bottom,
        RectHandle::BottomLeft,
        RectHandle::Left,
    ];

    /// The edges the handle moves: -1 is the left or top one, 1 the right or bottom one, 0 neither.
    pub fn edges(self) -> (i32, i32) {
        match self {
            RectHandle::TopLeft => (-1, -1),
            RectHandle::Top => (0, -1),
            RectHandle::TopRight => (1, -1),
            RectHandle::Right => (1, 0),
            RectHandle::BottomRight => (1, 1),
            RectHandle::Bottom => (0, 1),
            RectHandle::BottomLeft => (-1, 1),
            RectHandle::Left => (-1, 0),
        }
    }

    pub fn point_on(self, r: CGRect) -> CGPoint {
        let (x, y) = self.edges();
        CGPoint {
            x: match x {
                -1 => r.min_x(),
                1 => r.max_x(),
                _ => r.mid_x(),
            },
            y: match y {
                -1 => r.min_y(),
                1 => r.max_y(),
                _ => r.mid_y(),
            },
        }
    }

    /// The top-left and bottom-right corners of `r` after the handle is dragged to `p`. They are not put back in order,
    /// so a drag past the opposite edge mirrors the rectangle.
    pub fn drag_corners(self, r: CGRect, p: CGPoint) -> (CGPoint, CGPoint) {
        let mut a = CGPoint { x: r.min_x(), y: r.min_y() };
        let mut b = CGPoint { x: r.max_x(), y: r.max_y() };
        let (x, y) = self.edges();
        match x {
            -1 => a.x = p.x,
            1 => b.x = p.x,
            _ => {}
        }
        match y {
            -1 => a.y = p.y,
            1 => b.y = p.y,
            _ => {}
        }
        (a, b)
    }
}

/// A point on a selected annotation that reshapes it when dragged.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Handle {
    Start,
    End,
    /// The middle of a line or an arrow's shaft: bends it.
    Bend,
    Box(RectHandle),
}

/// A quadratic Bézier curve: a bent line or the shaft of a bent arrow.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct QuadCurve {
    pub start: CGPoint,
    pub control: CGPoint,
    pub end: CGPoint,
}

impl QuadCurve {
    /// The number of straight pieces the curve is measured in.
    const PIECES: u32 = 32;

    /// The curve from `start` to `end` that passes through `mid` halfway.
    pub fn through(start: CGPoint, mid: CGPoint, end: CGPoint) -> Self {
        let control = CGPoint { x: 2.0 * mid.x - (start.x + end.x) / 2.0, y: 2.0 * mid.y - (start.y + end.y) / 2.0 };
        QuadCurve { start, control, end }
    }

    pub fn point_at(&self, t: f64) -> CGPoint {
        let u = 1.0 - t;
        CGPoint {
            x: u * u * self.start.x + 2.0 * u * t * self.control.x + t * t * self.end.x,
            y: u * u * self.start.y + 2.0 * u * t * self.control.y + t * t * self.end.y,
        }
    }

    /// The part of the curve before `t`, which is a quadratic curve too.
    pub fn prefix(&self, t: f64) -> QuadCurve {
        let (start, control) = (self.start, self.control);
        QuadCurve {
            start,
            control: CGPoint { x: start.x + (control.x - start.x) * t, y: start.y + (control.y - start.y) * t },
            end: self.point_at(t),
        }
    }

    /// The ends of each straight piece, from the start of the curve to its end.
    fn pieces(&self) -> impl Iterator<Item = (CGPoint, CGPoint)> {
        let mut a = self.start;
        (1..=Self::PIECES).map(move |i| {
            let b = self.point_at(f64::from(i) / f64::from(Self::PIECES));
            (std::mem::replace(&mut a, b), b)
        })
    }

    pub fn length(&self) -> f64 {
        self.pieces().map(|(a, b)| a.distance(b)).sum()
    }

    pub fn distance_to(&self, p: CGPoint) -> f64 {
        self.pieces().map(|(a, b)| p.distance_to_segment(a, b)).fold(f64::INFINITY, f64::min)
    }

    /// The smallest rectangle around the curve.
    pub fn bounds(&self) -> CGRect {
        let (start, control, end) = (self.start, self.control, self.end);
        let mut r = CGRect::from_corners(start, end);
        // The curve leaves the box around its two ends only where x or y turns around.
        for (a, b, c) in [(start.x, control.x, end.x), (start.y, control.y, end.y)] {
            let d = a - 2.0 * b + c;
            if d == 0.0 {
                continue;
            }
            let t = (a - b) / d;
            if t > 0.0 && t < 1.0 {
                r = r.union(point_rect(self.point_at(t)));
            }
        }
        r
    }

    /// Where the curve is `d` away from its end, as the parameter of the first such point walking back from the end; 0
    /// when all of the curve is nearer than that.
    pub fn parameter_from_end(&self, d: f64) -> f64 {
        if d <= 0.0 {
            return 1.0;
        }
        let pieces = f64::from(Self::PIECES);
        // The distance one piece closer to the end.
        let mut nearer = 0.0;
        for i in (0..Self::PIECES).rev() {
            let t = f64::from(i) / pieces;
            let distance = self.point_at(t).distance(self.end);
            if distance >= d {
                return t + (distance - d) / (distance - nearer) / pieces;
            }
            nearer = distance;
        }
        0.0
    }
}

/// The rectangle without extent at `p`.
fn point_rect(p: CGPoint) -> CGRect {
    CGRect { origin: p, size: CGSize::ZERO }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AnnotatorAction {
    Done,
    Copy,
    SaveAs,
    Pin,
    Ocr,
    Cancel,
}
