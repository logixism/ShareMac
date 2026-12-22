//! Standalone annotation editor for images that are not on screen (history items, opened files, previews).

use std::cell::RefCell;
use std::path::PathBuf;
use std::ptr;
use std::rc::Rc;

use objc2::rc::{Retained, Weak};
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSLayoutConstraint, NSShadow, NSView, NSWindow, NSWindowDelegate, NSWindowStyleMask,
};
use objc2_core_graphics::{CGImage, CGPath};
use objc2_foundation::{NSArray, NSNotification, NSString};
use objc2_quartz_core::kCACornerCurveContinuous;

use super::hud::{self, HudOptions};
use super::kit::controls::{Insets, fill, fix_size};
use super::pin;
use crate::annotation::annotation::{Annotation, AnnotationTool, AnnotatorAction};
use crate::annotation::annotator::Annotator;
use crate::annotation::canvas::{CanvasView, Purpose, frozen_image_view};
use crate::annotation::toolbar;
use crate::core::capture_tasks::CaptureTasks;
use crate::core::context::CaptureContext;
use crate::core::history::History;
use crate::core::prefs::Preferences;
use crate::core::{after_capture, clipboard, export, services};
use crate::platform::geometry::{RectExt, rect, screen_with_mouse};
use crate::platform::{CGPoint, CGSize, Image, activate_app, mtm, task};

const MIN_WIDTH: f64 = 640.0;
const SIDE_PADDING: f64 = 20.0;
const TOP_PADDING: f64 = 8.0;
const TOOLBAR_GAP: f64 = 6.0;
const CORNER_RADIUS: f64 = 10.0;

thread_local! {
    static OPEN: RefCell<Vec<Retained<Editor>>> = const { RefCell::new(Vec::new()) };
}

/// Opens `image` in an editor window. `context` defaults to what history knows about `source`; `tasks` are what Done
/// runs, the default tasks when `None`.
pub fn open(
    image: Image,
    scale: f64,
    source: Option<PathBuf>,
    context: Option<CaptureContext>,
    tasks: Option<CaptureTasks>,
) {
    let mtm = mtm();
    let Some(screen) = screen_with_mouse() else { return };
    let visible = screen.visibleFrame();
    let natural = export::pixel_size(&image);
    let natural = CGSize::new(natural.width / scale, natural.height / scale);
    let fit = ((visible.width() * 0.9 - 40.0) / natural.width)
        .min((visible.height() * 0.9 - 190.0) / natural.height)
        .min(1.0);
    let size = CGSize::new((natural.width * fit).round().max(1.0), (natural.height * fit).round().max(1.0));

    let context =
        context.or_else(|| source.as_deref().map(|file| History::shared().context_for(file))).unwrap_or_default();
    let title = source
        .as_deref()
        .and_then(|file| file.file_name())
        .map_or_else(|| "ShareMac Editor".into(), |name| name.to_string_lossy());

    let bounds = rect(0.0, 0.0, size.width, size.height);
    let canvas = CanvasView::new(mtm, bounds, image.clone(), Purpose::Editor);
    let window = make_window(mtm, &title, &picture(mtm, size, &image, &canvas), size, &canvas.annotator());
    let editor = Editor::new(mtm, EditorIvars { window: window.clone(), output_scale: scale, context, tasks });
    window.setDelegate(Some(ProtocolObject::from_ref(&*editor)));
    let weak = Weak::from_retained(&editor);
    canvas.set_on_action(move |canvas, action| {
        if let Some(editor) = weak.load() {
            editor.handle(canvas, action);
        }
    });

    OPEN.with_borrow_mut(|open| open.push(editor));
    activate_app();
    window.center();
    window.makeKeyAndOrderFront(None);
    window.makeFirstResponder(Some(&canvas));
}

/// The image with the canvas on top, in rounded corners and with a shadow around them.
fn picture(mtm: MainThreadMarker, size: CGSize, image: &CGImage, canvas: &CanvasView) -> Retained<NSView> {
    let bounds = rect(0.0, 0.0, size.width, size.height);
    let clip = NSView::initWithFrame(NSView::alloc(mtm), bounds);
    clip.setWantsLayer(true);
    if let Some(layer) = clip.layer() {
        layer.setCornerRadius(CORNER_RADIUS);
        // SAFETY: the constant is immutable.
        layer.setCornerCurve(unsafe { kCACornerCurveContinuous });
        layer.setMasksToBounds(true);
    }
    clip.addSubview(&frozen_image_view(mtm, bounds, image));
    clip.addSubview(canvas);

    // A layer that clips cannot have a shadow, so that one belongs to a view around it.
    let shadow = NSShadow::new();
    shadow.setShadowColor(Some(&NSColor::blackColor().colorWithAlphaComponent(0.25)));
    shadow.setShadowBlurRadius(8.0);
    shadow.setShadowOffset(CGSize::new(0.0, -3.0));
    let picture = NSView::new(mtm);
    picture.setWantsLayer(true);
    picture.setShadow(Some(&shadow));
    if let Some(layer) = picture.layer() {
        let radius = CORNER_RADIUS.min(size.width / 2.0).min(size.height / 2.0);
        // SAFETY: a null transform means none.
        let path = unsafe { CGPath::with_rounded_rect(bounds, radius, radius, ptr::null()) };
        layer.setShadowPath(Some(&path));
    }
    fix_size(&picture, Some(size.width), Some(size.height));
    fill(&picture, &clip, Insets::default());
    picture
}

