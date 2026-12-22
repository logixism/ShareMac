//! Glass panel showing OCR output (and any QR/barcode payloads), already copied to the clipboard.

use std::cell::{Cell, OnceCell, RefCell};
use std::ptr;
use std::rc::Rc;

use objc2::rc::{Retained, Weak};
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBox, NSBoxType, NSColor, NSEventModifierFlags, NSScrollView, NSTextView,
    NSTitlePosition, NSView,
};
use objc2_foundation::{NSString, NSURL, ns_string};

use super::kit::Action;
use super::kit::controls::{
    ButtonSpec, ButtonStyle, Design, Font, HAlign, Ink, Insets, Weight, button, fill, fix_size, hstack, label, padded,
    spacer, symbol_label, vstack, wrapping_label,
};
use super::kit::glass::{Corner, glass};
use super::kit::panel::GlassPanel;
use crate::core::clipboard;
use crate::core::recognition::Recognition;
use crate::platform::geometry::{RectExt, rect, screen_with_mouse};
use crate::platform::{CGPoint, CGRect, CGSize, activate_app, files, mtm};

const WIDTH: f64 = 460.0;
const TEXT_HEIGHT: f64 = 240.0;
const TEXT_PADDING: f64 = 8.0;
/// Between the views of a row.
const ROW_SPACING: f64 = 8.0;

thread_local! {
    static PANELS: RefCell<Vec<Retained<GlassPanel>>> = const { RefCell::new(Vec::new()) };
}

pub fn show(result: Recognition) {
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
    let text_view = (!result.text.is_empty()).then(|| ResultTextView::new(mtm, &result.text));
    let content = content(mtm, text_view.as_deref(), result.codes, close.clone());
    let panel = GlassPanel::new(mtm, &content, true);
    slot.get_or_init(|| Weak::from_retained(&panel));
    panel.set_on_escape(close);
    if let Some(text_view) = &text_view {
        panel.setInitialFirstResponder(Some(text_view));
        let panel = Weak::from_retained(&panel);
        text_view.ivars().on_empty.set(Some(Box::new(move || {
            if let Some(panel) = panel.load() {
                panel.makeFirstResponder(None);
                panel.fit_to_content();
            }
        })));
    }
    let visible = screen.visibleFrame();
    let size = panel.frame().size;
    panel.setFrameOrigin(CGPoint::new(visible.mid_x() - size.width / 2.0, visible.mid_y() - size.height / 2.0));
    PANELS.with_borrow_mut(|panels| panels.push(panel.clone()));
    activate_app();
    panel.fade_in();
    panel.makeKeyWindow();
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

fn content(
    mtm: MainThreadMarker,
    text_view: Option<&ResultTextView>,
    codes: Vec<String>,
    close: Action,
) -> Retained<NSView> {
    let close_button = button(
        mtm,
        ButtonSpec {
            label_size: Some((16.0, 16.0)),
            key: "\u{1b}",
            ..ButtonSpec::icon("xmark", "", ButtonStyle::Glass, close)
        },
    );
    let title = symbol_label(mtm, "text.viewfinder", "Recognized Text", Font::HEADLINE, Ink::Primary);
    let header = hstack(mtm, ROW_SPACING, &[&title, &spacer(mtm), &close_button]);
    let text_box = text_view.map(|text_view| text_box(mtm, text_view));
    let code_list = (!codes.is_empty()).then(|| code_list(mtm, &codes));
    let footer = footer(mtm, text_view, codes);

    let mut views: Vec<&NSView> = vec![&header];
    views.extend(text_box.as_deref());
    views.extend(code_list.as_deref());
    views.push(&footer);
    let column = vstack(mtm, 12.0, HAlign::Leading, &views);
    fix_size(&column, Some(WIDTH), None);
    let surface = glass(mtm, &padded(mtm, &column, Insets::all(18.0)), Corner::Radius(28.0), None);
    padded(mtm, &surface, Insets::all(20.0))
}

/// The text view in a scroll view, on a faint rounded background.
fn text_box(mtm: MainThreadMarker, text_view: &ResultTextView) -> Retained<NSView> {
    let background = NSBox::new(mtm);
    background.setBoxType(NSBoxType::Custom);
    background.setTitlePosition(NSTitlePosition::NoTitle);
    background.setBorderWidth(0.0);
    background.setCornerRadius(12.0);
    background.setFillColor(&NSColor::windowBackgroundColor().colorWithAlphaComponent(0.35));

    let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), text_frame());
    scroll.setDrawsBackground(false);
    scroll.setHasVerticalScroller(true);
    scroll.setAutohidesScrollers(true);
    scroll.setDocumentView(Some(text_view));

    let text_box = NSView::new(mtm);
    fix_size(&text_box, Some(WIDTH), Some(TEXT_HEIGHT));
    fill(&text_box, &background, Insets::default());
    fill(&text_box, &scroll, Insets::all(TEXT_PADDING));
    let _ = text_view.ivars().text_box.set(Weak::from_retained(&text_box));
    text_box
}

fn text_frame() -> CGRect {
    rect(0.0, 0.0, WIDTH - 2.0 * TEXT_PADDING, TEXT_HEIGHT - 2.0 * TEXT_PADDING)
}

