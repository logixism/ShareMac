//! Sends upload requests and reports body progress.

use std::fmt::Write;
use std::path::{Path, PathBuf};

use block2::RcBlock;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_foundation::{
    NSData, NSDataWritingOptions, NSError, NSFileHandle, NSHTTPURLResponse, NSObject, NSObjectProtocol, NSURLRequest,
    NSURLResponse, NSURLSession, NSURLSessionDelegate, NSURLSessionTask, NSURLSessionTaskDelegate,
};
use uuid::Uuid;

use super::types::{Body, Progress, Response, Source};
use crate::error::{AppError, UploadError};
use crate::platform::files::{file_url, temp_dir};
use crate::platform::task::{Priority, Sender, background, oneshot};

const CHUNK_SIZE: usize = 1 << 20;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FilePart {
    pub name: String,
    pub file_name: String,
    pub mime_type: String,
    pub source: Source,
}

/// A `multipart/form-data` body: text fields followed by at most one file part.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MultipartForm {
    pub fields: Vec<(String, String)>,
    pub file: Option<FilePart>,
    pub boundary: String,
}

impl MultipartForm {
    /// A form with a random boundary.
    pub fn new(fields: Vec<(String, String)>, file: Option<FilePart>) -> Self {
        Self { fields, file, boundary: format!("--------------------{}", Uuid::new_v4().simple()) }
    }

    pub fn content_type(&self) -> String {
        format!("multipart/form-data; boundary={}", self.boundary)
    }

    /// Everything that precedes the file bytes: the fields and the file part's headers.
    fn head(&self) -> String {
        let boundary = &self.boundary;
        let mut head = String::new();
        // Writing to a string cannot fail.
        for (name, value) in &self.fields {
            let name = quoted(name);
            let _ = write!(head, "--{boundary}\r\nContent-Disposition: form-data; name={name}\r\n\r\n{value}\r\n");
        }
        if let Some(FilePart { name, file_name, mime_type, .. }) = &self.file {
            let (name, file_name) = (quoted(name), quoted(file_name));
            let _ = write!(
                head,
                "--{boundary}\r\nContent-Disposition: form-data; name={name}; filename={file_name}\r\n\
                 Content-Type: {mime_type}\r\n\r\n"
            );
        }
        head
    }

    fn tail(&self) -> String {
        let line_end = if self.file.is_some() { "\r\n" } else { "" };
        format!("{line_end}--{}--\r\n", self.boundary)
    }

    /// The whole body in memory, for forms without a file on disk.
    fn encoded(&self) -> Vec<u8> {
        let mut body = self.head().into_bytes();
        if let Some(FilePart { source: Source::Data(data), .. }) = &self.file {
            body.extend_from_slice(data);
        }
        body.extend_from_slice(self.tail().as_bytes());
        body
    }

    /// Writes the body to `path`, with the file at `source` as the content of the file part.
    fn write(&self, path: &Path, source: &Path) -> Result<(), Retained<NSError>> {
        let url = file_url(path);
        let head = NSData::from_vec(self.head().into_bytes());
        head.writeToURL_options_error(&url, NSDataWritingOptions::empty())?;
        let output = NSFileHandle::fileHandleForWritingToURL_error(&url)?;
        output.seekToOffset_error(head.len() as u64)?;
        for_each_chunk(source, |chunk| output.writeData_error(chunk))?;
        output.writeData_error(&NSData::from_vec(self.tail().into_bytes()))
    }
}

/// Quoted header parameter; names travel as raw UTF-8, the way browsers and ShareX send them.
fn quoted(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('"');
    for character in value.chars() {
        match character {
            '\\' => quoted.push_str("\\\\"),
            '"' => quoted.push_str("\\\""),
            '\r' => quoted.push_str("%0D"),
            '\n' => quoted.push_str("%0A"),
            _ => quoted.push(character),
        }
    }
    quoted.push('"');
    quoted
}

/// Reads the file at `path` piecewise, so large uploads are never held in memory.
pub(super) fn for_each_chunk(
    path: &Path,
    mut body: impl FnMut(&NSData) -> Result<(), Retained<NSError>>,
) -> Result<(), Retained<NSError>> {
    let input = NSFileHandle::fileHandleForReadingFromURL_error(&file_url(path))?;
    let mut finished = false;
    while !finished {
        // NSFileHandle hands out autoreleased buffers; drain them per chunk.
        finished = autoreleasepool(|_| -> Result<bool, Retained<NSError>> {
            let chunk = input.readDataUpToLength_error(CHUNK_SIZE)?;
            if chunk.is_empty() {
                return Ok(true);
            }
            body(&chunk)?;
            Ok(false)
        })?;
    }
    Ok(())
}

