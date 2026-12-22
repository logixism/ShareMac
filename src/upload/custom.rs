//! ShareX custom uploaders (`.sxcu`), evaluated the way ShareX evaluates them.

use std::collections::{BTreeMap, BTreeSet};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{
    NSArray, NSComparisonResult, NSDictionary, NSMutableURLRequest, NSNumber, NSRange, NSString,
    NSStringCompareOptions, NSURL, NSURLComponents, ns_string,
};
use serde::de::Error as _;
use serde::ser::SerializeMap;
use serde_json::{Map, Value};
use unicode_segmentation::UnicodeSegmentation;

use super::syntax::{Syntax, bool_text, ends_character, json_bool, parse_json, split, split_once};
use super::transport::{self, FilePart, MultipartForm};
use super::types::{Body, Progress, Response, Source, UploadInput, UploadKind, UploadResult};
use super::{escaping, name_codes};
use crate::error::{AppError, UploadError};

/// The first ShareX release with the `{...}` syntax; stamped on migrated uploaders so they migrate only once.
const SYNTAX_VERSION: &str = "14.0.0";

/// In ShareX's enum order; files may carry the numeric value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

/// In ShareX's enum order; files may carry the numeric value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BodyKind {
    None,
    MultipartFormData,
    FormUrlEncoded,
    Json,
    Xml,
    Binary,
}

impl Method {
    const ALL: [Method; 5] = [Method::Get, Method::Post, Method::Put, Method::Patch, Method::Delete];

    fn raw(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
        }
    }
}

impl BodyKind {
    const ALL: [BodyKind; 6] = [
        BodyKind::None,
        BodyKind::MultipartFormData,
        BodyKind::FormUrlEncoded,
        BodyKind::Json,
        BodyKind::Xml,
        BodyKind::Binary,
    ];

    fn raw(self) -> &'static str {
        match self {
            BodyKind::None => "None",
            BodyKind::MultipartFormData => "MultipartFormData",
            BodyKind::FormUrlEncoded => "FormURLEncoded",
            BodyKind::Json => "JSON",
            BodyKind::Xml => "XML",
            BodyKind::Binary => "Binary",
        }
    }
}

/// `Serialize` writes what ShareX writes; `Deserialize` runs the same lenient reading and migration as `from_sxcu`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CustomUploader {
    pub version: String,
    pub name: String,
    /// Comma-separated ShareX flags, e.g. "ImageUploader, FileUploader".
    pub destination_type: String,
    pub request_method: Method,
    pub request_url: String,
    pub parameters: BTreeMap<String, String>,
    pub headers: BTreeMap<String, String>,
    pub body: BodyKind,
    pub arguments: BTreeMap<String, String>,
    pub file_form_name: String,
    pub data: String,
    pub url: String,
    pub thumbnail_url: String,
    pub deletion_url: String,
    pub error_message: String,
}

pub enum Payload {
    Body { body: Body, content_type: Option<String> },
    Form(MultipartForm),
}

impl Payload {
    pub fn content_type(&self) -> Option<String> {
        match self {
            Payload::Body { content_type, .. } => content_type.clone(),
            Payload::Form(form) => Some(form.content_type()),
        }
    }
}

