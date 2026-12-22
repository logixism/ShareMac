//! Screenshots of displays and windows with ScreenCaptureKit.

use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::{AnyThread, Message};
use objc2_app_kit::{NSCursor, NSEvent, NSScreen};
use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_graphics::{
    CGBitmapContextCreateImage, CGContext, CGImage, CGInterpolationQuality, CGPreflightScreenCaptureAccess,
    CGRectMakeWithDictionaryRepresentation, CGRequestScreenCaptureAccess, CGWindowListCopyWindowInfo,
    CGWindowListOption, kCGColorSpaceSRGB, kCGNullWindowID, kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer,
    kCGWindowName, kCGWindowNumber, kCGWindowOwnerName, kCGWindowOwnerPID,
};
use objc2_foundation::{NSArray, NSError, NSMouseInRect};
use objc2_screen_capture_kit::{
    SCCaptureResolutionType, SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
};

use super::prefs::Preferences;
use crate::annotation::annotation::CursorSnapshot;
use crate::error::{AppError, CaptureError};
use crate::platform::geometry::{RectExt, cocoa_rect_from_cg, display_id, rect};
use crate::platform::graphics::{bitmap_context, draw_flipped};
use crate::platform::task::oneshot;
use crate::platform::{CGPoint, CGRect, Image, SendBox, mtm};

/// A display frozen at the moment the capture was triggered. The image never contains the mouse pointer; the pointer
/// is captured separately so annotation can move or remove it.
#[derive(Clone)]
pub struct FrozenDisplay {
    pub screen: Retained<NSScreen>,
    pub display_id: u32,
    pub image: Image,
    /// The pointer as it looked at capture time (same for every display).
    pub cursor: Option<Rc<CursorSnapshot>>,
    /// The pointer's hot spot in this display's top-left-origin points, if the pointer was on this display.
    pub cursor_location: Option<CGPoint>,
}

impl FrozenDisplay {
    /// Screen frame in global Cocoa coordinates.
    pub fn frame(&self) -> CGRect {
        self.screen.frame()
    }

    pub fn pixel_scale(&self) -> f64 {
        CGImage::width(Some(&self.image)) as f64 / self.frame().width()
    }

    /// The frozen image, with the pointer drawn in when `including_cursor` and it was on this display. For captures
    /// that skip the annotation overlay (where the pointer is an editable annotation instead).
    pub fn image_with_cursor(&self, including_cursor: bool) -> Image {
        let with_cursor = if including_cursor { self.draw_cursor() } else { None };
        with_cursor.unwrap_or_else(|| self.image.clone())
    }

    fn draw_cursor(&self) -> Option<Image> {
        let (cursor, location) = (self.cursor.as_ref()?, self.cursor_location?);
        let (width, height) = (CGImage::width(Some(&self.image)), CGImage::height(Some(&self.image)));
        let ctx = bitmap_context(width, height)?;
        CGContext::draw_image(Some(&ctx), rect(0.0, 0.0, width as f64, height as f64), Some(&self.image));
        // Switch to top-left-origin points, like the annotation canvas.
        let scale = self.pixel_scale();
        CGContext::translate_ctm(Some(&ctx), 0.0, height as f64);
        CGContext::scale_ctm(Some(&ctx), scale, -scale);
        CGContext::set_interpolation_quality(Some(&ctx), CGInterpolationQuality::High);
        draw_flipped(&ctx, &cursor.image, cursor.frame_at(location));
        CGBitmapContextCreateImage(Some(&ctx))
    }
}

/// An on-screen window that the region selector can snap to.
#[derive(Clone, PartialEq, Debug)]
pub struct WindowInfo {
    pub id: u32,
    /// Window frame in global Cocoa coordinates.
    pub frame: CGRect,
    pub owner_name: String,
    pub owner_pid: i32,
    pub title: String,
    /// Window level; 0 for ordinary app windows.
    pub layer: i64,
}

pub fn has_permission() -> bool {
    CGPreflightScreenCaptureAccess()
}

/// Asks for the Screen Recording permission when it is missing; true when it is granted.
pub fn ensure_permission() -> bool {
    if CGPreflightScreenCaptureAccess() {
        return true;
    }
    // Shows the system prompt (first time) or does nothing; either way the caller explains what to do.
    CGRequestScreenCaptureAccess();
    CGPreflightScreenCaptureAccess()
}

