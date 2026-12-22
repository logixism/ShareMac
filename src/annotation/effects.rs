//! Renders pixelate / blur regions from the untouched source image.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_core_graphics::CGImage;
use objc2_core_image::{
    CIContext, CIFilter, CIImage, CIVector, kCIContextCacheIntermediates, kCIInputCenterKey, kCIInputImageKey,
    kCIInputRadiusKey, kCIInputScaleKey,
};
use objc2_foundation::{NSDictionary, NSNumber, NSObjectNSKeyValueCoding, ns_string};

use super::annotation::AnnotationTool;
use crate::platform::geometry::RectExt;
use crate::platform::graphics::cropped;
use crate::platform::{CGRect, Image};

thread_local! {
    static CONTEXT: Retained<CIContext> = {
        let off = NSNumber::new_bool(false);
        let values: [&AnyObject; 1] = [&off];
        // SAFETY: the option takes a boolean number.
        unsafe {
            let options = NSDictionary::from_slices(&[kCIContextCacheIntermediates], &values);
            CIContext::contextWithOptions(Some(&options))
        }
    };
}

/// The part of `source` under `rect` (points, `scale` pixels each) with the effect of `tool` applied.
pub fn render(tool: AnnotationTool, rect: CGRect, size: f64, source: &CGImage, scale: f64) -> Option<Image> {
    let name = match tool {
        AnnotationTool::Pixelate => ns_string!("CIPixellate"),
        AnnotationTool::Blur => ns_string!("CIGaussianBlur"),
        _ => return None,
    };
    let crop = cropped(source, rect, scale)?;
    // SAFETY: both filters exist on every supported system, and each key gets a value of the type it documents.
    unsafe {
        let input = CIImage::imageWithCGImage(&crop);
        let extent = input.extent();
        let filter = CIFilter::filterWithName(name)?;
        // Clamping repeats the border pixels outwards, so the edges don't fade into transparency.
        filter.setValue_forKey(Some(&input.imageByClampingToExtent()), kCIInputImageKey);
        if tool == AnnotationTool::Pixelate {
            let block = NSNumber::new_f64((size * 2.5).max(6.0) * scale);
            filter.setValue_forKey(Some(&block), kCIInputScaleKey);
            let center = CIVector::vectorWithX_Y(extent.min_x(), extent.min_y());
            filter.setValue_forKey(Some(&center), kCIInputCenterKey);
        } else {
            let radius = NSNumber::new_f64((size * 2.0).max(4.0) * scale);
            filter.setValue_forKey(Some(&radius), kCIInputRadiusKey);
        }
        let output = filter.outputImage()?.imageByCroppingToRect(extent);
        CONTEXT.with(|context| context.createCGImage_fromRect(&output, extent)).map(Image::from)
    }
}
