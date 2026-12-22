//! Errors whose `Display` is the text shown to the user.

use std::fmt;

use objc2::rc::Retained;
use objc2_foundation::{NSCocoaErrorDomain, NSError, NSURLErrorCancelled, NSURLErrorDomain};

#[derive(Debug)]
pub enum AppError {
    Capture(CaptureError),
    Upload(UploadError),
    Cocoa(Retained<NSError>),
}

impl AppError {
    /// `CocoaError(.fileWriteUnknown)`.
    pub fn file_write_unknown() -> Self {
        const FILE_WRITE_UNKNOWN: isize = 512;
        // SAFETY: the domain constant is valid for the life of the process; there is no user info.
        AppError::Cocoa(unsafe { NSError::errorWithDomain_code_userInfo(NSCocoaErrorDomain, FILE_WRITE_UNKNOWN, None) })
    }

    /// True when a URL session task was cancelled.
    pub fn is_cancelled(&self) -> bool {
        match self {
            // SAFETY: the domain constant is valid for the life of the process.
            AppError::Cocoa(error) => {
                error.code() == NSURLErrorCancelled && *error.domain() == *unsafe { NSURLErrorDomain }
            }
            _ => false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CaptureError {
    PermissionDenied,
    NoDisplay,
    WindowNotFound,
    NoActiveWindow,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum UploadError {
    /// The uploader definition cannot be read.
    InvalidUploader(String),
    /// A required setting is missing or cannot be used for this upload; the text is ready to show.
    Configuration(String),
    /// The uploader uses a syntax function that needs UI the engine does not have, e.g. `select`.
    UnsupportedFunction(String),
    /// Unknown or malformed custom uploader syntax.
    Syntax(String),
    /// The upload needs bytes but the input carries none.
    MissingData,
    /// The server answered, but the response could not be interpreted.
    InvalidResponse(String),
    /// The server refused the upload or returned no link; the message is ready to show.
    Rejected { status: i64, message: String },
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AppError::Capture(error) => error.fmt(f),
            AppError::Upload(error) => error.fmt(f),
            AppError::Cocoa(error) => error.localizedDescription().fmt(f),
        }
    }
}

impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            CaptureError::PermissionDenied => {
                "ShareMac needs Screen Recording permission. Enable it in System Settings › Privacy & Security › \
                 Screen & System Audio Recording, then try again."
            }
            CaptureError::NoDisplay => "No display is available for capture.",
            CaptureError::WindowNotFound => "That window is no longer available.",
            CaptureError::NoActiveWindow => "There is no window to capture.",
        })
    }
}

impl fmt::Display for UploadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UploadError::InvalidUploader(detail) => write!(f, "Invalid uploader: {detail}"),
            UploadError::Configuration(detail) => f.write_str(detail),
            UploadError::UnsupportedFunction(name) => {
                write!(f, "The uploader uses {{{name}}}, which is not supported.")
            }
            UploadError::Syntax(detail) => write!(f, "Uploader syntax error: {detail}"),
            UploadError::MissingData => f.write_str("There is nothing to upload."),
            UploadError::InvalidResponse(detail) => write!(f, "Unexpected server response: {detail}"),
            UploadError::Rejected { message, .. } => f.write_str(message),
        }
    }
}

impl std::error::Error for AppError {}
impl std::error::Error for CaptureError {}
impl std::error::Error for UploadError {}

impl From<CaptureError> for AppError {
    fn from(error: CaptureError) -> Self {
        AppError::Capture(error)
    }
}

impl From<UploadError> for AppError {
    fn from(error: UploadError) -> Self {
        AppError::Upload(error)
    }
}

impl From<Retained<NSError>> for AppError {
    fn from(error: Retained<NSError>) -> Self {
        AppError::Cocoa(error)
    }
}