fn make_window(
    mtm: MainThreadMarker,
    title: &str,
    picture: &NSView,
    picture_size: CGSize,
    annotator: &Rc<Annotator>,
) -> Retained<NSWindow> {
    // The window has room for the largest toolbar from the start, so it keeps its size when text options appear.
    let toolbar = toolbar::build(mtm, annotator, Rc::new(|| {}));
    toolbar.setTranslatesAutoresizingMaskIntoConstraints(false);
    let toolbar_size = largest_toolbar_size(mtm);
    let content_width = picture_size.width.max(toolbar_size.width.ceil()) + 2.0 * SIDE_PADDING;

    // The content reaches under the title bar.
    let titled = NSWindowStyleMask::Titled;
    let title_bar =
        NSWindow::frameRectForContentRect_styleMask(rect(0.0, 0.0, MIN_WIDTH, 100.0), titled, mtm).height() - 100.0;
    let picture_top = title_bar + TOP_PADDING;
    let frame = rect(
        0.0,
        0.0,
        content_width.max(MIN_WIDTH),
        picture_top + picture_size.height + TOOLBAR_GAP + toolbar_size.height.ceil(),
    );

    let root = NSView::initWithFrame(NSView::alloc(mtm), frame);
    root.addSubview(picture);
    root.addSubview(&toolbar);
    NSLayoutConstraint::activateConstraints(&NSArray::from_retained_slice(&[
        picture.topAnchor().constraintEqualToAnchor_constant(&root.topAnchor(), picture_top),
        picture.centerXAnchor().constraintEqualToAnchor(&root.centerXAnchor()),
        toolbar.topAnchor().constraintEqualToAnchor_constant(&picture.bottomAnchor(), TOOLBAR_GAP),
        toolbar.centerXAnchor().constraintEqualToAnchor(&root.centerXAnchor()),
    ]));

    let style = titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::FullSizeContentView;
    // SAFETY: the window is not released when it closes, see below.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            style,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: the window is owned by its `Retained` references, so closing must not release it.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitlebarAppearsTransparent(true);
    window.setTitle(&NSString::from_str(title));
    window.setContentView(Some(&root));
    window
}

/// The size of the toolbar while it shows the text options.
fn largest_toolbar_size(mtm: MainThreadMarker) -> CGSize {
    // A selected text in the current style brings them up without changing any remembered setting.
    let annotator = Annotator::new();
    let text = Annotation {
        filled: annotator.filled(),
        text_style: annotator.text_style(),
        ..Annotation::new(AnnotationTool::Text, CGPoint::ZERO, CGPoint::ZERO, annotator.color(), annotator.size())
    };
    let id = text.id;
    annotator.seed(text);
    annotator.set_selected(Some(id));
    toolbar::build(mtm, &annotator, Rc::new(|| {})).fittingSize()
}

struct EditorIvars {
    window: Retained<NSWindow>,
    output_scale: f64,
    /// The app and window the edited capture shows, so a new copy keeps them.
    context: CaptureContext,
    /// What Done runs. A capture sent here by "Open in editor" brings the rest of its own tasks.
    tasks: Option<CaptureTasks>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; Editor does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = EditorIvars]
    struct Editor;

    unsafe impl NSObjectProtocol for Editor {}

    unsafe impl NSWindowDelegate for Editor {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _notification: &NSNotification) {
            let closed = OPEN.with_borrow_mut(|open| {
                let index = open.iter().position(|editor| ptr::eq(&**editor, self))?;
                Some(open.remove(index))
            });
            // The canvas may be what closed the window, so everything stays until its event handler has returned.
            task::spawn(async move { drop(closed) });
        }
    }
);

impl Editor {
    fn new(mtm: MainThreadMarker, ivars: EditorIvars) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ivars);
        // SAFETY: `init` is NSObject's initializer.
        unsafe { msg_send![super(this), init] }
    }

    fn handle(&self, canvas: &CanvasView, action: AnnotatorAction) {
        let ivars = self.ivars();
        if matches!(action, AnnotatorAction::Cancel) {
            ivars.window.close();
            return;
        }
        let Some(image) = canvas.render_output() else { return };
        let scale = ivars.output_scale;
        match action {
            AnnotatorAction::Done => {
                let tasks = ivars.tasks.clone().unwrap_or_else(|| Preferences::shared().get().tasks.after_annotation());
                after_capture::process_image(image, scale, ivars.context.clone(), tasks);
                ivars.window.close();
            }
            AnnotatorAction::Copy => {
                clipboard::copy_image(&image, scale);
                hud::show("Copied to clipboard", "doc.on.clipboard", HudOptions::default());
            }
            AnnotatorAction::SaveAs => export::save_as(&image, scale, &ivars.context),
            AnnotatorAction::Pin => pin::show(image, scale, None),
            AnnotatorAction::Ocr => services::recognize_text(image),
            AnnotatorAction::Cancel => {}
        }
    }
}
