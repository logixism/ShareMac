//! Glass panel with a QR code for a link, so a phone can pick up what was just uploaded.

use std::cell::{OnceCell, RefCell};
use std::ptr;
use std::rc::Rc;

use objc2::MainThreadMarker;
use objc2::rc::{Retained, Weak};
use objc2_app_kit::{NSButton, NSColor, NSLineBreakMode, NSTextView, NSView};
use objc2_core_foundation::CFType;
use objc2_core_graphics::CGImage;
use objc2_core_image::{CIContext, CIFilter};
use objc2_foundation::{NSData, NSObjectNSKeyValueCoding, NSString, ns_string};
use objc2_quartz_core::{kCACornerCurveContinuous, kCAFilterNearest};

use super::hud::{self, HudOptions};
use super::kit::Action;
use super::kit::controls::{
    ButtonSpec, ButtonStyle, Design, Font, HAlign, Ink, Insets, Weight, button, fix_size, hstack, padded, spacer,
    symbol_label, vstack,
};
use super::kit::glass::{Corner, glass};
use super::kit::panel::GlassPanel;
use crate::core::clipboard;
use crate::platform::geometry::{RectExt, screen_with_mouse};
use crate::platform::graphics::Color;
use crate::platform::{CGPoint, CGSize, Image, mtm};

const WIDTH: f64 = 248.0;

thread_local! {
    static PANELS: RefCell<Vec<Retained<GlassPanel>>> = const { RefCell::new(Vec::new()) };
}

pub fn show(link: &str) {
    let Some(code) = code_image(link) else {
        hud::show("That link is too long for a QR code", "qrcode", HudOptions::default());
        return;
    };
    let Some(screen) = screen_with_mouse() else { return };
    let mtm = mtm();
    let slot: Rc<OnceCell<Weak<GlassPanel>>> = Rc::default();
    let close: Action = {
        let slot = slot.clone();
        Rc::new(move || {
            if let Some(panel) = slot.get().and_then(Weak::load) {
                dismiss(panel);
            }
        })
    };
    let panel = GlassPanel::new(mtm, &content(mtm, link, &code, close.clone()), true);
    slot.get_or_init(|| Weak::from_retained(&panel));
    panel.set_on_escape(close);
    let visible = screen.visibleFrame();
    let size = panel.frame().size;
    panel.setFrameOrigin(CGPoint::new(visible.mid_x() - size.width / 2.0, visible.mid_y() - size.height / 2.0));
    PANELS.with_borrow_mut(|panels| panels.push(panel.clone()));
    panel.fade_in();
}

fn dismiss(panel: Retained<GlassPanel>) {
    let closed = panel.clone();
    panel.fade_out(move || {
        let removed = PANELS.with_borrow_mut(|panels| {
            let index = panels.iter().position(|panel| ptr::eq(&**panel, &*closed))?;
            Some(panels.remove(index))
        });
        drop(removed);
    });
}

/// One pixel per module; the view scales it up without smoothing.
fn code_image(text: &str) -> Option<Image> {
    // SAFETY: the filter exists on every supported system, and each key gets a value of the type it documents.
    unsafe {
        let filter = CIFilter::filterWithName(ns_string!("CIQRCodeGenerator"))?;
        filter.setValue_forKey(Some(&NSData::with_bytes(text.as_bytes())), ns_string!("inputMessage"));
        filter.setValue_forKey(Some(ns_string!("M")), ns_string!("inputCorrectionLevel"));
        let output = filter.outputImage()?;
        CIContext::context().createCGImage_fromRect(&output, output.extent()).map(Image::from)
    }
}

fn content(mtm: MainThreadMarker, link: &str, code: &CGImage, close: Action) -> Retained<NSView> {
    let close_button = button(
        mtm,
        ButtonSpec {
            label_size: Some((16.0, 16.0)),
            key: "\u{1b}",
            ..ButtonSpec::icon("xmark", "", ButtonStyle::Glass, close)
        },
    );
    let title = symbol_label(mtm, "qrcode", "QR Code", Font::HEADLINE, Ink::Primary);
    let header = hstack(mtm, 8.0, &[&title, &spacer(mtm), &close_button]);
    fix_size(&header, Some(WIDTH), None);

    let column = vstack(
        mtm,
        12.0,
        HAlign::Center,
        &[&header, &code_card(mtm, code), &link_text(mtm, link), &copy_button(mtm, link)],
    );
    let surface = glass(mtm, &padded(mtm, &column, Insets::all(18.0)), Corner::Radius(28.0), None);
    padded(mtm, &surface, Insets::all(20.0))
}

fn code_card(mtm: MainThreadMarker, code: &CGImage) -> Retained<NSView> {
    let view = NSView::new(mtm);
    fix_size(&view, Some(220.0), Some(220.0));
    view.setWantsLayer(true);
    if let Some(layer) = view.layer() {
        let contents: &CFType = code;
        // SAFETY: a CGImage is a valid value for the contents, and the constant is immutable.
        unsafe {
            layer.setContents(Some(contents.as_ref()));
            layer.setMagnificationFilter(kCAFilterNearest);
        }
    }
    let card = padded(mtm, &view, Insets::all(14.0));
    card.setWantsLayer(true);
    if let Some(layer) = card.layer() {
        layer.setBackgroundColor(Some(&Color::WHITE.cg()));
        layer.setCornerRadius(14.0);
        // SAFETY: the constant is immutable.
        layer.setCornerCurve(unsafe { kCACornerCurveContinuous });
    }
    card
}

/// The link on at most two lines, without its middle when it is longer. Copying the selection still gives all of it.
fn link_text(mtm: MainThreadMarker, link: &str) -> Retained<NSTextView> {
    // A label can only truncate in the middle on a single line.
    let view = NSTextView::textViewUsingTextLayoutManager(false, mtm);
    view.setEditable(false);
    view.setSelectable(true);
    view.setRichText(false);
    view.setDrawsBackground(false);
    view.setTextContainerInset(CGSize::ZERO);
    view.setFont(Some(&Font::system(12.0, Weight::Regular).design(Design::Monospaced).ns()));
    view.setTextColor(Some(&NSColor::labelColor()));
    view.setString(&NSString::from_str(link));
    // SAFETY: plain getters; the text view keeps both objects.
    if let (Some(container), Some(layout)) = unsafe { (view.textContainer(), view.layoutManager()) } {
        container.setWidthTracksTextView(false);
        container.setLineFragmentPadding(0.0);
        container.setMaximumNumberOfLines(2);
        container.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
        container.setSize(CGSize::new(WIDTH, 1000.0));
        layout.ensureLayoutForTextContainer(&container);
        let used = layout.usedRectForTextContainer(&container).size;
        fix_size(&view, Some(used.width.ceil()), Some(used.height.ceil()));
    }
    view
}

fn copy_button(mtm: MainThreadMarker, link: &str) -> Retained<NSButton> {
    let link = link.to_owned();
    let slot: Rc<OnceCell<Weak<NSButton>>> = Rc::default();
    let own = slot.clone();
    let copy = Rc::new(move || {
        clipboard::copy_text(&link);
        if let Some(button) = own.get().and_then(Weak::load) {
            button.setTitle(ns_string!("Copied"));
        }
    });
    let spec = ButtonSpec { symbol: Some("doc.on.doc"), ..ButtonSpec::text("Copy Link", ButtonStyle::Prominent, copy) };
    let button = button(mtm, spec);
    slot.get_or_init(|| Weak::from_retained(&button));
    button
}
