//! Async QuickLook thumbnails, cached in memory.

use std::cell::RefCell;
use std::path::Path;

use block2::RcBlock;
use objc2::rc::{Retained, Weak};
use objc2::runtime::AnyObject;
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSColor, NSScreen, NSView, NSViewLayerContentsPlacement};
use objc2_core_foundation::CFType;
use objc2_foundation::{NSCache, NSError, NSString};
use objc2_quartz_core::kCAGravityResizeAspectFill;
use objc2_quick_look_thumbnailing::{
    QLThumbnailGenerationRequest, QLThumbnailGenerationRequestRepresentationTypes, QLThumbnailGenerator,
    QLThumbnailRepresentation,
};

use crate::platform::task::{self, Receiver};
use crate::platform::{CGSize, Image, SendBox, files};

thread_local! {
    // SAFETY: `new` is NSCache's plain initializer.
    static CACHE: Retained<NSCache<NSString, QLThumbnailRepresentation>> = unsafe { NSCache::new() };
}

/// A view with the thumbnail of the file at `path`, scaled to fill the view and clipped. `size` is the size the
/// thumbnail is rendered for; the view itself has no size constraints.
pub fn view(mtm: MainThreadMarker, path: &Path, size: CGSize) -> Retained<NSView> {
    let view = ThumbnailView::new(mtm);
    let key = format!("{}@{}x{}", path.display(), size.width as i64, size.height as i64);
    let key = NSString::from_str(&key);
    // SAFETY: the cache holds what its type says.
    if let Some(thumbnail) = CACHE.with(|cache| unsafe { cache.objectForKey(&key) }) {
        view.set_thumbnail(&thumbnail);
        return view.into_super();
    }

    let thumbnail = generate(mtm, path, size);
    let target = Weak::from_retained(&view);
    task::spawn(async move {
        let Some(thumbnail) = thumbnail.await else { return };
        let thumbnail = thumbnail.into_inner();
        // SAFETY: as above; the key is an immutable string.
        CACHE.with(|cache| unsafe { cache.setObject_forKey(&thumbnail, &key) });
        if let Some(view) = target.load() {
            view.set_thumbnail(&thumbnail);
        }
    });
    view.into_super()
}

/// Resolves to `None` when QuickLook has no thumbnail for the file.
fn generate(
    mtm: MainThreadMarker,
    path: &Path,
    size: CGSize,
) -> Receiver<SendBox<Retained<QLThumbnailRepresentation>>> {
    let (sender, receiver) = task::oneshot();
    let done = RcBlock::new(move |thumbnail: *mut QLThumbnailRepresentation, _error: *mut NSError| {
        // SAFETY: the representation is null or valid for the duration of the call, and is retained to outlive it.
        if let Some(thumbnail) = unsafe { Retained::retain(thumbnail) } {
            sender.send(SendBox(thumbnail));
        }
    });
    // SAFETY: the arguments have the declared types, and the block only captures a sender, which is thread-safe.
    unsafe {
        let request = QLThumbnailGenerationRequest::initWithFileAtURL_size_scale_representationTypes(
            QLThumbnailGenerationRequest::alloc(),
            &files::file_url(path),
            CGSize::new(size.width * 2.0, size.height * 2.0),
            NSScreen::mainScreen(mtm).map_or(2.0, |screen| screen.backingScaleFactor()),
            QLThumbnailGenerationRequestRepresentationTypes::Thumbnail,
        );
        QLThumbnailGenerator::sharedGenerator().generateBestRepresentationForRequest_completionHandler(&request, &done);
    }
    receiver
}

struct ThumbnailViewIvars {
    /// `None` until the thumbnail is loaded.
    image: RefCell<Option<Image>>,
}

define_class!(
    // SAFETY: NSView has no subclassing requirements beyond those met here; ThumbnailView does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ThumbnailViewIvars]
    struct ThumbnailView;

    impl ThumbnailView {
        #[unsafe(method(wantsUpdateLayer))]
        fn wants_update_layer(&self) -> bool {
            true
        }

        // AppKit calls this with the view's appearance in effect, so the fill resolves to the right variant.
        #[unsafe(method(updateLayer))]
        fn update_layer(&self) {
            let Some(layer) = self.layer() else { return };
            let image = self.ivars().image.borrow().clone();
            let fill = if image.is_none() { Some(NSColor::quaternaryLabelColor().CGColor()) } else { None };
            layer.setBackgroundColor(fill.as_deref());
            // SAFETY: the constant is immutable.
            layer.setContentsGravity(unsafe { kCAGravityResizeAspectFill });
            let contents = image.as_deref().map(|image| {
                let object: &CFType = image;
                AsRef::<AnyObject>::as_ref(object)
            });
            // SAFETY: a CGImage is one of the documented kinds of contents.
            unsafe { layer.setContents(contents) };
        }
    }
);

impl ThumbnailView {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ThumbnailViewIvars { image: RefCell::new(None) });
        // SAFETY: `init` is NSView's initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.setTranslatesAutoresizingMaskIntoConstraints(false);
        this.setWantsLayer(true);
        // AppKit derives the layer's gravity from this whenever it configures the layer itself.
        this.setLayerContentsPlacement(NSViewLayerContentsPlacement::ScaleProportionallyToFill);
        this.setClipsToBounds(true);
        this
    }

    fn set_thumbnail(&self, thumbnail: &QLThumbnailRepresentation) {
        // SAFETY: a plain getter.
        let image = unsafe { thumbnail.CGImage() };
        self.ivars().image.replace(Some(image.into()));
        self.setNeedsDisplay(true);
    }
}
