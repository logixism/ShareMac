//! What an upload takes and gives.

use std::path::PathBuf;
use std::sync::Arc;

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_core_foundation::{CFString, kCFStringEncodingInvalidId};
use objc2_foundation::{NSData, NSHTTPURLResponse, NSString};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum UploadKind {
    Image,
    Text,
    File,
    UrlShortener,
}

impl UploadKind {
    pub const ALL: [UploadKind; 4] = [UploadKind::Image, UploadKind::Text, UploadKind::File, UploadKind::UrlShortener];

    /// The name used in uploads.json: "image", "text", "file", "urlShortener".
    pub fn raw(self) -> &'static str {
        match self {
            UploadKind::Image => "image",
            UploadKind::Text => "text",
            UploadKind::File => "file",
            UploadKind::UrlShortener => "urlShortener",
        }
    }

    /// What the destination picker for this kind is called.
    pub fn title(self) -> &'static str {
        match self {
            UploadKind::Image => "Images",
            UploadKind::Text => "Text",
            UploadKind::File => "Files and recordings",
            UploadKind::UrlShortener => "URL shortener",
        }
    }
}

/// Bytes to send; `None` when only shortening a URL.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Source {
    File(PathBuf),
    Data(Vec<u8>),
    None,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct UploadInput {
    pub source: Source,
    /// e.g. "Shot.png"; value of `{filename}`.
    pub file_name: String,
    /// e.g. "image/png".
    pub mime_type: String,
    /// Value of `{input}`: the text being uploaded or the URL being shortened; "" otherwise.
    pub input: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct UploadResult {
    pub url: String,
    pub thumbnail_url: Option<String>,
    pub deletion_url: Option<String>,
}

/// Fraction 0...1 of the request body sent so far; called on an arbitrary thread.
pub type Progress = Arc<dyn Fn(f64) + Send + Sync>;

/// Body of an outgoing request. A file is streamed from disk, never loaded into memory.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Body {
    None,
    Data(Vec<u8>),
    File(PathBuf),
}

/// A completed HTTP exchange.
pub struct Response {
    pub http: Retained<NSHTTPURLResponse>,
    pub data: Vec<u8>,
    /// Body decoded with the charset the server declared, UTF-8 otherwise, without a leading BOM.
    pub text: String,
}

impl Response {
    pub fn new(http: Retained<NSHTTPURLResponse>, data: Vec<u8>) -> Self {
        let mut text = decode(&data, http.textEncodingName().as_deref());
        if text.starts_with('\u{FEFF}') {
            text.remove(0);
        }
        Self { http, data, text }
    }

    pub fn status(&self) -> i64 {
        self.http.statusCode() as i64
    }

    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status())
    }

    /// Status code plus a short excerpt of the body, for error messages.
    pub fn summary(&self) -> String {
        let status = self.status();
        let text = collapse_whitespace(prefix(&self.text, 400));
        match prefix(&text, 200) {
            "" => format!("HTTP {status}"),
            excerpt => format!("HTTP {status}: {excerpt}"),
        }
    }
}

fn decode(data: &[u8], charset: Option<&NSString>) -> String {
    charset.and_then(|charset| decode_as(data, charset)).unwrap_or_else(|| String::from_utf8_lossy(data).into_owned())
}

/// `None` when `charset` is unknown or `data` is not valid in it.
fn decode_as(data: &[u8], charset: &NSString) -> Option<String> {
    let encoding = CFString::from_str(&charset.to_string()).convert_iana_char_set_name_to_encoding();
    if encoding == kCFStringEncodingInvalidId {
        return None;
    }
    let encoding = CFString::convert_encoding_to_ns_string_encoding(encoding) as usize;
    let text = NSString::initWithData_encoding(NSString::alloc(), &NSData::with_bytes(data), encoding)?;
    Some(text.to_string())
}

/// The first `count` grapheme clusters of `text`.
fn prefix(text: &str, count: usize) -> &str {
    text.grapheme_indices(true).nth(count).map_or(text, |(end, _)| &text[..end])
}

/// `text` with every run of whitespace replaced by one space, and none at either end. A grapheme cluster counts as
/// whitespace when its first scalar does.
pub(super) fn collapse_whitespace(text: &str) -> String {
    let mut collapsed = String::with_capacity(text.len());
    let mut follows_space = false;
    for cluster in text.graphemes(true) {
        if cluster.starts_with(char::is_whitespace) {
            follows_space = true;
            continue;
        }
        if follows_space && !collapsed.is_empty() {
            collapsed.push(' ');
        }
        follows_space = false;
        collapsed.push_str(cluster);
    }
    collapsed
}

/// Strict percent-encoding: RFC 3986 unreserved characters stay, every other UTF-8 byte becomes `%XX`. This is both
/// ShareX's URL encoding of `{input}`/`{filename}` and the `UriEncode` AWS Signature V4 prescribes.
pub fn percent_encode(text: &str, keep_slashes: bool) -> String {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => encoded.push(char::from(byte)),
            b'/' if keep_slashes => encoded.push('/'),
            _ => {
                encoded.push('%');
                encoded.push(char::from(DIGITS[usize::from(byte >> 4)]));
                encoded.push(char::from(DIGITS[usize::from(byte & 0x0F)]));
            }
        }
    }
    encoded
}
