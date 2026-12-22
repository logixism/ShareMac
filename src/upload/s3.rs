//! S3-compatible object storage (AWS S3, Cloudflare R2, MinIO, Backblaze B2): one signed `PUT Object` per upload.

use std::collections::BTreeMap;

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_foundation::{
    NSCharacterSet, NSData, NSDate, NSError, NSISO8601DateFormatOptions, NSISO8601DateFormatter, NSMutableURLRequest,
    NSString, NSURL, NSURLComponents, NSXMLDocument, NSXMLElement, NSXMLNodeOptions, ns_string,
};
use serde::{Deserialize, Serialize};

use super::transport::{for_each_chunk, send};
use super::types::{Body, Progress, Response, Source, UploadInput, UploadResult, collapse_whitespace, percent_encode};
use crate::error::{AppError, UploadError};
use crate::platform::crypto::{Sha256, hex, hmac_sha256, sha256};
use crate::platform::task::{Priority, background};

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct S3Config {
    /// e.g. "https://s3.eu-central-1.amazonaws.com" or "http://localhost:9000".
    pub endpoint: String,
    /// e.g. "us-east-1"; "auto" for R2.
    pub region: String,
    pub bucket: String,
    #[serde(rename = "accessKeyID")]
    pub access_key_id: String,
    /// Prepended to the object key; may be empty or contain slashes.
    pub key_prefix: String,
    /// Custom domain or CDN base for the returned link; empty returns the request URL.
    #[serde(rename = "publicBaseURL")]
    pub public_base_url: String,
    /// true: `endpoint/bucket/key`, false: `bucket.<endpoint host>/key`.
    pub use_path_style: bool,
    /// Adds `x-amz-acl: public-read`.
    #[serde(rename = "publicReadACL")]
    pub public_read_acl: bool,
}

impl S3Config {
    /// Enough is filled in to try an upload.
    pub fn is_configured(&self) -> bool {
        !self.endpoint.is_empty() && !self.bucket.is_empty() && !self.access_key_id.is_empty()
    }

    pub async fn upload(
        &self,
        input: &UploadInput,
        secret: &str,
        progress: Option<Progress>,
    ) -> Result<UploadResult, AppError> {
        let required: [(&str, &str); 5] = [
            ("endpoint", &self.endpoint),
            ("region", &self.region),
            ("bucket", &self.bucket),
            ("access key ID", &self.access_key_id),
            ("secret access key", secret),
        ];
        for (label, value) in required {
            if trimmed(value).is_empty() {
                return Err(UploadError::Configuration(format!("The S3 {label} is missing.")).into());
            }
        }
        let key = self.object_key(&input.file_name)?;
        let url = self.object_url(&key)?;
        let body = match &input.source {
            Source::File(path) => Body::File(path.clone()),
            Source::Data(data) => Body::Data(data.clone()),
            Source::None => return Err(UploadError::MissingData.into()),
        };
        let (payload_hash, body) =
            background(Priority::UserInitiated, move || payload_hash(&body).map(|hash| (hash, body))).await?;

        let request = NSMutableURLRequest::requestWithURL(&url);
        request.setHTTPMethod(ns_string!("PUT"));
        let now = NSDate::now().timeIntervalSince1970();
        for (name, value) in self.signed_headers(&url, &input.mime_type, &payload_hash, secret, now) {
            request.setValue_forHTTPHeaderField(Some(&NSString::from_str(&value)), &NSString::from_str(&name));
        }
        let response = send(&request, body, progress).await?;
        if !response.is_success() {
            return Err(failure(&response).into());
        }
        let base = trimmed(&self.public_base_url);
        let url = match base.trim_end_matches('/') {
            "" => absolute_string(&url),
            base => format!("{base}/{key}"),
        };
        Ok(UploadResult { url, thumbnail_url: None, deletion_url: None })
    }