/// Writes what ShareX writes: empty and default members are left out, so the result imports into ShareX.
impl serde::Serialize for CustomUploader {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        fn put<M: SerializeMap>(map: &mut M, key: &str, value: &str) -> Result<(), M::Error> {
            if value.is_empty() { Ok(()) } else { map.serialize_entry(key, value) }
        }
        fn put_table<M: SerializeMap>(
            map: &mut M,
            key: &str,
            table: &BTreeMap<String, String>,
        ) -> Result<(), M::Error> {
            if table.is_empty() { Ok(()) } else { map.serialize_entry(key, table) }
        }
        let mut map = serializer.serialize_map(None)?;
        put(&mut map, "Version", &self.version)?;
        put(&mut map, "Name", &self.name)?;
        put(&mut map, "DestinationType", &self.destination_type)?;
        map.serialize_entry("RequestMethod", self.request_method.raw())?;
        put(&mut map, "RequestURL", &self.request_url)?;
        put_table(&mut map, "Parameters", &self.parameters)?;
        put_table(&mut map, "Headers", &self.headers)?;
        if self.body != BodyKind::None {
            map.serialize_entry("Body", self.body.raw())?;
        }
        put_table(&mut map, "Arguments", &self.arguments)?;
        put(&mut map, "FileFormName", &self.file_form_name)?;
        put(&mut map, "Data", &self.data)?;
        put(&mut map, "URL", &self.url)?;
        put(&mut map, "ThumbnailURL", &self.thumbnail_url)?;
        put(&mut map, "DeletionURL", &self.deletion_url)?;
        put(&mut map, "ErrorMessage", &self.error_message)?;
        map.end()
    }
}

impl<'de> serde::Deserialize<'de> for CustomUploader {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_value(&Value::deserialize(deserializer)?).map_err(D::Error::custom)
    }
}

