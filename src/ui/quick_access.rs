//! Floating glass thumbnail shown after a capture with quick actions (like the macOS screenshot preview).

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::rc::Rc;
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSBox, NSBoxType, NSColor, NSControlSize, NSEvent, NSImage, NSImageScaling, NSImageView, NSLayoutConstraint,
    NSPasteboardWriting, NSProgressIndicator, NSProgressIndicatorStyle, NSScreen, NSTitlePosition, NSTrackingArea,
    NSTrackingAreaOptions, NSView,
};
use objc2_av_foundation::{AVAssetImageGenerator, AVURLAsset};
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::CGImage;
use objc2_core_media::{CMTime, kCMTimeZero};
use objc2_foundation::{NSArray, NSError, ns_string};
use objc2_quartz_core::kCACornerCurveContinuous;

use super::hud::{self, HudOptions};
use super::kit::Action;
use super::kit::controls::{
    ButtonSpec, ButtonStyle, Font, HAlign, Insets, Weight, button, fill, fix_size, hstack, padded, palette_symbol,
    vstack,
};
use super::kit::drag::{DragView, DragWriter, file_writer};
use super::kit::glass::{Corner, container, glass};
use super::kit::panel::GlassPanel;
use super::{editor, pin};
use crate::core::context::CaptureContext;
use crate::core::history::History;
use crate::core::prefs::ImageFormat;
use crate::core::{clipboard, export, services};
use crate::platform::geometry::{RectExt, rect};
use crate::platform::task::{self, Task};
use crate::platform::{CGRect, CGSize, Image, SendBox, files, mtm};
use crate::upload::destinations::Destinations;
use crate::upload::runner::Uploads;

pub enum QuickAccessContent {
    Image { image: Image, scale: f64, path: Option<PathBuf> },
    Video(PathBuf),
}

/// The space between the previews and the edges of the screen.
const MARGIN: f64 = 8.0;
/// How long a preview stays when the pointer is not on it.
const TIMEOUT: Duration = Duration::from_secs(7);

/// A preview on screen. Its views know it by its id only, so nothing in the panel keeps the panel alive.
struct Preview {
    id: u64,
    panel: Retained<GlassPanel>,
    /// The upload button, which only shows while there is somewhere to upload to.
    upload: Retained<NSView>,
    /// Closes the preview; `None` while the pointer is on it.
    timer: RefCell<Option<Task>>,
    /// Loads the poster of a video.
    loader: Option<Task>,
}

impl Preview {
    fn refresh(&self) {
        self.upload.setHidden(!Destinations::shared().can_upload());
    }

    fn set_timer(&self, timer: Option<Task>) {
        let old = self.timer.replace(timer);
        if let Some(old) = old {
            old.cancel();
        }
    }

    fn restart_timer(&self) {
        let id = self.id;
        self.set_timer(Some(task::after_main(TIMEOUT, move || dismiss(id))));
    }
}

thread_local! {
    /// Oldest first.
    static PREVIEWS: RefCell<Vec<Rc<Preview>>> = const { RefCell::new(Vec::new()) };
    static NEXT_ID: Cell<u64> = const { Cell::new(0) };
}

pub fn show(content: QuickAccessContent) {
    let mtm = mtm();
    let id = NEXT_ID.get();
    NEXT_ID.set(id + 1);

    let content = Rc::new(content);
    let (thumbnail, loader) = thumbnail(mtm, &content);
    let (buttons, upload) = actions(mtm, id, &content);
    let buttons: Vec<&NSView> = buttons.iter().map(|button| &**button).collect();
    let buttons = container(mtm, &hstack(mtm, 6.0, &buttons), 6.0);
    let column = vstack(mtm, 10.0, HAlign::Center, &[&thumbnail, &buttons]);
    let card = glass(mtm, &padded(mtm, &column, Insets::all(12.0)), Corner::Radius(24.0), None);
    let root = HoverView::new(mtm, id, &padded(mtm, &card, Insets::all(16.0)));
    let panel = GlassPanel::new(mtm, &root, false);
    panel.set_on_escape(Rc::new(move || dismiss(id)));

    let preview = Rc::new(Preview { id, panel, upload, timer: RefCell::new(None), loader });
    preview.refresh();
    PREVIEWS.with_borrow_mut(|previews| previews.push(preview.clone()));
    layout();
    preview.panel.fade_in();
    preview.restart_timer();
}