    /// The percent-encoded object key: the slash-normalised `key_prefix` followed by `file_name`.
    pub fn object_key(&self, file_name: &str) -> Result<String, UploadError> {
        if file_name.is_empty() {
            return Err(UploadError::Configuration("The upload has no file name to store it under.".into()));
        }
        let segments: Vec<&str> =
            self.key_prefix.split('/').chain(file_name.split('/')).filter(|segment| !segment.is_empty()).collect();
        Ok(percent_encode(&segments.join("/"), true))
    }

    /// Where `object_key` is stored: `endpoint/bucket/key`, or `bucket.<endpoint host>/key` without path style.
    pub fn object_url(&self, object_key: &str) -> Result<Retained<NSURL>, UploadError> {
        let invalid_endpoint = || UploadError::Configuration("The S3 endpoint is not a valid web address.".into());
        let mut address = trimmed(&self.endpoint);
        if !address.contains("://") {
            address.insert_str(0, "https://");
        }
        let components =
            NSURLComponents::componentsWithString(&NSString::from_str(&address)).ok_or_else(invalid_endpoint)?;
        let default_port = match components.scheme().map(|scheme| scheme.to_string().to_lowercase()).as_deref() {
            Some("https") => 443,
            Some("http") => 80,
            _ => return Err(invalid_endpoint()),
        };
        let host = components.host().filter(|host| !host.is_empty()).ok_or_else(invalid_endpoint)?;
        // The Host header is signed; a spelled-out default port would not be part of what is sent.
        if components.port().is_some_and(|port| port.as_i64() == default_port) {
            components.setPort(None);
        }
        let base_path = components.percentEncodedPath().map(|path| path.to_string()).unwrap_or_default();
        let base_path = base_path.trim_end_matches('/');
        let path = if self.use_path_style {
            format!("{base_path}/{}/{object_key}", percent_encode(&self.bucket, false))
        } else {
            components.setHost(Some(&NSString::from_str(&format!("{}.{host}", self.bucket))));
            format!("{base_path}/{object_key}")
        };
        components.setPercentEncodedPath(Some(&NSString::from_str(&path)));
        components.setQuery(None);
        components.setFragment(None);
        components.URL().ok_or_else(|| {
            UploadError::Configuration("The S3 endpoint and bucket do not form a valid web address.".into())
        })
    }

    /// The headers of the `PUT Object` request for `url`, signed for `date` (seconds since 1970) with AWS Signature
    /// Version 4, header authentication.
    pub fn signed_headers(
        &self,
        url: &NSURL,
        mime_type: &str,
        payload_hash: &str,
        secret: &str,
        date: f64,
    ) -> BTreeMap<String, String> {
        let timestamp = timestamp(date);
        let day = &timestamp[..8];
        let mut headers = BTreeMap::from([
            ("Content-Type".to_owned(), mime_type.to_owned()),
            ("x-amz-date".to_owned(), timestamp.clone()),
            ("x-amz-content-sha256".to_owned(), payload_hash.to_owned()),
        ]);
        if self.public_read_acl {
            headers.insert("x-amz-acl".to_owned(), "public-read".to_owned());
        }

        let (host, path) = host_and_path(url);
        let mut signed: BTreeMap<String, String> =
            headers.iter().map(|(name, value)| (name.to_ascii_lowercase(), collapse_whitespace(value))).collect();
        signed.insert("host".to_owned(), host);
        let names = signed.keys().map(String::as_str).collect::<Vec<_>>().join(";");
        let canonical_headers: String = signed.iter().map(|(name, value)| format!("{name}:{value}\n")).collect();
        let canonical_request = format!("PUT\n{path}\n\n{canonical_headers}\n{names}\n{payload_hash}");

        let region = self.region.as_str();
        let scope = format!("{day}/{region}/s3/aws4_request");
        let request_hash = hex(&sha256(canonical_request.as_bytes()));
        let string_to_sign = format!("AWS4-HMAC-SHA256\n{timestamp}\n{scope}\n{request_hash}");
        let mut key = hmac_sha256(format!("AWS4{secret}").as_bytes(), day.as_bytes());
        for part in [region, "s3", "aws4_request"] {
            key = hmac_sha256(&key, part.as_bytes());
        }
        let signature = hex(&hmac_sha256(&key, string_to_sign.as_bytes()));
        headers.insert(
            "Authorization".to_owned(),
            format!(
                "AWS4-HMAC-SHA256 Credential={}/{scope},SignedHeaders={names},Signature={signature}",
                self.access_key_id
            ),
        );
        headers
    }
}

