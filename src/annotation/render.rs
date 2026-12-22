//! Draws annotations with CoreGraphics.

use std::f64::consts::PI;
use std::ptr;

use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSFont, NSFontAttributeName, NSFontWeightBold, NSForegroundColorAttributeName, NSStringDrawing,
    NSStrokeColorAttributeName, NSStrokeWidthAttributeName,
};
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{
    CGBlendMode, CGContext, CGInterpolationQuality, CGLineCap, CGLineJoin, CGPath, CGPathDrawingMode,
};
use objc2_foundation::{NSAttributedStringKey, NSDictionary, NSNumber, NSString};

use super::annotation::{Annotation, AnnotationTool, QuadCurve};
use crate::platform::geometry::{PointExt, RectExt, rect};
use crate::platform::graphics::{Color, draw_flipped};
use crate::platform::{CGPoint, CGRect, CGSize};

/// Draws annotations into a context whose y axis points down (the current `NSGraphicsContext` must match `ctx`).
/// `area` bounds spotlight dimming.
pub fn draw(items: &[Annotation], ctx: &CGContext, area: CGRect) {
    for a in items.iter().filter(|a| a.tool.edits_image()) {
        if a.tool.is_effect() {
            draw_effect(a, ctx);
        } else {
            draw_item(a, ctx);
        }
    }
    draw_spotlights(items, ctx, area);
    for a in items {
        if !a.tool.edits_image() && !matches!(a.tool, AnnotationTool::Spotlight | AnnotationTool::Cursor) {
            draw_item(a, ctx);
        }
    }
    // The pointer sits on top of everything, as it did on screen.
    for a in items.iter().filter(|a| a.tool == AnnotationTool::Cursor) {
        draw_item(a, ctx);
    }
}

/// Dims `area` except for the spotlights, if there are any.
fn draw_spotlights(items: &[Annotation], ctx: &CGContext, area: CGRect) {
    let mut spots = items.iter().filter(|a| a.tool == AnnotationTool::Spotlight).peekable();
    if spots.peek().is_none() {
        return;
    }
    let c = Some(ctx);
    CGContext::save_g_state(c);
    CGContext::add_rect(c, area);
    for spot in spots {
        CGContext::add_path(c, Some(&rounded_rect(spot.rect(), 8.0)));
    }
    CGContext::set_fill_color_with_color(c, Some(&Color::BLACK.with_alpha(0.55).cg()));
    CGContext::eo_fill_path(c);
    CGContext::restore_g_state(c);
}

/// A rectangle with corners of `radius`, less where a side is too short for that.
fn rounded_rect(r: CGRect, radius: f64) -> CFRetained<CGPath> {
    // SAFETY: a null transform stands for the identity.
    unsafe { CGPath::with_rounded_rect(r, radius.min(r.width() / 2.0), radius.min(r.height() / 2.0), ptr::null()) }
}

fn draw_effect(a: &Annotation, ctx: &CGContext) {
    let r = a.rect();
    if let Some(image) = &a.effect_image {
        draw_flipped(ctx, image, r);
        return;
    }
    let c = Some(ctx);
    let dashes = [4.0, 4.0];
    CGContext::save_g_state(c);
    CGContext::set_fill_color_with_color(c, Some(&Color::rgb(0.5, 0.5, 0.5).with_alpha(0.35).cg()));
    CGContext::fill_rect(c, r);
    CGContext::set_stroke_color_with_color(c, Some(&Color::WHITE.with_alpha(0.8).cg()));
    // SAFETY: the pointer and the count describe `dashes`, which CoreGraphics copies.
    unsafe { CGContext::set_line_dash(c, 0.0, dashes.as_ptr(), dashes.len()) };
    CGContext::stroke_rect_with_width(c, r, 1.0);
    CGContext::restore_g_state(c);
}

fn apply_shadow(ctx: &CGContext) {
    let offset = CGSize { width: 0.0, height: 1.0 };
    CGContext::set_shadow_with_color(Some(ctx), offset, 3.0, Some(&Color::BLACK.with_alpha(0.35).cg()));
}

fn move_to(ctx: &CGContext, p: CGPoint) {
    CGContext::move_to_point(Some(ctx), p.x, p.y);
}

fn line_to(ctx: &CGContext, p: CGPoint) {
    CGContext::add_line_to_point(Some(ctx), p.x, p.y);
}

fn quad_curve_to(ctx: &CGContext, control: CGPoint, end: CGPoint) {
    CGContext::add_quad_curve_to_point(Some(ctx), control.x, control.y, end.x, end.y);
}

fn fill_or_stroke(ctx: &CGContext, fill: bool) {
    if fill {
        CGContext::fill_path(Some(ctx));
    } else {
        CGContext::stroke_path(Some(ctx));
    }
}