/// Captures every display (or only the given one) as it looks right now, without the pointer, plus the pointer itself.
pub async fn freeze_displays(only: Option<&NSScreen>) -> Result<Vec<FrozenDisplay>, AppError> {
    let only = only.map(|screen| screen.retain());
    let mouse = NSEvent::mouseLocation();
    let cursor = system_cursor().map(Rc::new);
    let content = shareable_content().await?;
    let screens = only.map_or_else(|| NSScreen::screens(mtm()).to_vec(), |screen| vec![screen]);
    // SAFETY: a getter without requirements.
    let displays = unsafe { content.displays() };
    let mut result = Vec::with_capacity(screens.len());
    for screen in screens {
        let Some(id) = display_id(&screen) else { continue };
        // SAFETY: a getter without requirements.
        let Some(display) = displays.iter().find(|display| unsafe { display.displayID() } == id) else { continue };
        // SAFETY: the arguments have the declared types.
        let filter = unsafe {
            SCContentFilter::initWithDisplay_excludingWindows(SCContentFilter::alloc(), &display, &NSArray::new())
        };
        let (config, _) = configuration(&filter);
        let image = capture_image(&filter, &config, CaptureError::NoDisplay).await?;
        let frame = screen.frame();
        let cursor_location =
            NSMouseInRect(mouse, frame, false).then(|| CGPoint::new(mouse.x - frame.min_x(), frame.max_y() - mouse.y));
        result.push(FrozenDisplay { screen, display_id: id, image, cursor: cursor.clone(), cursor_location });
    }
    if result.is_empty() { Err(CaptureError::NoDisplay.into()) } else { Ok(result) }
}

/// The pointer on screen, whichever app set it, sharp enough for every display.
fn system_cursor() -> Option<CursorSnapshot> {
    let scale = NSScreen::screens(mtm()).iter().map(|screen| screen.backingScaleFactor()).reduce(f64::max);
    // ScreenCaptureKit can only draw the pointer into the image, where it could not be moved or removed anymore.
    #[expect(deprecated)]
    let cursor = NSCursor::currentSystemCursor()?;
    CursorSnapshot::new(&cursor, scale.unwrap_or(2.0))
}

/// Visible windows, front to back, excluding ShareMac's own.
pub fn visible_windows() -> Vec<WindowInfo> {
    let options = CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let Some(list) = CGWindowListCopyWindowInfo(options, kCGNullWindowID) else { return Vec::new() };
    // SAFETY: the list holds dictionaries keyed by strings, and every value is a CoreFoundation object.
    let list = unsafe { CFRetained::cast_unchecked::<CFArray<WindowDescription>>(list) };
    let own = std::process::id() as i32;
    let screens: Vec<CGRect> = NSScreen::screens(mtm()).iter().map(|screen| screen.frame()).collect();
    list.iter().filter_map(|description| window_info(&description, own, &screens)).collect()
}

type WindowDescription = CFDictionary<CFString, CFType>;

/// The window behind an entry of the window list, unless it is one to ignore.
fn window_info(description: &WindowDescription, own_pid: i32, screens: &[CGRect]) -> Option<WindowInfo> {
    // SAFETY: the keys are constants, valid for the life of the process.
    let [number_key, layer_key, pid_key, bounds_key, alpha_key, owner_key, name_key] = unsafe {
        [
            kCGWindowNumber,
            kCGWindowLayer,
            kCGWindowOwnerPID,
            kCGWindowBounds,
            kCGWindowAlpha,
            kCGWindowOwnerName,
            kCGWindowName,
        ]
    };
    let integer = |key: &CFString| description.get(key)?.downcast_ref::<CFNumber>()?.as_i64();
    let string = |key: &CFString| Some(description.get(key)?.downcast_ref::<CFString>()?.to_string());

    let id = u32::try_from(integer(number_key)?).ok()?;
    let layer = integer(layer_key).filter(|layer| (0..1000).contains(layer))?;
    let owner_pid = i32::try_from(integer(pid_key)?).ok().filter(|pid| *pid != own_pid)?;
    let bounds = description.get(bounds_key)?;
    let mut frame = CGRect::ZERO;
    // SAFETY: the function checks the dictionary's entries itself, and `frame` outlives the call.
    let valid = unsafe { CGRectMakeWithDictionaryRepresentation(Some(bounds.downcast_ref()?), &mut frame) };
    if !valid || frame.width() <= 40.0 || frame.height() <= 20.0 {
        return None;
    }
    let alpha = description.get(alpha_key).and_then(|alpha| alpha.downcast_ref::<CFNumber>()?.as_f64());
    if alpha.is_some_and(|alpha| alpha < 0.05) {
        return None;
    }
    let frame = cocoa_rect_from_cg(frame);
    // Above the ordinary windows, whatever covers a whole display is an overlay to see through (the Dock draws in one).
    // Left in, it would sit in front of every window and be the only thing to pick.
    if layer > 0 && screens.iter().any(|screen| frame.contains_rect(*screen)) {
        return None;
    }
    let owner_name = string(owner_key).unwrap_or_default();
    Some(WindowInfo { id, frame, owner_name, owner_pid, title: string(name_key).unwrap_or_default(), layer })
}

