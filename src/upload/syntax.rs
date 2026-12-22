//! ShareX's custom uploader syntax: `{name}` or `{name:argument|argument}`, nestable, with `\` making the next
//! character literal. Parsing mirrors ShareX, including that an unescaped `}` or `|` outside a function ends the text.

use std::ptr;

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_core_foundation::{CFBoolean, CFType};
use objc2_foundation::{
    NSArray, NSData, NSDataBase64EncodingOptions, NSDictionary, NSJSONReadingOptions, NSJSONSerialization,
    NSMatchingOptions, NSNotFound, NSNull, NSNumber, NSRange, NSRegularExpression, NSRegularExpressionOptions,
    NSString, NSXMLDocument, NSXMLNodeOptions,
};
use unicode_segmentation::UnicodeSegmentation;

use super::types::{Response, percent_encode};
use crate::error::UploadError;

#[derive(Clone, Copy)]
pub struct Syntax<'a> {
    pub file_name: &'a str,
    pub input: &'a str,
    /// Present while the output fields are evaluated; the response functions need it.
    pub response: Option<&'a Response>,
    /// Percent-encodes `{input}` and `{filename}`, as ShareX does in the request URL and the output fields.
    pub url_encodes: bool,
}

impl Syntax<'_> {
    pub fn evaluate(&self, text: &str) -> Result<String, UploadError> {
        if !text.contains(['{', '}', '|', '\\']) {
            return Ok(text.to_owned());
        }
        self.parse(text, &mut 0, false)
    }

    /// Parses up to the `}` or `|` that ends the current text, function name or argument, leaving `index` on it.
    fn parse(&self, text: &str, index: &mut usize, in_function: bool) -> Result<String, UploadError> {
        let mut output = String::new();
        while let Some(character) = text[*index..].chars().next() {
            match character {
                '{' => {
                    *index += 1;
                    output.push_str(&self.parse(text, index, true)?);
                    // Skips the character that ended the function, if the text did not end first.
                    if *index < text.len() {
                        *index += 1;
                    }
                }
                '}' | '|' => break,
                '\\' => {
                    *index += 1;
                    if let Some(literal) = text[*index..].chars().next() {
                        output.push(literal);
                        *index += literal.len_utf8();
                    }
                }
                ':' if in_function => {
                    let mut arguments = Vec::new();
                    loop {
                        *index += 1;
                        arguments.push(self.parse(text, index, false)?);
                        if !text[*index..].starts_with('|') {
                            break;
                        }
                    }
                    return self.call(&output, &arguments);
                }
                _ => {
                    output.push(character);
                    *index += character.len_utf8();
                }
            }
        }
        if in_function { self.call(&output, &[]) } else { Ok(output) }
    }

    fn call(&self, name: &str, arguments: &[String]) -> Result<String, UploadError> {
        let require = |count: usize| {
            if arguments.len() >= count {
                return Ok(());
            }
            let plural = if count == 1 { "" } else { "s" };
            Err(UploadError::Syntax(format!("{{{name}}} needs at least {count} parameter{plural}.")))
        };
        let reply = || {
            self.response.ok_or_else(|| {
                UploadError::Syntax(format!(
                    "{{{name}}} reads the response and only works in URL, ThumbnailURL, DeletionURL and ErrorMessage."
                ))
            })
        };
        let encoded = |value: &str| if self.url_encodes { percent_encode(value, false) } else { value.to_owned() };
        match name.to_lowercase().as_str() {
            "" => Err(UploadError::Syntax("A function name cannot be empty.".to_owned())),
            "input" => Ok(encoded(self.input)),
            "filename" => Ok(encoded(self.file_name)),
            "response" => Ok(reply()?.text.clone()),
            "responseurl" => {
                Ok(reply()?.http.URL().and_then(|url| url.absoluteString()).map_or_else(String::new, |s| s.to_string()))
            }
            "header" => {
                require(1)?;
                let value = reply()?.http.valueForHTTPHeaderField(&NSString::from_str(&arguments[0]));
                Ok(value.map_or_else(String::new, |value| value.to_string()))
            }
            "json" => {
                require(1)?;
                match arguments {
                    [path] => json(&reply()?.text, path),
                    _ => json(&arguments[0], &arguments[1]),
                }
            }
            "xml" => {
                require(1)?;
                match arguments {
                    [xpath] => xml(&reply()?.text, xpath),
                    _ => xml(&arguments[0], &arguments[1]),
                }
            }
            "regex" => {
                require(1)?;
                match arguments {
                    [pattern] => regex(&reply()?.text, pattern, ""),
                    [pattern, group] => regex(&reply()?.text, pattern, group),
                    _ => regex(&arguments[0], &arguments[1], &arguments[2]),
                }
            }
            "random" => {
                require(2)?;
                Ok(arguments[random_index(arguments.len())].clone())
            }
            "base64" => {
                require(1)?;
                let data = NSData::with_bytes(arguments[0].as_bytes());
                Ok(data.base64EncodedStringWithOptions(NSDataBase64EncodingOptions::empty()).to_string())
            }
            "select" | "inputbox" | "prompt" | "outputbox" => {
                Err(UploadError::UnsupportedFunction(format!("{{{name}}}")))
            }
            _ => Err(UploadError::Syntax(format!("Invalid function name: {name}"))),
        }
    }
}