fn draw_item(a: &Annotation, ctx: &CGContext) {
    let c = Some(ctx);
    CGContext::save_g_state(c);
    let color = a.color.cg();
    CGContext::set_stroke_color_with_color(c, Some(&color));
    CGContext::set_fill_color_with_color(c, Some(&color));
    CGContext::set_line_width(c, a.stroke_width());
    CGContext::set_line_cap(c, CGLineCap::Round);
    CGContext::set_line_join(c, CGLineJoin::Round);

    match a.tool {
        AnnotationTool::Rectangle => {
            apply_shadow(ctx);
            CGContext::add_path(c, Some(&rounded_rect(a.rect(), 3.0)));
            fill_or_stroke(ctx, a.filled);
        }
        AnnotationTool::Ellipse => {
            apply_shadow(ctx);
            CGContext::add_ellipse_in_rect(c, a.rect());
            fill_or_stroke(ctx, a.filled);
        }
        AnnotationTool::Line => {
            apply_shadow(ctx);
            move_to(ctx, a.start);
            match a.curve() {
                Some(curve) => quad_curve_to(ctx, curve.control, a.end),
                None => line_to(ctx, a.end),
            }
            CGContext::stroke_path(c);
        }
        AnnotationTool::Arrow => {
            apply_shadow(ctx);
            draw_arrow(ctx, a.start, a.end, a.curve(), a.stroke_width(), a.filled);
        }
        AnnotationTool::Pen => {
            apply_shadow(ctx);
            add_smooth_path(ctx, &a.points);
            CGContext::stroke_path(c);
        }
        AnnotationTool::Highlighter => {
            CGContext::set_blend_mode(c, CGBlendMode::Multiply);
            CGContext::set_stroke_color_with_color(c, Some(&a.color.with_alpha(0.45).cg()));
            CGContext::set_line_width(c, (a.stroke_width() * 4.0).max(12.0));
            CGContext::set_line_cap(c, CGLineCap::Square);
            add_smooth_path(ctx, &a.points);
            CGContext::stroke_path(c);
        }
        AnnotationTool::Text => draw_text(a, ctx),
        AnnotationTool::Counter => draw_counter(a, ctx),
        AnnotationTool::SmartEraser => {
            // Hard edges: antialiasing would blend the erased content back in along the border.
            CGContext::set_should_antialias(c, false);
            CGContext::fill_rect(c, a.rect());
        }
        AnnotationTool::Cursor => {
            if let Some(cursor) = &a.cursor {
                CGContext::set_interpolation_quality(c, CGInterpolationQuality::High);
                draw_flipped(ctx, &cursor.image, cursor.frame_at(a.start));
            }
        }
        AnnotationTool::Select | AnnotationTool::Spotlight | AnnotationTool::Pixelate | AnnotationTool::Blur => {}
    }
    CGContext::restore_g_state(c);
}

fn draw_counter(a: &Annotation, ctx: &CGContext) {
    let c = Some(ctx);
    let r = a.counter_radius();
    let circle = rect(a.start.x - r, a.start.y - r, r * 2.0, r * 2.0);
    apply_shadow(ctx);
    CGContext::fill_ellipse_in_rect(c, circle);
    CGContext::set_shadow(c, CGSize::ZERO, 0.0);
    CGContext::set_stroke_color_with_color(c, Some(&Color::WHITE.cg()));
    CGContext::set_line_width(c, (r * 0.1).max(1.5));
    CGContext::stroke_ellipse_in_rect(c, circle.inset(r * 0.05, r * 0.05));

    let color = a.color.contrasting_text().ns();
    let text = NSString::from_str(&a.number.to_string());
    // SAFETY: AppKit's constants are valid for the life of the process, and each key gets a value of its type.
    unsafe {
        let font = NSFont::monospacedDigitSystemFontOfSize_weight(r * 1.05, NSFontWeightBold);
        let values: [&AnyObject; 2] = [&font, &color];
        let attributes = NSDictionary::from_slices(&[NSFontAttributeName, NSForegroundColorAttributeName], &values);
        let size = text.sizeWithAttributes(Some(&attributes));
        let origin = CGPoint { x: a.start.x - size.width / 2.0, y: a.start.y - size.height / 2.0 };
        text.drawAtPoint_withAttributes(origin, Some(&attributes));
    }
}