fn code_list(mtm: MainThreadMarker, codes: &[String]) -> Retained<NSView> {
    let title = symbol_label(mtm, "qrcode", "QR & Barcodes", Font::SUBHEADLINE.weight(Weight::Semibold), Ink::Primary);
    let rows: Vec<Retained<NSView>> = codes.iter().map(|code| code_row(mtm, code)).collect();
    let mut views: Vec<&NSView> = vec![&title];
    views.extend(rows.iter().map(|row| &**row));
    vstack(mtm, 6.0, HAlign::Leading, &views).into_super()
}

fn code_row(mtm: MainThreadMarker, code: &str) -> Retained<NSView> {
    let small = |title: &str, action: Action| {
        button(mtm, ButtonSpec { small: true, ..ButtonSpec::text(title, ButtonStyle::Glass, action) })
    };
    // Codes come from anywhere, so only web addresses can be opened.
    let url = NSURL::URLWithString(&NSString::from_str(code))
        .filter(|url| url.scheme().is_some_and(|scheme| scheme.to_string().starts_with("http")));
    let open = url.map(|url| small("Open", Rc::new(move || files::open_url(&url))));
    let text = code.to_owned();
    let copy = small("Copy", Rc::new(move || clipboard::copy_text(&text)));

    let buttons = open.iter().chain([&copy]);
    let taken: f64 = buttons.map(|button| button.intrinsicContentSize().width + ROW_SPACING).sum();
    let font = Font::system(12.0, Weight::Regular).design(Design::Monospaced);
    let label = wrapping_label(mtm, code, font, Ink::Primary, (WIDTH - ROW_SPACING - taken).floor(), 2);
    label.setSelectable(true);

    let spacer = spacer(mtm);
    let mut views: Vec<&NSView> = vec![&label, &spacer];
    if let Some(open) = &open {
        views.push(open);
    }
    views.push(&copy);
    hstack(mtm, ROW_SPACING, &views).into_super()
}

fn footer(mtm: MainThreadMarker, text_view: Option<&ResultTextView>, codes: Vec<String>) -> Retained<NSView> {
    let caption = label(mtm, "Copied to clipboard automatically", Font::CAPTION, Ink::Secondary);
    let copy: Action = {
        let caption = caption.clone();
        let text_view = text_view.map(Weak::new);
        Rc::new(move || {
            let text = text_view.as_ref().and_then(Weak::load).map(|view| view.string().to_string());
            match text.filter(|text| !text.is_empty()) {
                Some(text) => clipboard::copy_text(&text),
                None => clipboard::copy_text(&codes.join("\n")),
            }
            caption.setStringValue(ns_string!("Copied"));
        })
    };
    let copy_button = button(
        mtm,
        ButtonSpec { symbol: Some("doc.on.doc"), key: "\r", ..ButtonSpec::text("Copy", ButtonStyle::Prominent, copy) },
    );
    copy_button.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
    hstack(mtm, ROW_SPACING, &[&caption, &spacer(mtm), &copy_button]).into_super()
}

#[derive(Default)]
struct ResultTextViewIvars {
    /// Holds the text view, and goes away with the last of the text.
    text_box: OnceCell<Weak<NSView>>,
    /// Called once when that happened.
    on_empty: Cell<Option<Box<dyn FnOnce()>>>,
}

define_class!(
    /// An editable plain text view that leaves Escape to its window.
    // SAFETY: NSTextView has no subclassing requirements beyond those met here; ResultTextView does not implement Drop.
    #[unsafe(super(NSTextView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ResultTextViewIvars]
    struct ResultTextView;

    impl ResultTextView {
        #[unsafe(method(didChangeText))]
        fn did_change_text(&self) {
            // SAFETY: calls the overridden method with its own signature.
            let _: () = unsafe { msg_send![super(self), didChangeText] };
            if self.string().length() > 0 {
                return;
            }
            let ivars = self.ivars();
            if let Some(text_box) = ivars.text_box.get().and_then(Weak::load) {
                text_box.setHidden(true);
            }
            if let Some(on_empty) = ivars.on_empty.take() {
                on_empty();
            }
        }

        // A text view would offer completions instead.
        #[unsafe(method(cancelOperation:))]
        fn cancel_operation(&self, sender: Option<&AnyObject>) {
            if let Some(window) = self.window() {
                // SAFETY: this view only ever lives in a GlassPanel, which implements the method.
                let _: () = unsafe { msg_send![&*window, cancelOperation: sender] };
            }
        }
    }
);

impl ResultTextView {
    fn new(mtm: MainThreadMarker, text: &str) -> Retained<Self> {
        let frame = text_frame();
        let this = Self::alloc(mtm).set_ivars(ResultTextViewIvars::default());
        // SAFETY: `initWithFrame:` is an initializer of NSTextView that takes a rectangle.
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        // As wide as the scroll view, and as tall as the text.
        this.setVerticallyResizable(true);
        this.setHorizontallyResizable(false);
        this.setMaxSize(CGSize::new(f64::MAX, f64::MAX));
        this.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        this.setRichText(false);
        this.setAllowsUndo(true);
        this.setDrawsBackground(false);
        this.setFont(Some(&Font::BODY.ns()));
        this.setTextColor(Some(&NSColor::labelColor()));
        this.setString(&NSString::from_str(text));
        this
    }
}