impl CustomUploader {
    /// Parses a `.sxcu` file, then applies ShareX's backward-compatibility migration.
    pub fn from_sxcu(data: &[u8]) -> Result<Self, UploadError> {
        let document = parse_json(data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data)).ok_or_else(not_an_uploader)?;
        Self::from_value(&to_value(&document))
    }

    fn from_value(document: &Value) -> Result<Self, UploadError> {
        let members = document.as_object().ok_or_else(not_an_uploader)?;
        let version = text(members, "Version")?;
        let name = text(members, "Name")?;
        let destination = text(members, "DestinationType")?;
        let destination_type = destination.parse().map_or(destination, destination_names);
        let mut method = text(members, "RequestMethod")?;
        if method.is_empty() {
            // The name of the member before ShareX 14.
            method = text(members, "RequestType")?;
        }
        let request_method =
            if method.is_empty() { Method::Post } else { option(&Method::ALL, Method::raw, &method, "RequestMethod")? };
        let request_url = text(members, "RequestURL")?;
        let parameters = table(members, "Parameters")?;
        let headers = table(members, "Headers")?;
        let body = text(members, "Body")?;
        let body = if body.is_empty() { BodyKind::None } else { option(&BodyKind::ALL, BodyKind::raw, &body, "Body")? };
        let mut uploader = CustomUploader {
            version,
            name,
            destination_type,
            request_method,
            request_url,
            parameters,
            headers,
            body,
            arguments: table(members, "Arguments")?,
            file_form_name: text(members, "FileFormName")?,
            data: text(members, "Data")?,
            url: text(members, "URL")?,
            thumbnail_url: text(members, "ThumbnailURL")?,
            deletion_url: text(members, "DeletionURL")?,
            error_message: text(members, "ErrorMessage")?,
        };
        let regex_list: Vec<String> = match members.get("RegexList") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(patterns)) => patterns.iter().map(scalar).collect::<Result<_, _>>()?,
            Some(_) => return Err(not_an_uploader()),
        };
        uploader.migrate(&text(members, "ResponseType")?, &regex_list)?;
        Ok(uploader)
    }

    /// What the uploader is meant for; `URLSharingService` has no counterpart and is ignored.
    pub fn kinds(&self) -> BTreeSet<UploadKind> {
        self.destination_type
            .split(',')
            .filter_map(|flag| match trimmed(flag).to_lowercase().as_str() {
                "imageuploader" => Some(UploadKind::Image),
                "textuploader" => Some(UploadKind::Text),
                "fileuploader" => Some(UploadKind::File),
                "urlshortener" => Some(UploadKind::UrlShortener),
                _ => None,
            })
            .collect()
    }

    pub fn display_name(&self) -> String {
        if !self.name.is_empty() {
            return self.name.clone();
        }
        let host = NSURLComponents::componentsWithString(&NSString::from_str(&self.request_url))
            .and_then(|components| components.host())
            .map(|host| host.to_string())
            .filter(|host| !host.is_empty());
        let Some(host) = host else { return self.request_url.clone() };
        match host.split_at_checked(4) {
            Some((prefix, site)) if prefix.eq_ignore_ascii_case("www.") => site.to_owned(),
            _ => host,
        }
    }

    /// Uploads `input` and returns the links parsed from the response.
    ///
    /// ShareX runs an uploader as an image/file uploader, a text uploader or a URL shortener; here that follows from
    /// the input: no source shortens `input.input`, a source with a non-empty `input.input` is a text upload, any
    /// other source is a file upload.
    pub async fn upload(&self, input: &UploadInput, progress: Option<Progress>) -> Result<UploadResult, AppError> {
        let syntax = Syntax { file_name: &input.file_name, input: &input.input, response: None, url_encodes: false };
        let url = self.make_url(&syntax)?;
        let request = NSMutableURLRequest::requestWithURL(&url);
        request.setHTTPMethod(&NSString::from_str(self.request_method.raw()));
        let payload = self.make_payload(input, &syntax)?;
        if let Some(content_type) = payload.content_type() {
            request.setValue_forHTTPHeaderField(Some(&NSString::from_str(&content_type)), ns_string!("Content-Type"));
        }
        for (name, mut value) in self.evaluated(&self.headers, &syntax)? {
            // A header that only restates "multipart/form-data" must not drop the boundary the body is built with.
            if let Payload::Form(form) = &payload
                && name.eq_ignore_ascii_case("Content-Type")
            {
                let lowercase = value.to_lowercase();
                if lowercase.starts_with("multipart/") && !lowercase.contains("boundary=") {
                    value.push_str("; boundary=");
                    value.push_str(&form.boundary);
                }
            }
            request.setValue_forHTTPHeaderField(Some(&NSString::from_str(&value)), &NSString::from_str(&name));
        }
        let response = match payload {
            Payload::Body { body, .. } => transport::send(&request, body, progress).await?,
            Payload::Form(form) => transport::send_form(&request, form, progress).await?,
        };
        Ok(self.result_from(&response, &input.file_name)?)
    }

    pub fn make_url(&self, syntax: &Syntax<'_>) -> Result<Retained<NSURL>, UploadError> {
        const SCHEMES: [&str; 6] = ["http://", "https://", "ftp://", "ftps://", "file://", "//"];
        if self.request_url.is_empty() {
            return Err(UploadError::Configuration("Request URL must be configured.".to_owned()));
        }
        let mut address = Syntax { url_encodes: true, ..*syntax }.evaluate(&self.request_url)?;
        let lowercase = address.to_lowercase();
        if !SCHEMES.iter().any(|scheme| lowercase.starts_with(scheme)) {
            address.insert_str(0, "https://");
        }
        let query = escaping::query(&self.evaluated(&self.parameters, syntax)?);
        if !query.is_empty() {
            address.push(if address.contains('?') { '&' } else { '?' });
            address.push_str(&query);
        }
        NSURL::URLWithString_encodingInvalidCharacters(&NSString::from_str(&address), true)
            .filter(|url| {
                let scheme = url.scheme().map(|scheme| scheme.to_string().to_lowercase());
                matches!(scheme.as_deref(), Some("http" | "https")) && url.host().is_some()
            })
            .ok_or_else(|| UploadError::Configuration(format!("Request URL is not a valid web address: {address}")))
    }

    /// Name/value pairs in key order with name-pattern codes and syntax evaluated; entries without a name are dropped,
    /// as ShareX drops them.
    pub fn evaluated(
        &self,
        table: &BTreeMap<String, String>,
        syntax: &Syntax<'_>,
    ) -> Result<Vec<(String, String)>, UploadError> {
        table
            .iter()
            .filter(|(name, _)| !name.is_empty())
            .map(|(name, value)| Ok((name.clone(), syntax.evaluate(&name_codes::expand(value, true)?)?)))
            .collect()
    }

    /// ShareX decides per destination what travels as bytes: image and file uploads always send the file, a text upload
    /// only where the body has room for one (otherwise the text travels through `{input}`), and a URL shortener never
    /// does.
    pub fn make_payload(&self, input: &UploadInput, syntax: &Syntax<'_>) -> Result<Payload, UploadError> {
        let has_bytes = input.source != Source::None;
        let is_file_upload = has_bytes && input.input.is_empty();
        if is_file_upload && !matches!(self.body, BodyKind::MultipartFormData | BodyKind::Binary) {
            return Err(self.unusable_body());
        }
        let document = |text: String, content_type: &str| Payload::Body {
            body: Body::Data(text.into_bytes()),
            content_type: Some(content_type.to_owned()),
        };
        Ok(match self.body {
            BodyKind::None => Payload::Body { body: Body::None, content_type: None },
            BodyKind::MultipartFormData => {
                let fields = self.evaluated(&self.arguments, syntax)?;
                let file = if is_file_upload || (has_bytes && !self.file_form_name.is_empty()) {
                    if self.file_form_name.is_empty() {
                        return Err(UploadError::Configuration("File form name must be configured.".to_owned()));
                    }
                    Some(FilePart {
                        name: self.file_form_name.clone(),
                        file_name: input.file_name.clone(),
                        mime_type: input.mime_type.clone(),
                        source: input.source.clone(),
                    })
                } else {
                    None
                };
                Payload::Form(MultipartForm::new(fields, file))
            }
            BodyKind::FormUrlEncoded => document(
                escaping::query(&self.evaluated(&self.arguments, syntax)?),
                "application/x-www-form-urlencoded",
            ),
            BodyKind::Json => document(self.body_data(input, escaping::json)?, "application/json"),
            BodyKind::Xml => document(self.body_data(input, escaping::xml)?, "application/xml"),
            BodyKind::Binary => {
                let body = match &input.source {
                    Source::File(path) => Body::File(path.clone()),
                    Source::Data(data) => Body::Data(data.clone()),
                    Source::None => return Err(self.unusable_body()),
                };
                Payload::Body { body, content_type: Some(input.mime_type.clone()) }
            }
        })
    }

    fn unusable_body(&self) -> UploadError {
        UploadError::Configuration(format!(
            "The uploader's body type \"{}\" cannot be used for this kind of upload.",
            self.body.raw()
        ))
    }

    /// `Data` with name-pattern codes expanded and `{input}`/`{filename}` substituted. ShareX deliberately runs no
    /// other syntax here, so the braces of a JSON document need no escaping.
    fn body_data(&self, input: &UploadInput, escape: fn(&str) -> String) -> Result<String, UploadError> {
        let template = name_codes::expand(&self.data, false)?;
        let tokens = [("{input}", &input.input), ("{filename}", &input.file_name)];
        let mut output = String::with_capacity(template.len());
        let mut rest = template.as_str();
        while let Some(brace) = rest.find('{') {
            output.push_str(&rest[..brace]);
            rest = &rest[brace..];
            let token = tokens.iter().find(|(token, _)| {
                rest.get(..token.len()).is_some_and(|start| start.eq_ignore_ascii_case(token))
                    && ends_character(rest, token.len())
            });
            if let Some((token, value)) = token {
                output.push_str(&escape(value));
                rest = &rest[token.len()..];
            } else {
                output.push('{');
                rest = &rest[1..];
            }
        }
        output.push_str(rest);
        Ok(output)
    }

    pub fn result_from(&self, response: &Response, file_name: &str) -> Result<UploadResult, UploadError> {
        let syntax = Syntax { file_name, input: "", response: Some(response), url_encodes: true };
        if !response.is_success() {
            return Err(self.failure(response, &syntax));
        }
        let evaluate = |field: &str| syntax.evaluate(field).map(|text| trimmed(&text).to_owned());
        // An empty URL field means the response body is the link.
        let url = if self.url.is_empty() { trimmed(&response.text).to_owned() } else { evaluate(&self.url)? };
        if url.is_empty() {
            return Err(self.failure(response, &syntax));
        }
        let thumbnail_url = Some(evaluate(&self.thumbnail_url)?).filter(|link| !link.is_empty());
        let deletion_url = Some(evaluate(&self.deletion_url)?).filter(|link| !link.is_empty());
        Ok(UploadResult { url, thumbnail_url, deletion_url })
    }

    /// The uploader's own `ErrorMessage` when it yields text, else the status code and a body excerpt.
    fn failure(&self, response: &Response, syntax: &Syntax<'_>) -> UploadError {
        let own = syntax.evaluate(&self.error_message).unwrap_or_default();
        let message = match trimmed(&own) {
            "" if response.is_success() => format!("The server returned no link ({})", response.summary()),
            "" => response.summary(),
            own => own.to_owned(),
        };
        UploadError::Rejected { status: response.status(), message }
    }

    /// The migration ShareX 12.4 to 16.1 ran on load, plus the `RegexList` lookup ShareX 13.7 did at upload time.
    fn migrate(&mut self, response_type: &str, regex_list: &[String]) -> Result<(), UploadError> {
        self.move_query_into_parameters();
        if self.version.is_empty() || is_version_at_most(&self.version, "12.3.1") {
            // Before 12.4.0 the body followed from the method and the response source was an option of its own.
            if self.request_method == Method::Post {
                self.body = BodyKind::MultipartFormData;
            } else {
                self.body = BodyKind::None;
                for (name, value) in std::mem::take(&mut self.arguments) {
                    self.parameters.entry(name).or_insert(value);
                }
            }
            match response_type.to_lowercase().as_str() {
                "redirectionurl" => self.take_link_from("$responseurl$"),
                "locationheader" => self.take_link_from("$header:Location$"),
                "headers" => {
                    return Err(UploadError::InvalidUploader(
                        "ResponseType \"Headers\" is no longer supported; use {header:name} in URL instead.".to_owned(),
                    ));
                }
                _ => {}
            }
            self.version = "13.7.1".to_owned();
        }
        if is_version_at_most(&self.version, "13.7.1") {
            let convert = |text: &mut String| -> Result<(), UploadError> {
                *text = convert_legacy_syntax(text, regex_list)?;
                Ok(())
            };
            convert(&mut self.request_url)?;
            self.parameters.values_mut().try_for_each(convert)?;
            self.headers.values_mut().try_for_each(convert)?;
            self.arguments.values_mut().try_for_each(convert)?;
            self.data = replaced_in_any_case(&self.data, "$input$", "{input}");
            self.data = replaced_in_any_case(&self.data, "$filename$", "{filename}");
            convert(&mut self.url)?;
            convert(&mut self.thumbnail_url)?;
            convert(&mut self.deletion_url)?;
            convert(&mut self.error_message)?;
            self.version = SYNTAX_VERSION.to_owned();
        }
        Ok(())
    }

    /// A query string typed into `RequestURL` becomes `Parameters`, which win on a name clash.
    fn move_query_into_parameters(&mut self) {
        let Some((address, query)) = split_once(&self.request_url, "?").filter(|(_, query)| !query.is_empty()) else {
            return;
        };
        let mut found = BTreeMap::<String, String>::new();
        for pair in split(query, "&").into_iter().filter(|pair| !pair.is_empty()) {
            let Some((name, value)) = split_once(pair, "=") else {
                found.entry(escaping::form_decoded(pair)).or_default();
                continue;
            };
            let value = escaping::form_decoded(value);
            found
                .entry(escaping::form_decoded(name))
                .and_modify(|values| {
                    values.push(',');
                    values.push_str(&value);
                })
                .or_insert_with(|| value.clone());
        }
        let end = address.len();
        self.request_url.truncate(end);
        for (name, value) in found {
            self.parameters.entry(name).or_insert(value);
        }
    }

    fn take_link_from(&mut self, token: &str) {
        if self.url.is_empty() {
            self.url = token.to_owned();
        }
        for field in [&mut self.url, &mut self.thumbnail_url, &mut self.deletion_url] {
            *field = field.replace("$response$", token);
        }
    }
}