/// Captures a single window by itself, including parts hidden behind other windows. Returns the pixels per point too.
pub async fn capture_window(id: u32) -> Result<(Image, f64), AppError> {
    let content = shareable_content().await?;
    // SAFETY: getters without requirements.
    let window = unsafe { content.windows().iter().find(|window| window.windowID() == id) };
    let window = window.ok_or(CaptureError::WindowNotFound)?;
    // SAFETY: the argument has the declared type.
    let filter = unsafe { SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window) };
    let (config, scale) = configuration(&filter);
    // SAFETY: setters without requirements.
    unsafe {
        config.setIgnoreShadowsSingleWindow(!Preferences::shared().get().window_shadow);
        config.setShouldBeOpaque(false);
    }
    let image = capture_image(&filter, &config, CaptureError::WindowNotFound).await?;
    Ok((image, scale))
}

/// Settings for a screenshot of everything in `filter` at full resolution, and its pixels per point.
fn configuration(filter: &SCContentFilter) -> (Retained<SCStreamConfiguration>, f64) {
    // SAFETY: plain getters and setters; the color space name is a constant, so it outlives the configuration.
    unsafe {
        let config = SCStreamConfiguration::new();
        let scale = f64::from(filter.pointPixelScale());
        let content = filter.contentRect();
        config.setWidth((content.width() * scale) as usize);
        config.setHeight((content.height() * scale) as usize);
        config.setShowsCursor(false);
        config.setCaptureResolution(SCCaptureResolutionType::Best);
        config.setColorSpaceName(kCGColorSpaceSRGB);
        (config, scale)
    }
}

/// What a completion handler got: the object, or the error that explains why there is none.
type Reply<T> = SendBox<Result<T, Option<Retained<NSError>>>>;

/// `missing` is the error when ScreenCaptureKit gives neither an object nor a reason.
fn unpack<T>(reply: Option<Reply<T>>, missing: CaptureError) -> Result<T, AppError> {
    match reply.map(SendBox::into_inner) {
        Some(Ok(value)) => Ok(value),
        Some(Err(Some(error))) => Err(error.into()),
        Some(Err(None)) | None => Err(missing.into()),
    }
}

/// The displays and on-screen windows that can be captured.
async fn shareable_content() -> Result<Retained<SCShareableContent>, AppError> {
    let (sender, receiver) = oneshot::<Reply<Retained<SCShareableContent>>>();
    let handler = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
        // SAFETY: each argument is nil or an object that lives for the duration of the call.
        let (content, error) = unsafe { (Retained::retain(content), Retained::retain(error)) };
        sender.send(SendBox(content.ok_or(error)));
    });
    // SAFETY: the block may run on any queue, because the sender it captures can.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            false, true, &handler,
        );
    }
    // Only ScreenCaptureKit holds the sender from here on, so the wait also ends when it drops the handler.
    drop(handler);
    unpack(receiver.await, CaptureError::NoDisplay)
}

async fn capture_image(
    filter: &SCContentFilter,
    config: &SCStreamConfiguration,
    missing: CaptureError,
) -> Result<Image, AppError> {
    let (sender, receiver) = oneshot::<Reply<Image>>();
    let handler = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
        // SAFETY: each argument is null or an object that lives for the duration of the call.
        let (image, error) =
            unsafe { (NonNull::new(image).map(|image| CFRetained::retain(image)), Retained::retain(error)) };
        sender.send(SendBox(image.ok_or(error)));
    });
    // SAFETY: the block may run on any queue, because the sender it captures can.
    unsafe {
        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(filter, config, Some(&handler));
    }
    // As in `shareable_content`.
    drop(handler);
    unpack(receiver.await, missing)
}
