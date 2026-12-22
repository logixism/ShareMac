//! Small transient glass messages ("Copied to clipboard").

use std::cell::{Cell, RefCell};
use std::time::Duration;

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSBox, NSBoxType, NSColor, NSProgressIndicator, NSProgressIndicatorStyle, NSScreen, NSStatusWindowLevel,
    NSTitlePosition, NSView,
};

use super::kit::controls::{Font, Ink, Insets, Weight, fix_size, hstack, padded, symbol, wrapping_label};
use super::kit::glass::{Corner, glass};
use super::kit::panel::GlassPanel;
use crate::platform::geometry::{RectExt, screen_with_mouse};
use crate::platform::graphics::Color;
use crate::platform::task::{self, Task};
use crate::platform::{CGPoint, mtm};

#[derive(Clone, Copy, Debug)]
pub struct HudOptions {
    /// Shown instead of the symbol.
    pub swatch: Option<Color>,
    /// Seconds until the message goes away.
    pub duration: f64,
}

impl Default for HudOptions {
    fn default() -> Self {
        HudOptions { swatch: None, duration: 1.6 }
    }
}

/// The message on screen.
struct Current {
    id: u64,
    panel: Retained<GlassPanel>,
    meter: Option<Retained<NSProgressIndicator>>,
    /// Hides the message when its time is up.
    timer: Option<Task>,
}

thread_local! {
    static CURRENT: RefCell<Option<Current>> = const { RefCell::new(None) };
    static NEXT_ID: Cell<u64> = const { Cell::new(0) };
}

/// Takes the message off the books and stops its timer; the panel is still on screen.
fn take_current() -> Option<Retained<GlassPanel>> {
    let current = CURRENT.take()?;
    if let Some(timer) = current.timer {
        timer.cancel();
    }
    Some(current.panel)
}

pub fn show(text: &str, symbol_name: &str, options: HudOptions) {
    let mtm = mtm();
    match options.swatch {
        Some(color) => present(mtm, &swatch(mtm, color), text, None, Some(options.duration)),
        None => present(mtm, &tinted_symbol(mtm, symbol_name), text, None, Some(options.duration)),
    };
}

/// Shows `text` with a progress bar and returns the id for `set_progress`. Stays until the next message or `hide`.
pub fn show_progress(text: &str, symbol_name: &str) -> u64 {
    let mtm = mtm();
    let meter = NSProgressIndicator::new(mtm);
    meter.setStyle(NSProgressIndicatorStyle::Bar);
    meter.setIndeterminate(false);
    meter.setMinValue(0.0);
    meter.setMaxValue(1.0);
    fix_size(&meter, Some(90.0), None);
    present(mtm, &tinted_symbol(mtm, symbol_name), text, Some(meter), None)
}

/// Moves the bar of a progress message (0...1); ignored when that message is no longer on screen.
pub fn set_progress(id: u64, fraction: f64) {
    let meter = CURRENT
        .with_borrow(|current| current.as_ref().filter(|current| current.id == id).and_then(|c| c.meter.clone()));
    if let Some(meter) = meter {
        meter.setDoubleValue(fraction);
    }
}

pub fn hide() {
    if let Some(panel) = take_current() {
        panel.fade_out(|| {});
    }
}

/// Replaces the message on screen and returns the id of the new one.
fn present(
    mtm: MainThreadMarker,
    icon: &NSView,
    text: &str,
    meter: Option<Retained<NSProgressIndicator>>,
    duration: Option<f64>,
) -> u64 {
    let id = NEXT_ID.get();
    NEXT_ID.set(id + 1);
    let Some(screen) = screen_with_mouse().or_else(|| NSScreen::screens(mtm).firstObject()) else { return id };
    if let Some(old) = take_current() {
        old.orderOut(None);
    }

    let label = wrapping_label(mtm, text, Font::system(14.0, Weight::Medium), Ink::Primary, 420.0, 3);
    let row = match &meter {
        Some(meter) => hstack(mtm, 10.0, &[icon, &label, meter]),
        None => hstack(mtm, 10.0, &[icon, &label]),
    };
    let capsule = glass(mtm, &padded(mtm, &row, Insets::symmetric(18.0, 12.0)), Corner::Capsule, None);
    let panel = GlassPanel::new(mtm, &padded(mtm, &capsule, Insets::all(16.0)), false);
    panel.setIgnoresMouseEvents(true);
    panel.setLevel(NSStatusWindowLevel);
    let visible = screen.visibleFrame();
    panel.setFrameOrigin(CGPoint { x: visible.mid_x() - panel.frame().width() / 2.0, y: visible.min_y() + 60.0 });
    panel.fade_in();

    let timer = duration.map(|seconds| task::after_main(Duration::from_secs_f64(seconds), hide));
    CURRENT.set(Some(Current { id, panel, meter, timer }));
    id
}

fn tinted_symbol(mtm: MainThreadMarker, name: &str) -> Retained<NSView> {
    symbol(mtm, name, 16.0, Weight::Semibold, Ink::Tint).into_super().into_super()
}

fn swatch(mtm: MainThreadMarker, color: Color) -> Retained<NSView> {
    let square = NSBox::new(mtm);
    square.setBoxType(NSBoxType::Custom);
    square.setTitlePosition(NSTitlePosition::NoTitle);
    square.setCornerRadius(5.0);
    square.setFillColor(&color.ns());
    square.setBorderColor(&NSColor::labelColor().colorWithAlphaComponent(0.2));
    square.setBorderWidth(1.0);
    fix_size(&square, Some(20.0), Some(20.0));
    square.into_super()
}
