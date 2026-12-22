//! Colors and CoreGraphics helpers.

use std::ptr;

use objc2::rc::Retained;
use objc2_app_kit::{NSColor, NSGraphicsContext};
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColor, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo,
    kCGColorSpaceSRGB,
};

use super::geometry::{RectExt, rect};
use super::{CGPoint, CGRect, Image};

/// An sRGB color.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Color {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

impl Color {
    pub const WHITE: Color = Color::rgb(1.0, 1.0, 1.0);
    pub const BLACK: Color = Color::rgb(0.0, 0.0, 0.0);

    pub const fn rgb(r: f64, g: f64, b: f64) -> Self {
        Color { r, g, b, a: 1.0 }
    }

    pub const fn with_alpha(self, a: f64) -> Self {
        Color { a, ..self }
    }

    pub fn ns(self) -> Retained<NSColor> {
        NSColor::colorWithSRGBRed_green_blue_alpha(self.r, self.g, self.b, self.a)
    }

    pub fn cg(self) -> CFRetained<CGColor> {
        CGColor::new_srgb(self.r, self.g, self.b, self.a)
    }

    fn luminance(self) -> f64 {
        0.299 * self.r + 0.587 * self.g + 0.114 * self.b
    }

    /// Black on light colors, white on the others.
    pub fn contrasting_text(self) -> Color {
        if self.luminance() > 0.65 { Color::BLACK } else { Color::WHITE }
    }

    /// Text outline: black around most colors, white around very dark ones.
    pub fn outline(self) -> Color {
        if self.luminance() < 0.3 { Color::WHITE } else { Color::BLACK }
    }

    /// "#RRGGBB".
    pub fn hex(self) -> String {
        let byte = |component: f64| (component * 255.0).round() as u8;
        format!("#{:02X}{:02X}{:02X}", byte(self.r), byte(self.g), byte(self.b))
    }
}

fn srgb() -> Option<CFRetained<CGColorSpace>> {
    // SAFETY: the name is a constant that CoreGraphics never changes.
    CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
}

/// An sRGB bitmap context, premultiplied-first, 32-bit little-endian.
pub fn bitmap_context(width: usize, height: usize) -> Option<CFRetained<CGContext>> {
    let space = srgb()?;
    let info = CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0;
    // SAFETY: without a buffer of ours, CoreGraphics allocates one of the right size.
    unsafe { CGBitmapContextCreate(ptr::null_mut(), width, height, 8, 0, Some(&space), info) }
}

/// The part of `image` under `rect_points`, given in top-left-origin points at `scale` pixels per point.
pub fn cropped(image: &CGImage, rect_points: CGRect, scale: f64) -> Option<Image> {
    let bounds = rect(0.0, 0.0, CGImage::width(Some(image)) as f64, CGImage::height(Some(image)) as f64);
    let pixels = rect(
        rect_points.min_x() * scale,
        rect_points.min_y() * scale,
        rect_points.width() * scale,
        rect_points.height() * scale,
    )
    .integral()
    .intersection(bounds);
    if pixels.is_empty_rect() {
        return None;
    }
    CGImage::with_image_in_rect(Some(image), pixels)
}

/// Draws an image upright in a context whose y axis points down.
pub fn draw_flipped(ctx: &CGContext, image: &CGImage, rect: CGRect) {
    let ctx = Some(ctx);
    CGContext::save_g_state(ctx);
    CGContext::translate_ctm(ctx, rect.min_x(), rect.max_y());
    CGContext::scale_ctm(ctx, 1.0, -1.0);
    CGContext::draw_image(ctx, CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: rect.size }, Some(image));
    CGContext::restore_g_state(ctx);
}

/// Runs `f` with `ctx` as the current `NSGraphicsContext`.
pub fn with_ns_context<R>(ctx: &CGContext, flipped: bool, f: impl FnOnce() -> R) -> R {
    // The class methods save and restore which context is current, along with its state.
    NSGraphicsContext::saveGraphicsState_class();
    let context = NSGraphicsContext::graphicsContextWithCGContext_flipped(ctx, flipped);
    NSGraphicsContext::setCurrentContext(Some(&context));
    let result = f();
    NSGraphicsContext::restoreGraphicsState_class();
    result
}

/// The sRGB color of one pixel (top-left origin); black outside the image.
pub fn pixel_color(image: &CGImage, x: i64, y: i64) -> Color {
    let Some(pixel) = CGImage::with_image_in_rect(Some(image), rect(x as f64, y as f64, 1.0, 1.0)) else {
        return Color::BLACK;
    };
    let mut bytes = [0u8; 4];
    if let Some(space) = srgb() {
        let info = CGImageAlphaInfo::PremultipliedLast.0;
        // SAFETY: the buffer holds the one pixel of four bytes, and the context is gone before it is read.
        let ctx = unsafe { CGBitmapContextCreate(bytes.as_mut_ptr().cast(), 1, 1, 8, 4, Some(&space), info) };
        CGContext::draw_image(ctx.as_deref(), rect(0.0, 0.0, 1.0, 1.0), Some(&pixel));
    }
    let [r, g, b, _] = bytes.map(|byte| f64::from(byte) / 255.0);
    Color::rgb(r, g, b)
}