define_class!(
    /// Reports how much of a request body has been sent.
    // SAFETY: NSObject has no subclassing requirements; ProgressDelegate does not implement Drop.
    #[unsafe(super(NSObject))]
    #[ivars = Progress]
    struct ProgressDelegate;

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for ProgressDelegate {}

    // SAFETY: the class is Send and Sync, because its only state is.
    unsafe impl NSURLSessionDelegate for ProgressDelegate {}

    // SAFETY: the method has the signature the protocol declares.
    unsafe impl NSURLSessionTaskDelegate for ProgressDelegate {
        #[unsafe(method(URLSession:task:didSendBodyData:totalBytesSent:totalBytesExpectedToSend:))]
        fn did_send_body_data(
            &self,
            _session: &NSURLSession,
            _task: &NSURLSessionTask,
            _bytes_sent: i64,
            total_bytes_sent: i64,
            total_bytes_expected: i64,
        ) {
            if total_bytes_expected > 0 {
                (self.ivars())((total_bytes_sent as f64 / total_bytes_expected as f64).min(1.0));
            }
        }
    }
);

impl ProgressDelegate {
    fn new(progress: Progress) -> Retained<Self> {
        let this = Self::alloc().set_ivars(progress);
        // SAFETY: NSObject's `init` takes no arguments and returns the object.
        unsafe { msg_send![super(this), init] }
    }
}

/// Cancels the task when dropped, which does nothing to a task that has completed.
struct CancelOnDrop(Retained<NSURLSessionTask>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// Removes the file when dropped.
struct SpoolFile(PathBuf);

impl Drop for SpoolFile {
    fn drop(&mut self) {
        // It does not exist when spooling failed early.
        let _ = std::fs::remove_file(&self.0);
    }
}

/// What a session task ended with: the response and its body, or why there is none.
type Outcome = Result<(Option<Retained<NSURLResponse>>, Vec<u8>), Retained<NSError>>;

/// A suspended task that sends `request` with `body` and passes the result to `sender`.
fn make_task(request: &NSURLRequest, body: Body, sender: Sender<Outcome>) -> Retained<NSURLSessionTask> {
    let handler = RcBlock::new(move |data: *mut NSData, response: *mut NSURLResponse, error: *mut NSError| {
        // SAFETY: each argument is nil or an object that lives for the duration of the call.
        let (data, response, error) = unsafe { (data.as_ref(), Retained::retain(response), Retained::retain(error)) };
        sender.send(match error {
            Some(error) => Err(error),
            None => Ok((response, data.map(NSData::to_vec).unwrap_or_default())),
        });
    });
    let session = NSURLSession::sharedSession();
    let upload = match body {
        Body::None => {
            // SAFETY: the block is sendable, because everything it captures is.
            let task = unsafe { session.dataTaskWithRequest_completionHandler(request, &handler) };
            return Retained::into_super(task);
        }
        Body::Data(data) => {
            let data = NSData::from_vec(data);
            // SAFETY: as above.
            unsafe { session.uploadTaskWithRequest_fromData_completionHandler(request, Some(&data), &handler) }
        }
        Body::File(path) => {
            let url = file_url(&path);
            // SAFETY: as above.
            unsafe { session.uploadTaskWithRequest_fromFile_completionHandler(request, &url, &handler) }
        }
    };
    Retained::into_super(Retained::into_super(upload))
}

/// Sends `request` with `body`. Dropping the future cancels the request.
pub async fn send(request: &NSURLRequest, body: Body, progress: Option<Progress>) -> Result<Response, AppError> {
    let (sender, receiver) = oneshot();
    let task = CancelOnDrop(make_task(request, body, sender));
    if let Some(progress) = progress {
        // The task keeps its delegate alive.
        task.0.setDelegate(Some(ProtocolObject::from_ref(&*ProgressDelegate::new(progress))));
    }
    task.0.resume();
    let (response, data) = receiver.await.unwrap_or_else(|| Ok((None, Vec::new())))?;
    match response.and_then(|response| response.downcast::<NSHTTPURLResponse>().ok()) {
        Some(http) => Ok(Response::new(http, data)),
        None => Err(UploadError::InvalidResponse("The server did not answer over HTTP.".into()).into()),
    }
}

/// Sends `form` as the request body. A file part read from disk is spooled, together with the fields, into a temporary
/// file that is streamed and then removed, so the file is never held in memory.
pub async fn send_form(
    request: &NSURLRequest,
    form: MultipartForm,
    progress: Option<Progress>,
) -> Result<Response, AppError> {
    let Some(FilePart { source: Source::File(source), .. }) = &form.file else {
        return send(request, Body::Data(form.encoded()), progress).await;
    };
    let source = source.clone();
    // The guard is made on the background queue, so the file also goes away when this future is dropped meanwhile.
    let spool = background(Priority::UserInitiated, move || -> Result<SpoolFile, Retained<NSError>> {
        let spool = SpoolFile(temp_dir().join(format!("upload-{:X}.multipart", Uuid::new_v4())));
        form.write(&spool.0, &source)?;
        Ok(spool)
    })
    .await?;
    send(request, Body::File(spool.0.clone()), progress).await
}