enum PathStep<'a> {
    Key(&'a str),
    Index(i64),
}

/// The JSONPath subset uploaders rely on: `a.b`, `a[0].b`, `a['b']`, with an optional leading `$` or `$.`.
fn path_steps(path: &str) -> Result<Vec<PathStep<'_>>, UploadError> {
    let unsupported = || UploadError::Syntax(format!("Unsupported JSONPath: {path}"));
    let mut steps = Vec::new();
    let mut rest = path;
    if first_character(rest) == Some("$") {
        rest = &rest[1..];
    }
    while let Some(first) = first_character(rest) {
        match first {
            "." => {
                rest = &rest[1..];
                if matches!(first_character(rest), None | Some(".")) {
                    return Err(unsupported());
                }
            }
            "[" => {
                let (content, tail) = split_once(&rest[1..], "]").ok_or_else(unsupported)?;
                steps.push(match content.parse() {
                    Ok(index) => PathStep::Index(index),
                    Err(_) => PathStep::Key(unquoted(content).ok_or_else(unsupported)?),
                });
                rest = tail;
            }
            _ => {
                let end = rest.grapheme_indices(true).find(|(_, character)| matches!(*character, "." | "["));
                let (key, tail) = rest.split_at(end.map_or(rest.len(), |(at, _)| at));
                if key == "*" {
                    return Err(unsupported());
                }
                steps.push(PathStep::Key(key));
                rest = tail;
            }
        }
    }
    Ok(steps)
}

/// The inside of a single- or double-quoted text.
fn unquoted(text: &str) -> Option<&str> {
    ['\'', '"'].into_iter().find_map(|quote| text.strip_prefix(quote)?.strip_suffix(quote))
}

fn json(input: &str, path: &str) -> Result<String, UploadError> {
    if input.is_empty() || path.is_empty() {
        return Ok(String::new());
    }
    let steps = path_steps(path)?;
    let mut value = Some(parse_json(input.as_bytes()).ok_or_else(|| {
        UploadError::InvalidResponse(format!("{{json:{path}}} was applied to text that is not JSON."))
    })?);
    for step in steps {
        let Some(parent) = value else { return Ok(String::new()) };
        value = match step {
            PathStep::Key(key) => parent
                .downcast_ref::<NSDictionary>()
                .and_then(|dictionary| dictionary.objectForKey(&NSString::from_str(key))),
            PathStep::Index(index) => parent.downcast_ref::<NSArray>().and_then(|array| {
                let index = usize::try_from(index).ok().filter(|index| *index < array.len())?;
                Some(array.objectAtIndex(index))
            }),
        };
    }
    let Some(value) = value else { return Ok(String::new()) };
    if let Some(text) = value.downcast_ref::<NSString>() {
        Ok(text.to_string())
    } else if let Some(number) = value.downcast_ref::<NSNumber>() {
        Ok(json_bool(number).map_or_else(|| number.stringValue().to_string(), |flag| bool_text(flag).to_owned()))
    } else if value.downcast_ref::<NSNull>().is_some() {
        Ok(String::new())
    } else {
        Err(UploadError::InvalidResponse(format!("{{json:{path}}} does not select a single value.")))
    }
}