fn not_an_uploader() -> UploadError {
    UploadError::InvalidUploader("The file is not a ShareX custom uploader.".to_owned())
}

/// A parsed JSON5 document as the value `serde_json` would have read.
fn to_value(object: &AnyObject) -> Value {
    if let Some(text) = object.downcast_ref::<NSString>() {
        Value::String(text.to_string())
    } else if let Some(number) = object.downcast_ref::<NSNumber>() {
        if let Some(flag) = json_bool(number) {
            return Value::Bool(flag);
        }
        let integer = number.as_i64();
        if number.isEqualToNumber(&NSNumber::new_i64(integer)) {
            return integer.into();
        }
        // JSON5 also has NaN and infinities, which a JSON number cannot hold; they are only ever read as text.
        serde_json::Number::from_f64(number.as_f64())
            .map_or_else(|| Value::String(number.stringValue().to_string()), Value::Number)
    } else if let Some(array) = object.downcast_ref::<NSArray>() {
        Value::Array(array.iter().map(|element| to_value(&element)).collect())
    } else if let Some(dictionary) = object.downcast_ref::<NSDictionary>() {
        let (keys, values) = dictionary.to_vecs();
        let members = keys.iter().zip(&values).filter_map(|(key, value)| {
            let key = key.downcast_ref::<NSString>()?;
            Some((key.to_string(), to_value(value)))
        });
        Value::Object(members.collect())
    } else {
        Value::Null
    }
}

