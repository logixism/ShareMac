//! The encodings ShareX uses in query strings and request bodies.

use std::fmt::Write;

use objc2_foundation::NSString;

/// `name=value&...` as ShareX builds query strings and form bodies: names verbatim, values form-encoded, and an empty
/// value leaves the bare name.
pub fn query(pairs: &[(String, String)]) -> String {
    let mut output = String::new();
    for (index, (name, value)) in pairs.iter().enumerate() {
        if index > 0 {
            output.push('&');
        }
        output.push_str(name);
        if !value.is_empty() {
            output.push('=');
            output.push_str(&form_encoded(value));
        }
    }
    output
}

/// .NET's `HttpUtility.UrlEncode`: space becomes `+`, `-_.!*()` and alphanumerics stay, the rest is `%xx`.
pub fn form_encoded(text: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'*' | b'(' | b')' => {
                output.push(char::from(byte));
            }
            b' ' => output.push('+'),
            _ => {
                output.push('%');
                output.push(char::from(HEX[usize::from(byte >> 4)]));
                output.push(char::from(HEX[usize::from(byte & 0x0F)]));
            }
        }
    }
    output
}

/// Text with malformed percent escapes only has its `+` signs turned into spaces.
pub fn form_decoded(text: &str) -> String {
    let spaced = text.replace('+', " ");
    if !spaced.contains('%') {
        return spaced;
    }
    match NSString::from_str(&spaced).stringByRemovingPercentEncoding() {
        Some(decoded) => decoded.to_string(),
        None => spaced,
    }
}

/// The inside of a JSON string literal, escaped like Json.NET does.
pub fn json(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            '\u{08}' => output.push_str("\\b"),
            '\u{0C}' => output.push_str("\\f"),
            '\u{00}'..='\u{1F}' | '\u{85}' | '\u{2028}' | '\u{2029}' => {
                // Writing to a String cannot fail.
                let _ = write!(output, "\\u{:04x}", u32::from(character));
            }
            _ => output.push(character),
        }
    }
    output
}

/// XML text or attribute content, escaped like .NET's `SecurityElement.Escape`.
pub fn xml(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\'' => output.push_str("&apos;"),
            '&' => output.push_str("&amp;"),
            _ => output.push(character),
        }
    }
    output
}