fn xml(input: &str, xpath: &str) -> Result<String, UploadError> {
    if input.is_empty() || xpath.is_empty() {
        return Ok(String::new());
    }
    let document = NSXMLDocument::initWithXMLString_options_error(
        NSXMLDocument::alloc(),
        &NSString::from_str(input),
        NSXMLNodeOptions::NodeLoadExternalEntitiesNever,
    )
    .map_err(|_| UploadError::InvalidResponse(format!("{{xml:{xpath}}} was applied to text that is not XML.")))?;
    let nodes = document
        .nodesForXPath_error(&NSString::from_str(xpath))
        .map_err(|_| UploadError::Syntax(format!("Invalid XPath: {xpath}")))?;
    Ok(nodes.firstObject().and_then(|node| node.stringValue()).map_or_else(String::new, |text| text.to_string()))
}

fn regex(input: &str, pattern: &str, group: &str) -> Result<String, UploadError> {
    if input.is_empty() || pattern.is_empty() {
        return Ok(String::new());
    }
    let expression = NSRegularExpression::regularExpressionWithPattern_options_error(
        &NSString::from_str(pattern),
        NSRegularExpressionOptions::empty(),
    )
    .map_err(|_| UploadError::Syntax(format!("Invalid regular expression: {pattern}")))?;
    let input = NSString::from_str(input);
    let whole = NSRange::new(0, input.length());
    let Some(found) = expression.firstMatchInString_options_range(&input, NSMatchingOptions::empty(), whole) else {
        return Ok(String::new());
    };
    let range = if group.is_empty() {
        found.range()
    } else if let Ok(number) = group.parse::<i64>() {
        match usize::try_from(number) {
            Ok(number) if number <= expression.numberOfCaptureGroups() => found.rangeAtIndex(number),
            _ => return Ok(String::new()),
        }
    } else {
        found.rangeWithName(&NSString::from_str(group))
    };
    // A group that took no part in the match, and a name the pattern does not define, have no location.
    if range.location == NSNotFound as usize {
        return Ok(String::new());
    }
    Ok(input.substringWithRange(range).to_string())
}

/// Reads JSON or JSON5; any value may be at the top.
pub(super) fn parse_json(data: &[u8]) -> Option<Retained<AnyObject>> {
    let options = NSJSONReadingOptions::JSON5Allowed | NSJSONReadingOptions::FragmentsAllowed;
    NSJSONSerialization::JSONObjectWithData_options_error(&NSData::with_bytes(data), options).ok()
}

/// The value of a number that was `true` or `false` in the JSON text.
pub(super) fn json_bool(number: &NSNumber) -> Option<bool> {
    // SAFETY: every NSNumber is a CoreFoundation object, a CFBoolean or a CFNumber.
    let value: &CFType = unsafe { &*ptr::from_ref(number).cast() };
    value.downcast_ref::<CFBoolean>().map(CFBoolean::as_bool)
}

/// A boolean the way Json.NET, which ShareX reads JSON with, converts it to text.
pub(super) fn bool_text(flag: bool) -> &'static str {
    if flag { "True" } else { "False" }
}

pub(super) fn random_index(count: usize) -> usize {
    // SAFETY: the function has no preconditions.
    unsafe { libc::arc4random_uniform(count as u32) as usize }
}

/// The first user-perceived character. A delimiter carrying a combining mark is not that delimiter.
fn first_character(text: &str) -> Option<&str> {
    text.graphemes(true).next()
}

/// Whether the ASCII character before byte `end` stands on its own, without a combining mark after it.
pub(super) fn ends_character(text: &str, end: usize) -> bool {
    first_character(&text[end - 1..]).is_some_and(|character| character.len() == 1)
}

/// The text before and after the first user-perceived character equal to `separator`.
pub(super) fn split_once<'a>(text: &'a str, separator: &str) -> Option<(&'a str, &'a str)> {
    let (at, _) = text.grapheme_indices(true).find(|(_, character)| *character == separator)?;
    Some((&text[..at], &text[at + separator.len()..]))
}

/// The pieces of `text` between the user-perceived characters equal to `separator`; empty pieces are kept.
pub(super) fn split<'a>(text: &'a str, separator: &str) -> Vec<&'a str> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while let Some((piece, tail)) = split_once(rest, separator) {
        pieces.push(piece);
        rest = tail;
    }
    pieces.push(rest);
    pieces
}
