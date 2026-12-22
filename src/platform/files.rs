//! Paths, URLs and files.

use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::LazyLock;

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{
    NSArray, NSData, NSDataWritingOptions, NSFileManager, NSSearchPathDirectory, NSSearchPathDomainMask, NSString,
    NSTemporaryDirectory, NSURL,
};

use crate::error::AppError;

/// ShareMac's folder in ~/Library/Application Support, created on first use.
pub fn app_support() -> PathBuf {
    static DIRECTORY: LazyLock<PathBuf> = LazyLock::new(|| {
        let manager = NSFileManager::defaultManager();
        let directory = manager
            .URLsForDirectory_inDomains(
                NSSearchPathDirectory::ApplicationSupportDirectory,
                NSSearchPathDomainMask::UserDomainMask,
            )
            .firstObject()
            .and_then(|url| url.to_file_path())
            .expect("every user has an Application Support folder")
            .join("ShareMac");
        let url = file_url(&directory);
        // A failure here shows up as an error of the first write into the folder.
        // SAFETY: there are no attributes whose types could be wrong.
        let _ = unsafe { manager.createDirectoryAtURL_withIntermediateDirectories_attributes_error(&url, true, None) };
        directory
    });
    DIRECTORY.clone()
}

pub fn temp_dir() -> PathBuf {
    PathBuf::from(NSTemporaryDirectory().to_string())
}

pub fn file_url(path: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

/// The path of the file at `url`, spelled as the URL has it. `to_file_path` would take accents apart.
pub fn path_of(url: &NSURL) -> Option<PathBuf> {
    url.path().map(|path| PathBuf::from(path.to_string()))
}

/// `link` as a web address, or `None` for anything that is not http(s) with a host. Links come back from servers, so
/// only these are ever opened.
pub fn web_url(link: &str) -> Option<Retained<NSURL>> {
    let url = NSURL::URLWithString(&NSString::from_str(link))?;
    let scheme = url.scheme()?.to_string();
    let is_web = scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https");
    (is_web && url.host()?.length() > 0).then_some(url)
}

/// Replaces the file at `path` in one step.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<(), AppError> {
    // SAFETY: the object borrows `data` without freeing it, only reads it, and is gone when this function returns.
    let contents = unsafe {
        NSData::initWithBytesNoCopy_length_freeWhenDone(NSData::alloc(), NonNull::from(data).cast(), data.len(), false)
    };
    contents.writeToURL_options_error(&file_url(path), NSDataWritingOptions::Atomic)?;
    Ok(())
}

/// Opens `url` in the default app.
pub fn open_url(url: &NSURL) {
    NSWorkspace::sharedWorkspace().openURL(url);
}

/// Opens the file or folder at `path` in the default app.
pub fn open_file(path: &Path) {
    open_url(&file_url(path));
}

/// Shows the file in Finder.
pub fn reveal(path: &Path) {
    NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[file_url(path)]));
}