fn dismiss(id: u64) {
    let removed = PREVIEWS.with_borrow_mut(|previews| {
        let index = previews.iter().position(|preview| preview.id == id)?;
        Some(previews.remove(index))
    });
    let Some(preview) = removed else { return };
    preview.set_timer(None);
    if let Some(loader) = &preview.loader {
        loader.cancel();
    }
    // A button of the panel may be what closes it, and may go on to open a modal panel that outlasts the fade. The
    // panel has to live until that click has been handled.
    let _ = Retained::autorelease_ptr(preview.panel.clone());
    preview.panel.fade_out(layout);
}

fn set_hovering(id: u64, hovering: bool) {
    let preview = PREVIEWS.with_borrow(|previews| previews.iter().find(|preview| preview.id == id).cloned());
    let Some(preview) = preview else { return };
    preview.refresh();
    if hovering {
        preview.set_timer(None);
    } else {
        preview.restart_timer();
    }
}

/// Stacks previews upward from the bottom-right corner of the main screen.
fn layout() {
    let mtm = mtm();
    let Some(screen) = NSScreen::mainScreen(mtm).or_else(|| NSScreen::screens(mtm).firstObject()) else { return };
    let visible = screen.visibleFrame();
    let mut y = visible.min_y() + MARGIN;
    // A copy, because an animated move runs the event loop.
    let panels: Vec<_> =
        PREVIEWS.with_borrow(|previews| previews.iter().rev().map(|preview| preview.panel.clone()).collect());
    for panel in panels {
        let size = panel.frame().size;
        let frame = rect(visible.max_x() - size.width - MARGIN, y, size.width, size.height);
        panel.setFrame_display_animate(frame, true, panel.isVisible());
        y += size.height - 16.0;
    }
}

fn open(content: &QuickAccessContent) {
    match content {
        QuickAccessContent::Image { image, scale, path } => {
            editor::open(image.clone(), *scale, path.clone(), None, None);
        }
        QuickAccessContent::Video(path) => files::open_file(path),
    }
}

/// The picture, which can be dragged to other apps, and the task that loads it when that takes a while.
fn thumbnail(mtm: MainThreadMarker, content: &Rc<QuickAccessContent>) -> (Retained<NSView>, Option<Task>) {
    let frame = NSView::new(mtm);
    frame.setWantsLayer(true);
    if let Some(layer) = frame.layer() {
        layer.setCornerRadius(14.0);
        // SAFETY: the constant is immutable.
        layer.setCornerCurve(unsafe { kCACornerCurveContinuous });
        layer.setMasksToBounds(true);
    }
    fix_size(&frame, Some(240.0), Some(150.0));
    let picture = NSImageView::new(mtm);
    picture.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
    fill(&frame, &picture, Insets::default());

    let loader = match &**content {
        QuickAccessContent::Image { image, .. } => {
            picture.setImage(Some(&ns_image(image)));
            None
        }
        QuickAccessContent::Video(path) => {
            let placeholder = placeholder(mtm);
            fill(&frame, &placeholder, Insets::default());
            let shade = NSColor::blackColor().colorWithAlphaComponent(0.45);
            add_centered(&frame, &palette_symbol(mtm, "play.circle.fill", 34.0, &NSColor::whiteColor(), &shade));
            let path = path.clone();
            Some(task::spawn(async move {
                if let Some(image) = poster(&path).await {
                    picture.setImage(Some(&ns_image(&image)));
                    placeholder.removeFromSuperview();
                }
            }))
        }
    };

    let writer: DragWriter = {
        let content = content.clone();
        Rc::new(move || drag_item(&content))
    };
    let double_click: Action = {
        let content = content.clone();
        Rc::new(move || open(&content))
    };
    let view = DragView::new(mtm, &frame, writer, None, Some(double_click), None);
    view.setToolTip(Some(ns_string!("Drag to share · Double-click to open")));
    (view.into_super(), loader)
}