/// `text` without surrounding spaces and tabs; line breaks stay.
fn trimmed(text: &str) -> String {
    let spaces = NSCharacterSet::whitespaceCharacterSet();
    NSString::from_str(text).stringByTrimmingCharactersInSet(&spaces).to_string()
}

fn absolute_string(url: &NSURL) -> String {
    url.absoluteString().map(|text| text.to_string()).unwrap_or_default()
}

/// `date` as in "20261217T140302Z".
fn timestamp(date: f64) -> String {
    let formatter = NSISO8601DateFormatter::new();
    formatter.setFormatOptions(
        NSISO8601DateFormatOptions::WithYear
            | NSISO8601DateFormatOptions::WithMonth
            | NSISO8601DateFormatOptions::WithDay
            | NSISO8601DateFormatOptions::WithTime
            | NSISO8601DateFormatOptions::WithTimeZone,
    );
    formatter.stringFromDate(&NSDate::dateWithTimeIntervalSince1970(date)).to_string()
}

/// The `Host` header sent for `url`, and its path as Signature V4 encodes it.
fn host_and_path(url: &NSURL) -> (String, String) {
    let Some(components) = NSURLComponents::componentsWithURL_resolvingAgainstBaseURL(url, false) else {
        return (String::new(), "/".to_owned());
    };
    let mut host = components.encodedHost().map(|host| host.to_string()).unwrap_or_default();
    if let Some(port) = components.port() {
        host = format!("{host}:{}", port.as_i64());
    }
    let path = components.path().map(|path| percent_encode(&path.to_string(), true)).unwrap_or_default();
    (host, if path.is_empty() { "/".to_owned() } else { path })
}

fn payload_hash(body: &Body) -> Result<String, Retained<NSError>> {
    let mut hash = Sha256::new();
    match body {
        Body::None => {}
        Body::Data(data) => hash.update(data),
        Body::File(path) => for_each_chunk(path, |chunk| {
            // SAFETY: nothing mutates the chunk while it is hashed.
            hash.update(unsafe { chunk.as_bytes_unchecked() });
            Ok(())
        })?,
    }
    Ok(hex(&hash.finish()))
}

/// S3 reports failures as `<Error><Code>…</Code><Message>…</Message></Error>`.
fn failure(response: &Response) -> UploadError {
    let status = response.status();
    let document = NSXMLDocument::initWithData_options_error(
        NSXMLDocument::alloc(),
        &NSData::with_bytes(&response.data),
        NSXMLNodeOptions::NodeLoadExternalEntitiesNever,
    );
    let error = document.ok().and_then(|document| document.rootElement());
    let child = |name: &NSString| error.as_deref().and_then(|error| child_text(error, name));
    let message = match (child(ns_string!("Code")), child(ns_string!("Message"))) {
        (Some(code), Some(message)) => format!("{code}: {message} (HTTP {status})"),
        (Some(code), None) => format!("{code} (HTTP {status})"),
        (None, _) => response.summary(),
    };
    UploadError::Rejected { status, message }
}

/// The text of the first child called `name`, unless it is empty.
fn child_text(element: &NSXMLElement, name: &NSString) -> Option<String> {
    let text = element.elementsForName(name).firstObject()?.stringValue()?;
    (!text.is_empty()).then(|| text.to_string())
}
