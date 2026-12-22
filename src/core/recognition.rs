//! On-device OCR and QR/barcode reading via Vision.

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_foundation::{NSArray, NSDictionary, NSError};
use objc2_vision::{
    VNDetectBarcodesRequest, VNImageRequestHandler, VNRecognizeTextRequest, VNRequest, VNRequestTextRecognitionLevel,
};

use crate::platform::geometry::RectExt;
use crate::platform::task::{self, Priority};
use crate::platform::{CGRect, Image, SendBox, log};

#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub struct Recognition {
    pub text: String,
    pub codes: Vec<String>,
}

impl Recognition {
    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.codes.is_empty()
    }

    /// What goes to the clipboard: recognized text, or barcode payloads when there is no text.
    pub fn combined(&self) -> String {
        if self.text.is_empty() { self.codes.join("\n") } else { self.text.clone() }
    }
}

/// The text and codes in `image`; empty when Vision fails.
pub async fn recognize(image: Image, priority: Priority) -> Recognition {
    let image = SendBox(image);
    task::background(priority, move || {
        perform(&image.into_inner()).unwrap_or_else(|error| {
            log(&format!("OCR failed: {error:?}"));
            Recognition::default()
        })
    })
    .await
}

fn perform(image: &Image) -> Result<Recognition, Retained<NSError>> {
    let text_request = VNRecognizeTextRequest::new();
    text_request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
    text_request.setUsesLanguageCorrection(true);
    text_request.setAutomaticallyDetectsLanguage(true);
    // SAFETY: a plain initializer without requirements.
    let barcode_request = unsafe { VNDetectBarcodesRequest::new() };
    // SAFETY: the options are empty, so there are no values of a wrong type.
    let handler = unsafe {
        VNImageRequestHandler::initWithCGImage_options(VNImageRequestHandler::alloc(), image, &NSDictionary::new())
    };
    let requests: [&VNRequest; 2] = [&text_request, &barcode_request];
    handler.performRequests_error(&NSArray::from_slice(&requests))?;

    let mut lines = Vec::new();
    for observation in text_request.results().into_iter().flatten() {
        if let Some(candidate) = observation.topCandidates(1).firstObject() {
            // SAFETY: a getter without requirements.
            let bounds = unsafe { observation.boundingBox() };
            insert_line(&mut lines, bounds, candidate.string().to_string());
        }
    }
    let lines: Vec<String> = lines.into_iter().map(|(_, line)| line).collect();

    let mut codes = Vec::new();
    // SAFETY: a getter without requirements.
    for observation in unsafe { barcode_request.results() }.into_iter().flatten() {
        // SAFETY: a getter without requirements.
        if let Some(payload) = unsafe { observation.payloadStringValue() } {
            let payload = payload.to_string();
            if !codes.contains(&payload) {
                codes.push(payload);
            }
        }
    }
    Ok(Recognition { text: lines.join("\n"), codes })
}

/// Adds a line to `lines`, which are in reading order.
///
/// An insertion sort, because "on the same line" is a tolerance and so not transitive: the standard sorts may panic on
/// such an order. Vision reports lines from top to bottom, so there is little to move.
fn insert_line(lines: &mut Vec<(CGRect, String)>, bounds: CGRect, text: String) {
    let index = lines.iter().rposition(|(other, _)| !reads_before(bounds, *other)).map_or(0, |last| last + 1);
    lines.insert(index, (bounds, text));
}

/// Top to bottom, then left to right (Vision uses a bottom-left origin).
fn reads_before(a: CGRect, b: CGRect) -> bool {
    if (a.mid_y() - b.mid_y()).abs() > 0.01 { a.mid_y() > b.mid_y() } else { a.min_x() < b.min_x() }
}