fn ns_image(image: &CGImage) -> Retained<NSImage> {
    NSImage::initWithCGImage_size(NSImage::alloc(), image, CGSize::ZERO)
}

/// Stands in for a picture that is still loading.
fn placeholder(mtm: MainThreadMarker) -> Retained<NSView> {
    let view = NSView::new(mtm);
    let shade = NSBox::new(mtm);
    shade.setBoxType(NSBoxType::Custom);
    shade.setTitlePosition(NSTitlePosition::NoTitle);
    shade.setBorderWidth(0.0);
    shade.setFillColor(&NSColor::secondaryLabelColor());
    shade.setAlphaValue(0.15);
    fill(&view, &shade, Insets::default());
    let spinner = NSProgressIndicator::new(mtm);
    spinner.setStyle(NSProgressIndicatorStyle::Spinning);
    spinner.setControlSize(NSControlSize::Small);
    add_centered(&view, &spinner);
    // SAFETY: there is no sender whose type could be wrong.
    unsafe { spinner.startAnimation(None) };
    view
}

fn add_centered(parent: &NSView, child: &NSView) {
    child.setTranslatesAutoresizingMaskIntoConstraints(false);
    parent.addSubview(child);
    NSLayoutConstraint::activateConstraints(&NSArray::from_retained_slice(&[
        child.centerXAnchor().constraintEqualToAnchor(&parent.centerXAnchor()),
        child.centerYAnchor().constraintEqualToAnchor(&parent.centerYAnchor()),
    ]));
}

/// The first frame of a movie.
async fn poster(movie: &Path) -> Option<Image> {
    let (sender, receiver) = task::oneshot();
    // SAFETY: no options are passed.
    let asset = unsafe { AVURLAsset::URLAssetWithURL_options(&files::file_url(movie), None) };
    // SAFETY: the asset is not mutable, so it cannot change while the generator reads it.
    let generator = unsafe { AVAssetImageGenerator::assetImageGeneratorWithAsset(&asset) };
    {
        let handler = RcBlock::new(move |image: *mut CGImage, _actual: CMTime, _error: *mut NSError| {
            // SAFETY: a non-null image is valid during the call, and is retained to outlive it.
            let image = NonNull::new(image).map(|image| unsafe { CFRetained::retain(image) });
            sender.send(SendBox(image));
        });
        // SAFETY: the handler only captures a sender, which may be used on any thread; the time is a constant.
        unsafe {
            generator.setAppliesPreferredTrackTransform(true);
            generator.setMaximumSize(CGSize { width: 480.0, height: 300.0 });
            generator.generateCGImageAsynchronouslyForTime_completionHandler(kCMTimeZero, &handler);
        }
    }
    receiver.await?.into_inner()
}

/// The file to drag. An image without one is written to the temporary folder first.
fn drag_item(content: &QuickAccessContent) -> Option<Retained<ProtocolObject<dyn NSPasteboardWriting>>> {
    match content {
        QuickAccessContent::Image { path: Some(path), .. } | QuickAccessContent::Video(path) => Some(file_writer(path)),
        QuickAccessContent::Image { image, scale, path: None } => {
            let name = export::suggested_name("png", &CaptureContext::default(), export::pixel_size(image));
            let path = files::temp_dir().join(name);
            let data = export::data(image, *scale, ImageFormat::Png, 1.0)?;
            std::fs::write(&path, data).ok()?;
            Some(file_writer(&path))
        }
    }
}

