//! Converts a movie into a looping GIF.

use std::path::Path;
use std::ptr;

use objc2::rc::{Retained, autoreleasepool};
use objc2_av_foundation::{AVAssetImageGenerator, AVURLAsset};
use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString};
use objc2_core_graphics::CGImage;
use objc2_core_media::{CMTime, kCMTimeZero};
use objc2_foundation::NSError;
use objc2_image_io::{
    CGImageDestination, kCGImagePropertyGIFDelayTime, kCGImagePropertyGIFDictionary, kCGImagePropertyGIFLoopCount,
};
use objc2_uniform_type_identifiers::UTTypeGIF;

use crate::error::AppError;
use crate::platform::CGSize;
use crate::platform::files::file_url;
use crate::platform::task::{Priority, background};

const FRAMES_PER_SECOND: f64 = 15.0;
const MAX_DIMENSION: f64 = 960.0;

/// Writes `movie` to `gif` at 15 frames per second, at most 960 pixels wide or high.
pub async fn convert(movie: &Path, gif: &Path) -> Result<(), AppError> {
    let (movie, gif) = (movie.to_owned(), gif.to_owned());
    background(Priority::UserInitiated, move || write_gif(&movie, &gif)).await
}

fn write_gif(movie: &Path, gif: &Path) -> Result<(), AppError> {
    // SAFETY: no options are passed.
    let asset = unsafe { AVURLAsset::URLAssetWithURL_options(&file_url(movie), None) };
    // SAFETY: any time can be converted. An invalid one gives NaN, which makes one frame below.
    let seconds = unsafe { asset.duration().seconds() };
    let generator = image_generator(&asset);

    let count = ((seconds * FRAMES_PER_SECOND) as usize).max(1);
    // SAFETY: the constant is valid for the life of the process.
    let type_id = CFString::from_str(&unsafe { UTTypeGIF }.identifier().to_string());
    // SAFETY: no options are passed.
    let destination = unsafe { CGImageDestination::with_url((*file_url(gif)).as_ref(), &type_id, count, None) }
        .ok_or_else(AppError::file_write_unknown)?;
    // SAFETY: the constants are valid for the life of the process.
    let (loop_count, delay_time) = unsafe { (kCGImagePropertyGIFLoopCount, kCGImagePropertyGIFDelayTime) };
    let file_properties = gif_properties(loop_count, &CFNumber::new_i32(0));
    // SAFETY: the properties have the types that their keys ask for.
    unsafe { destination.set_properties(Some(file_properties.as_opaque())) };
    let frame_properties = gif_properties(delay_time, &CFNumber::new_f64(1.0 / FRAMES_PER_SECOND));
    for index in 0..count {
        // Every frame leaves large autoreleased buffers behind.
        autoreleasepool(|_| -> Result<(), AppError> {
            let image = frame(&generator, index as f64 / FRAMES_PER_SECOND)?;
            // SAFETY: the properties have the types that their keys ask for.
            unsafe { destination.add_image(&image, Some(frame_properties.as_opaque())) };
            Ok(())
        })?;
    }
    // SAFETY: as many images as announced at creation have been added.
    if unsafe { destination.finalize() } { Ok(()) } else { Err(AppError::file_write_unknown()) }
}

fn image_generator(asset: &AVURLAsset) -> Retained<AVAssetImageGenerator> {
    // SAFETY: the setters take these values, and the generator is not in use yet.
    unsafe {
        let generator = AVAssetImageGenerator::assetImageGeneratorWithAsset(asset);
        generator.setAppliesPreferredTrackTransform(true);
        generator.setMaximumSize(CGSize::new(MAX_DIMENSION, MAX_DIMENSION));
        generator.setRequestedTimeToleranceBefore(kCMTimeZero);
        generator.setRequestedTimeToleranceAfter(kCMTimeZero);
        generator
    }
}

/// The picture shown at `seconds`. Blocks until it is decoded.
#[expect(deprecated, reason = "its successor is asynchronous, and this already runs in the background")]
fn frame(generator: &AVAssetImageGenerator, seconds: f64) -> Result<Retained<CGImage>, Retained<NSError>> {
    // SAFETY: any number of seconds and any positive timescale are fine.
    let time = unsafe { CMTime::with_seconds(seconds, 600) };
    // SAFETY: the actual time is optional.
    unsafe { generator.copyCGImageAtTime_actualTime_error(time, ptr::null_mut()) }
}

/// `{GIF: {key: value}}`, the way ImageIO nests what belongs to a format.
fn gif_properties(
    key: &CFString,
    value: &CFNumber,
) -> CFRetained<CFDictionary<CFString, CFDictionary<CFString, CFNumber>>> {
    let properties = CFDictionary::from_slices(&[key], &[value]);
    // SAFETY: the constant is valid for the life of the process.
    CFDictionary::from_slices(&[unsafe { kCGImagePropertyGIFDictionary }], &[&*properties])
}
