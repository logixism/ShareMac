//! Encoding and writing images.

use std::path::{Path, PathBuf};

use objc2_app_kit::{NSAlert, NSModalPanelWindowLevel, NSModalResponseOK, NSSavePanel};
use objc2_core_foundation::{CFDictionary, CFMutableData, CFNumber, CFString, CFType};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSArray, NSFileManager, NSString};
use objc2_image_io::{
    CGImageDestination, CGImageSource, kCGImageDestinationLossyCompressionQuality, kCGImagePropertyDPIHeight,
    kCGImagePropertyDPIWidth,
};

use super::context::CaptureContext;
use super::history::{History, HistoryKind};
use super::name_pattern::{self, Values};
use super::prefs::{ImageFormat, Preferences};
use crate::error::AppError;
use crate::platform::{CGSize, Image, activate_app, files, mtm};

/// The size of `image` in pixels.
pub fn pixel_size(image: &CGImage) -> CGSize {
    CGSize { width: CGImage::width(Some(image)) as f64, height: CGImage::height(Some(image)) as f64 }
}

pub fn data(image: &CGImage, scale: f64, format: ImageFormat, quality: f64) -> Option<Vec<u8>> {
    let data = CFMutableData::new(None, 0)?;
    let type_id = CFString::from_str(&format.ut_type().identifier().to_string());
    // SAFETY: no options are passed.
    let destination = unsafe { CGImageDestination::with_data(&data, &type_id, 1, None) }?;
    let dpi = CFNumber::new_f64(72.0 * scale);
    let quality = CFNumber::new_f64(quality);
    // SAFETY: the constants are valid for the life of the process.
    let keys =
        unsafe { [kCGImagePropertyDPIWidth, kCGImagePropertyDPIHeight, kCGImageDestinationLossyCompressionQuality] };
    let values: [&CFType; 3] = [&dpi, &dpi, &quality];
    // PNG is lossless, so the quality at the end is left out.
    let count = if format == ImageFormat::Png { 2 } else { 3 };
    let properties = CFDictionary::<CFString, CFType>::from_slices(&keys[..count], &values[..count]);
    // SAFETY: the properties are numbers, as their keys ask for.
    unsafe { destination.add_image(image, Some(properties.as_opaque())) };
    // SAFETY: the one image announced at creation has been added.
    let finished = unsafe { destination.finalize() };
    finished.then(|| data.to_vec())
}

/// A free path for a new capture: the capture folder, plus the subfolders and name from the user's pattern.
pub fn capture_path(ext: &str, context: &CaptureContext, pixel_size: CGSize) -> Result<PathBuf, AppError> {
    let preferences = Preferences::shared();
    let prefs = preferences.get();
    let index = preferences.name_index();
    let values = Values::now(context.clone(), pixel_size, index);
    let (folders, name) = name_pattern::path(&prefs.file_name_pattern, &values);
    let mut folder = preferences.save_folder();
    folder.extend(folders);
    let manager = NSFileManager::defaultManager();
    let url = files::file_url(&folder);
    // SAFETY: no attributes are passed.
    let created =
        unsafe { manager.createDirectoryAtURL_withIntermediateDirectories_attributes_error(&url, true, None) };
    created?;
    if name_pattern::uses_index(&prefs.file_name_pattern) {
        preferences.set_name_index(index + 1);
    }
    Ok(unique_path(&folder, &format!("{name}.{ext}")))
}

/// The name a capture would get, for save panels and drags. Leaves the `%i` counter alone.
pub fn suggested_name(ext: &str, context: &CaptureContext, pixel_size: CGSize) -> String {
    let preferences = Preferences::shared();
    let values = Values::now(context.clone(), pixel_size, preferences.name_index());
    let (_, name) = name_pattern::path(&preferences.get().file_name_pattern, &values);
    format!("{name}.{ext}")
}

/// A path in `folder` for `name` that no file has yet.
pub fn unique_path(folder: &Path, name: &str) -> PathBuf {
    let mut path = folder.join(name);
    if !path.exists() {
        return path;
    }
    let name = NSString::from_str(name);
    let base = name.stringByDeletingPathExtension();
    let ext = name.pathExtension();
    let mut number = 2;
    while path.exists() {
        path = folder.join(format!("{base} ({number}).{ext}"));
        number += 1;
    }
    path
}

pub fn save_to_capture_folder(image: &CGImage, scale: f64, context: &CaptureContext) -> Result<PathBuf, AppError> {
    let format = Preferences::shared().get().image_format;
    let path = capture_path(&format.file_extension(), context, pixel_size(image))?;
    write(image, scale, &path, format)?;
    Ok(path)
}

fn write(image: &CGImage, scale: f64, path: &Path, format: ImageFormat) -> Result<(), AppError> {
    let quality = Preferences::shared().get().jpeg_quality;
    let data = data(image, scale, format, quality).ok_or_else(AppError::file_write_unknown)?;
    files::write_atomic(path, &data)
}

/// Shows a save panel and writes the image where the user chose.
pub fn save_as(image: &Image, scale: f64, context: &CaptureContext) {
    activate_app();
    let mtm = mtm();
    let preferences = Preferences::shared();
    let format = preferences.get().image_format;
    let size = pixel_size(image);
    let panel = NSSavePanel::savePanel(mtm);
    panel.setAllowedContentTypes(&NSArray::from_retained_slice(&ImageFormat::ALL.map(ImageFormat::ut_type)));
    panel.setNameFieldStringValue(&NSString::from_str(&suggested_name(&format.file_extension(), context, size)));
    panel.setDirectoryURL(Some(&files::file_url(&preferences.save_folder())));
    panel.setLevel(NSModalPanelWindowLevel);
    if panel.runModal() != NSModalResponseOK {
        return;
    }
    let Some(path) = panel.URL().and_then(|url| url.path()).map(|path| PathBuf::from(path.to_string())) else {
        return;
    };
    let ext = path.extension().map(|ext| ext.to_string_lossy().to_lowercase()).unwrap_or_default();
    let chosen = ImageFormat::ALL.into_iter().find(|format| format.file_extension() == ext).unwrap_or(format);
    match write(image, scale, &path, chosen) {
        Ok(()) => History::shared().add(&path, HistoryKind::Image, size, context, Some(image.clone())),
        Err(AppError::Cocoa(error)) => {
            NSAlert::alertWithError(&error, mtm).runModal();
        }
        Err(AppError::Capture(_) | AppError::Upload(_)) => unreachable!("writing a file fails with Cocoa errors only"),
    }
}

/// The image in a file, and its pixels per point.
pub fn load(path: &Path) -> Option<(Image, f64)> {
    let url = files::file_url(path);
    // SAFETY: no options are passed.
    let source = unsafe { CGImageSource::with_url((*url).as_ref(), None) }?;
    // SAFETY: no options are passed.
    let image = unsafe { source.image_at_index(0, None) }?;
    Some((image, (dpi(&source).unwrap_or(72.0) / 72.0).round().max(1.0)))
}

fn dpi(source: &CGImageSource) -> Option<f64> {
    // SAFETY: no options are passed.
    let properties = unsafe { source.properties_at_index(0, None) }?;
    // SAFETY: image properties are keyed by strings, and every value is a CoreFoundation object.
    let properties = unsafe { properties.cast_unchecked::<CFString, CFType>() };
    // SAFETY: the constant is valid for the life of the process.
    let value = properties.get(unsafe { kCGImagePropertyDPIWidth })?;
    value.downcast_ref::<CFNumber>()?.as_f64()
}