/// A JSON scalar read as text: `.sxcu` files in the wild carry numbers and booleans where ShareX expects strings.
fn scalar(value: &Value) -> Result<String, UploadError> {
    /// 2^63, the first number past the range of `i64`.
    const INTEGER_END: f64 = -(i64::MIN as f64);
    match value {
        Value::Null => Ok(String::new()),
        Value::String(text) => Ok(text.clone()),
        Value::Bool(flag) => Ok(bool_text(*flag).to_owned()),
        Value::Number(number) => {
            if let Some(integer) = number.as_i64() {
                return Ok(integer.to_string());
            }
            let number = number.as_f64().ok_or_else(not_an_uploader)?;
            Ok(if number.fract() == 0.0 && (-INTEGER_END..INTEGER_END).contains(&number) {
                (number as i64).to_string()
            } else {
                NSNumber::new_f64(number).stringValue().to_string()
            })
        }
        Value::Array(_) | Value::Object(_) => Err(not_an_uploader()),
    }
}

fn text(members: &Map<String, Value>, key: &str) -> Result<String, UploadError> {
    members.get(key).map_or_else(|| Ok(String::new()), scalar)
}

fn table(members: &Map<String, Value>, key: &str) -> Result<BTreeMap<String, String>, UploadError> {
    match members.get(key) {
        None | Some(Value::Null) => Ok(BTreeMap::new()),
        Some(Value::Object(table)) => table.iter().map(|(name, value)| Ok((name.clone(), scalar(value)?))).collect(),
        Some(_) => Err(not_an_uploader()),
    }
}

