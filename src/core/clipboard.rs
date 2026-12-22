//! Writing to the general pasteboard.

use std::path::Path;

use objc2::AnyThread;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSPasteboard, NSPasteboardTypePNG, NSPasteboardTypeString,
    NSPasteboardTypeTIFF,
};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSArray, NSDictionary, NSString};

use super::export::pixel_size;
use crate::platform::{CGSize, files};

pub fn copy_image(image: &CGImage, scale: f64) {
    let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), image);
    let pixels = pixel_size(image);
    rep.setSize(CGSize { width: pixels.width / scale, height: pixels.height / scale });
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    // SAFETY: an empty dictionary holds no value of a wrong type.
    let png = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) };
    if let Some(png) = png {
        // SAFETY: the type constant is valid for the life of the process.
        pasteboard.setData_forType(Some(&png), unsafe { NSPasteboardTypePNG });
    }
    if let Some(tiff) = rep.TIFFRepresentation() {
        // SAFETY: the type constant is valid for the life of the process.
        pasteboard.setData_forType(Some(&tiff), unsafe { NSPasteboardTypeTIFF });
    }
}

pub fn copy_text(text: &str) {
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    // SAFETY: the type constant is valid for the life of the process.
    pasteboard.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
}

pub fn copy_file(path: &Path) {
    let url = files::file_url(path);
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    pasteboard.writeObjects(&NSArray::from_slice(&[ProtocolObject::from_ref(&*url)]));
}