fn draw_text(a: &Annotation, ctx: &CGContext) {
    let c = Some(ctx);
    if a.filled {
        let background =
            CGRect { origin: a.start, size: a.text_size() }.inset(-Annotation::TEXT_PADDING, -Annotation::TEXT_PADDING);
        CGContext::save_g_state(c);
        if a.text_style.shadow {
            apply_shadow(ctx);
        }
        CGContext::add_path(c, Some(&rounded_rect(background, 6.0)));
        CGContext::fill_path(c);
        CGContext::restore_g_state(c);
    } else if a.text_style.shadow {
        apply_shadow(ctx);
    }
    let text = NSString::from_str(&a.text);
    let fill = a.text_attributes();
    if !a.text_style.outline {
        draw_string(&text, a.start, &fill);
        return;
    }
    // A stroke-only pass under the fill: the fill covers the stroke's inner half, leaving an outline outside the
    // glyphs. One transparency layer so the shadow is cast by the outlined text as a whole.
    let font = a.text_font();
    let foreground = a.text_color();
    let foreground_color = foreground.ns();
    let outline_color = foreground.outline().ns();
    // In percent of the font size.
    let outline_width = NSNumber::new_f64(a.text_outline_width() * 2.0 / a.font_size() * 100.0);
    let values: [&AnyObject; 4] = [&font, &foreground_color, &outline_color, &outline_width];
    // SAFETY: AppKit's constants are valid for the life of the process.
    let keys = unsafe {
        [NSFontAttributeName, NSForegroundColorAttributeName, NSStrokeColorAttributeName, NSStrokeWidthAttributeName]
    };
    let stroke = NSDictionary::from_slices(&keys, &values);
    begin_layer(ctx);
    draw_string(&text, a.start, &stroke);
    draw_string(&text, a.start, &fill);
    CGContext::end_transparency_layer(c);
}

fn draw_string(text: &NSString, at: CGPoint, attributes: &NSDictionary<NSAttributedStringKey, AnyObject>) {
    // SAFETY: every caller stores values of the type their key asks for.
    unsafe { text.drawAtPoint_withAttributes(at, Some(attributes)) };
}

fn begin_layer(ctx: &CGContext) {
    // SAFETY: there is no auxiliary dictionary whose types could be wrong.
    unsafe { CGContext::begin_transparency_layer(Some(ctx), None) };
}

/// `curve` is the shaft of a bent arrow from `start` to `end`; a straight one has none.
pub fn draw_arrow(ctx: &CGContext, start: CGPoint, end: CGPoint, curve: Option<QuadCurve>, width: f64, filled: bool) {
    let c = Some(ctx);
    let length = curve.map_or_else(|| start.distance(end), |curve| curve.length());
    let head_length = (width * 4.5).max(14.0).min(length * 0.9);
    // The shaft of a solid arrow stops this far from the tip, inside the head.
    let neck = head_length * 0.85;
    // A curved shaft is cut where it gets that close, and the head points along the line from there to the tip, so
    // that it sits squarely on the end of the shaft however tight the curve is.
    let shaft = curve.map(|curve| curve.prefix(curve.parameter_from_end(neck)));
    let base = shaft.map_or(start, |shaft| shaft.end);
    let angle = (end.y - base.y).atan2(end.x - base.x);
    let behind_tip =
        |angle: f64, distance: f64| CGPoint { x: end.x - angle.cos() * distance, y: end.y - angle.sin() * distance };
    let spread = PI / 7.0;
    let left = behind_tip(angle - spread, head_length);
    let right = behind_tip(angle + spread, head_length);
    if !filled {
        // Open head: the shaft runs to the tip and the barbs are stroked, all in one path (one shadow).
        move_to(ctx, start);
        match curve {
            Some(curve) => quad_curve_to(ctx, curve.control, end),
            None => line_to(ctx, end),
        }
        move_to(ctx, left);
        line_to(ctx, end);
        line_to(ctx, right);
        CGContext::stroke_path(c);
        return;
    }
    // Shaft and head (fill + stroke) are separate draws; composite them as one layer so the
    // shadow is cast once by the whole arrow instead of each part shadowing onto the others.
    begin_layer(ctx);
    move_to(ctx, start);
    match shaft {
        Some(shaft) => quad_curve_to(ctx, shaft.control, shaft.end),
        None => line_to(ctx, behind_tip(angle, neck)),
    }
    CGContext::stroke_path(c);
    move_to(ctx, end);
    line_to(ctx, left);
    line_to(ctx, right);
    CGContext::close_path(c);
    CGContext::set_line_width(c, (width * 0.5).max(1.0));
    CGContext::draw_path(c, CGPathDrawingMode::FillStroke);
    CGContext::end_transparency_layer(c);
}

/// Adds a freehand stroke to the current path, with curves through the middles between its points.
fn add_smooth_path(ctx: &CGContext, points: &[CGPoint]) {
    match points {
        [] => {}
        [only] => {
            move_to(ctx, *only);
            line_to(ctx, *only);
        }
        [first, rest @ .., last] => {
            move_to(ctx, *first);
            let next = rest.iter().skip(1).chain([last]);
            for (p, q) in rest.iter().zip(next) {
                quad_curve_to(ctx, *p, CGPoint { x: (p.x + q.x) / 2.0, y: (p.y + q.y) / 2.0 });
            }
            line_to(ctx, *last);
        }
    }
}