/// ShareX's destination flags by name.
fn destination_names(flags: i64) -> String {
    let names = ["ImageUploader", "TextUploader", "FileUploader", "URLShortener", "URLSharingService"];
    let set: Vec<_> =
        names.into_iter().enumerate().filter(|(bit, _)| flags & (1_i64 << *bit) != 0).map(|(_, name)| name).collect();
    set.join(", ")
}

/// An enum member by name (any case) or by ShareX's numeric value.
fn option<T: Copy>(options: &[T], raw: fn(T) -> &'static str, text: &str, key: &str) -> Result<T, UploadError> {
    let by_index = text.parse::<usize>().ok().and_then(|index| options.get(index));
    by_index
        .or_else(|| options.iter().find(|option| raw(**option).eq_ignore_ascii_case(text)))
        .copied()
        .ok_or_else(|| UploadError::InvalidUploader(format!("{key} \"{text}\" is not supported.")))
}

fn is_version_at_most(version: &str, limit: &str) -> bool {
    NSString::from_str(version).compare_options(&NSString::from_str(limit), NSStringCompareOptions::NumericSearch)
        != NSComparisonResult::Descending
}

fn replaced_in_any_case(text: &str, target: &str, replacement: &str) -> String {
    let text = NSString::from_str(text);
    text.stringByReplacingOccurrencesOfString_withString_options_range(
        &NSString::from_str(target),
        &NSString::from_str(replacement),
        NSStringCompareOptions::CaseInsensitiveSearch,
        NSRange::new(0, text.length()),
    )
    .to_string()
}