/// The buttons of the preview, and which of them is the upload button.
fn actions(
    mtm: MainThreadMarker,
    id: u64,
    content: &Rc<QuickAccessContent>,
) -> (Vec<Retained<NSView>>, Retained<NSView>) {
    let mut buttons = Vec::with_capacity(7);
    let mut add = |symbol: &'static str, help: &str, action: Action| {
        let button = quick_button(mtm, symbol, help, action);
        buttons.push(button.clone());
        button
    };
    let upload = match &**content {
        QuickAccessContent::Image { image, scale, path } => {
            let scale = *scale;
            add("doc.on.doc", "Copy", {
                let image = image.clone();
                Rc::new(move || {
                    clipboard::copy_image(&image, scale);
                    hud::show("Copied to clipboard", "doc.on.clipboard", HudOptions::default());
                    dismiss(id);
                })
            });
            add("pencil.and.scribble", "Annotate", {
                let content = content.clone();
                Rc::new(move || {
                    open(&content);
                    dismiss(id);
                })
            });
            add("pin", "Pin to Screen", {
                let image = image.clone();
                Rc::new(move || {
                    pin::show(image.clone(), scale, None);
                    dismiss(id);
                })
            });
            add("text.viewfinder", "Recognize Text", {
                let image = image.clone();
                Rc::new(move || {
                    services::recognize_text(image.clone());
                    dismiss(id);
                })
            });
            let upload = add("arrow.up.circle", "Upload", {
                let (image, path) = (image.clone(), path.clone());
                Rc::new(move || {
                    let context = path.as_deref().map(|path| History::shared().context_for(path));
                    let context = context.unwrap_or_default();
                    Uploads::shared().upload_capture(&image, scale, path.clone(), context, true, None);
                    dismiss(id);
                })
            });
            match path {
                Some(path) => add("folder", "Show in Finder", reveal_action(id, path)),
                None => add("square.and.arrow.down", "Save As…", {
                    let image = image.clone();
                    Rc::new(move || {
                        dismiss(id);
                        export::save_as(&image, scale, &CaptureContext::default());
                    })
                }),
            };
            upload
        }
        QuickAccessContent::Video(path) => {
            add("play.fill", "Open", {
                let content = content.clone();
                Rc::new(move || {
                    open(&content);
                    dismiss(id);
                })
            });
            add("doc.on.doc", "Copy File", {
                let path = path.clone();
                Rc::new(move || {
                    clipboard::copy_file(&path);
                    hud::show("Copied file to clipboard", "doc.on.clipboard", HudOptions::default());
                    dismiss(id);
                })
            });
            let upload = add("arrow.up.circle", "Upload", {
                let path = path.clone();
                Rc::new(move || {
                    Uploads::shared().upload_files(vec![path.clone()], true, None);
                    dismiss(id);
                })
            });
            add("folder", "Show in Finder", reveal_action(id, path));
            upload
        }
    };
    add("xmark", "Close", Rc::new(move || dismiss(id)));
    (buttons, upload)
}

fn reveal_action(id: u64, path: &Path) -> Action {
    let path = path.to_path_buf();
    Rc::new(move || {
        files::reveal(&path);
        dismiss(id);
    })
}

fn quick_button(mtm: MainThreadMarker, symbol: &'static str, help: &str, action: Action) -> Retained<NSView> {
    let spec = ButtonSpec {
        font: Font::system(13.0, Weight::Semibold),
        label_size: Some((22.0, 22.0)),
        ..ButtonSpec::icon(symbol, help, ButtonStyle::Glass, action)
    };
    button(mtm, spec).into_super().into_super()
}

struct HoverViewIvars {
    /// The preview it belongs to.
    id: u64,
}

define_class!(
    /// The whole preview: keeps it open while the pointer is inside.
    // SAFETY: NSView has no subclassing requirements beyond those met here; HoverView does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = HoverViewIvars]
    struct HoverView;

    impl HoverView {
        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            set_hovering(self.ivars().id, true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            set_hovering(self.ivars().id, false);
        }
    }
);

impl HoverView {
    fn new(mtm: MainThreadMarker, id: u64, content: &NSView) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(HoverViewIvars { id });
        // SAFETY: `init` is NSView's initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.setTranslatesAutoresizingMaskIntoConstraints(false);
        fill(&this, content, Insets::default());
        let options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::ActiveAlways
            | NSTrackingAreaOptions::InVisibleRect;
        // SAFETY: the owner is the view that holds the area, and there is no user info.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                CGRect::ZERO,
                options,
                Some(&this),
                None,
            )
        };
        this.addTrackingArea(&area);
        this
    }
}