/// `text` without surrounding white space and line breaks; Foundation counts the zero-width space among them.
fn trimmed(text: &str) -> &str {
    text.trim_matches(|character: char| character.is_whitespace() || character == '\u{200B}')
}

/// Rewrites the pre-14.0 `$name:args$` syntax as `{name:args}`. Literal text and arguments are escaped for the new
/// syntax, and `$regex:index,group$` references into `RegexList` become `{regex:pattern|group}`.
fn convert_legacy_syntax(text: &str, regex_list: &[String]) -> Result<String, UploadError> {
    let mut output = String::with_capacity(text.len());
    let mut function: Option<String> = None;
    let mut escaped = false;
    for character in text.graphemes(true) {
        if !escaped && character == "\\" {
            escaped = true;
        } else if !escaped && character == "$" {
            match function.take() {
                Some(content) => output.push_str(&convert_legacy_function(&content, regex_list)?),
                None => function = Some(String::new()),
            }
        } else {
            escaped = false;
            match &mut function {
                Some(content) => content.push_str(character),
                None => push_escaped(&mut output, character),
            }
        }
    }
    // Like the old parser, an unterminated `$...` produces nothing.
    Ok(output)
}

fn convert_legacy_function(content: &str, regex_list: &[String]) -> Result<String, UploadError> {
    if content.is_empty() {
        return Ok(String::new());
    }
    let mut output = String::from("{");
    let Some((name, value)) = split_once(content, ":") else {
        push_escaped(&mut output, content);
        output.push('}');
        return Ok(output);
    };
    let arguments: Vec<&str> = match name.to_lowercase().as_str() {
        "regex" => {
            // $regex:2$, $regex:2|1$ or $regex:2,name$: a one-based index into RegexList and an optional group.
            let end = value.find(|character: char| !character.is_numeric()).unwrap_or(value.len());
            let (digits, group) = value.split_at(end);
            let Ok(index) = digits.parse::<usize>() else { return Ok(String::new()) };
            let pattern = index.checked_sub(1).and_then(|index| regex_list.get(index)).ok_or_else(|| {
                UploadError::InvalidUploader(format!("${content}$ refers to a regex that RegexList does not contain."))
            })?;
            let group = group.strip_prefix(['|', ',']).filter(|group| !group.is_empty());
            std::iter::once(pattern.as_str()).chain(group).collect()
        }
        "random" | "select" | "prompt" => split(value, "|"),
        _ => vec![value],
    };
    push_escaped(&mut output, name);
    for (index, argument) in arguments.into_iter().enumerate() {
        output.push(if index == 0 { ':' } else { '|' });
        push_escaped(&mut output, argument);
    }
    output.push('}');
    Ok(output)
}

fn push_escaped(output: &mut String, text: &str) {
    for character in text.graphemes(true) {
        if matches!(character, "{" | "}" | "|" | "\\") {
            output.push('\\');
        }
        output.push_str(character);
    }
}
