//! Runs uploads: finds the destination, shows progress, then does the after-upload tasks.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs;
use std::future::poll_fn;
use std::mem;
use std::path::PathBuf;
use std::pin::pin;
use std::rc::Rc;
use std::sync::Arc;
use std::task::Poll;

use objc2::ClassType;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSModalResponseOK, NSOpenPanel, NSPasteboard, NSPasteboardTypePNG,
    NSPasteboardTypeString, NSPasteboardTypeTIFF, NSPasteboardURLReadingFileURLsOnlyKey,
};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, NSURL, ns_string};
use objc2_uniform_type_identifiers::{UTType, UTTypeImage, UTTypeMovie, UTTypeText};

use super::destinations::{Destinations, UploadDestination};
use super::types::{Progress, Source, UploadInput, UploadKind};
use crate::core::context::CaptureContext;
use crate::core::history::{History, HistoryKind};
use crate::core::name_pattern::{self, Values};
use crate::core::prefs::Preferences;
use crate::core::{clipboard, export};
use crate::platform::observe::Observers;
use crate::platform::task::{self, Receiver, Sender, Task};
use crate::platform::{CGSize, Image, activate_app, files, log, mtm};
use crate::ui::hud::{self, HudOptions};
use crate::ui::qr_code;
use crate::ui::settings::{self, SettingsTab};

/// Text files up to this size go to the text destination, which gets their content.
const MAX_TEXT_BYTES: u64 = 1 << 20;

/// Hears whether every link came back.
pub type Completion = Option<Box<dyn FnOnce(bool)>>;

pub struct Uploads {
    pub changed: Observers,
    /// Uploads in flight; several can run when captures follow each other quickly.
    batches: RefCell<BTreeMap<u64, Batch>>,
    next_id: Cell<u64>,
}

struct Batch {
    task: Task,
    work: Work,
    stage: Rc<Stage>,
}

/// How far a batch of files is, for `cancel_all`.
#[derive(Default)]
struct Stage {
    /// Set while the link of a finished upload is being shortened; ends just that. The file is on the server by then,
    /// so its link still goes into the history and to the after-upload tasks.
    stop_shortening: RefCell<Option<Sender<()>>>,
    /// The uploads that have not started yet are off.
    is_cancelled: Cell<bool>,
}

enum Work {
    Files(Completion),
    Shortening,
}

/// One thing to upload.
struct Job {
    input: UploadInput,
    kind: UploadKind,
    /// The local copy, when there is one.
    file: Option<PathBuf>,
    /// How history lists it.
    history_kind: HistoryKind,
    pixel_size: CGSize,
    context: CaptureContext,
}

impl Uploads {
    pub fn shared() -> Rc<Uploads> {
        thread_local! {
            static SHARED: Rc<Uploads> = Rc::new(Uploads {
                changed: Observers::default(),
                batches: RefCell::default(),
                next_id: Cell::new(0),
            });
        }
        SHARED.with(Rc::clone)
    }

    pub fn is_uploading(&self) -> bool {
        !self.batches.borrow().is_empty()
    }

    /// Uploads a capture: its saved file when there is one, else the image itself. `ask` opens the settings when there
    /// is nowhere to upload to; uploads the user did not start by hand leave it off.
    pub fn upload_capture(
        self: &Rc<Self>,
        image: &Image,
        scale: f64,
        file: Option<PathBuf>,
        context: CaptureContext,
        ask: bool,
        completion: Completion,
    ) {
        let pixel_size = export::pixel_size(image);
        if let Some(file) = file {
            self.run(vec![file_job(as_url_path(file), context, pixel_size)], ask, completion);
            return;
        }
        let prefs = Preferences::shared().get();
        let Some(data) = export::data(image, scale, prefs.image_format, prefs.jpeg_quality) else {
            show_problem("Couldn't prepare the image for upload", 4.0);
            complete(completion, false);
            return;
        };
        let name = export::suggested_name(&prefs.image_format.file_extension(), &context, pixel_size);
        let input = UploadInput {
            source: Source::Data(data),
            file_name: remote_name(&name, &context, pixel_size),
            mime_type: mime_type(&name),
            input: String::new(),
        };
        let job =
            Job { input, kind: UploadKind::Image, file: None, history_kind: HistoryKind::Image, pixel_size, context };
        self.run(vec![job], ask, completion);
    }

    /// Uploads captures from disk, one after the other. Folders are left out.
    pub fn upload_files(self: &Rc<Self>, files: Vec<PathBuf>, ask: bool, completion: Completion) {
        self.upload_paths(files.into_iter().map(as_url_path).collect(), ask, completion);
    }

    /// Uploads files under the names that `files` spells.
    fn upload_paths(self: &Rc<Self>, mut files: Vec<PathBuf>, ask: bool, completion: Completion) {
        files.retain(|file| fs::symlink_metadata(file).is_ok_and(|metadata| metadata.is_file()));
        if files.is_empty() {
            hud::show("Nothing to upload", "exclamationmark.triangle", HudOptions::default());
            complete(completion, false);
            return;
        }
        let history = History::shared();
        let jobs = files.into_iter().map(|file| {
            let context = history.context_for(&file);
            file_job(file, context, CGSize::ZERO)
        });
        self.run(jobs.collect(), ask, completion);
    }

    pub fn choose_files(self: &Rc<Self>) {
        activate_app();
        let panel = NSOpenPanel::openPanel(mtm());
        panel.setAllowsMultipleSelection(true);
        panel.setCanChooseDirectories(false);
        panel.setPrompt(Some(ns_string!("Upload")));
        panel.setMessage(Some(ns_string!("Choose files to upload")));
        if panel.runModal() == NSModalResponseOK {
            self.upload_paths(panel.URLs().iter().filter_map(|url| files::path_of(&url)).collect(), true, None);
        }
    }

    /// Uploads what is on the clipboard: copied files, an image, or text. A web address is shortened instead when a URL
    /// shortener is set up.
    pub fn upload_clipboard(self: &Rc<Self>) {
        let pasteboard = NSPasteboard::generalPasteboard();
        let files = copied_files(&pasteboard);
        if !files.is_empty() {
            self.upload_paths(files, true, None);
            return;
        }
        if let Some(image) = image_data(&pasteboard) {
            let job = clipboard_job("png", "image/png", image, String::new(), UploadKind::Image, HistoryKind::Image);
            self.run(vec![job], true, None);
            return;
        }
        // SAFETY: the type constant is valid for the life of the process.
        let text = pasteboard.stringForType(unsafe { NSPasteboardTypeString }).map(|text| text.to_string());
        let text = text.unwrap_or_default();
        let trimmed = text.trim_matches(|c: char| c.is_whitespace() || c == '\u{200B}');
        if trimmed.is_empty() {
            hud::show("Nothing on the clipboard to upload", "exclamationmark.triangle", HudOptions::default());
            return;
        }
        if files::web_url(trimmed).is_some()
            && let Some(shortener) = Destinations::shared().destination_for(UploadKind::UrlShortener)
        {
            self.shorten(trimmed.to_owned(), shortener);
            return;
        }
        let data = text.clone().into_bytes();
        let job = clipboard_job("txt", "text/plain", data, text, UploadKind::Text, HistoryKind::File);
        self.run(vec![job], true, None);
    }

    pub fn cancel_all(&self) {
        let batches = mem::take(&mut *self.batches.borrow_mut());
        let mut cancelled = Vec::with_capacity(batches.len());
        for (id, batch) in batches {
            if let Some(stop) = batch.stage.stop_shortening.take() {
                // This one goes on without the short link, and stops before its next upload.
                batch.stage.is_cancelled.set(true);
                stop.send(());
                self.batches.borrow_mut().insert(id, batch);
            } else {
                cancelled.push(batch);
            }
        }
        if cancelled.is_empty() {
            return;
        }
        // Dropping a batch's future cancels its request.
        cancelled.iter().for_each(|batch| batch.task.cancel());
        for batch in cancelled {
            match batch.work {
                Work::Files(completion) => {
                    show_cancelled();
                    complete(completion, false);
                }
                Work::Shortening => hud::hide(),
            }
        }
        self.changed.notify();
    }

    fn run(self: &Rc<Self>, jobs: Vec<Job>, ask: bool, completion: Completion) {
        let destinations = Destinations::shared();
        if let Some(job) = jobs.iter().find(|job| destinations.destination_for(job.kind).is_none()) {
            let kind = job.kind.title().to_lowercase();
            show_problem(&format!("Choose where {kind} are uploaded in Settings › Upload"), 4.0);
            if ask {
                settings::show(Some(SettingsTab::Upload));
            }
            complete(completion, false);
            return;
        }
        let stage = Rc::new(Stage::default());
        self.start(Work::Files(completion), stage.clone(), async move { upload_all(&jobs, &stage).await });
    }

    fn shorten(self: &Rc<Self>, link: String, shortener: UploadDestination) {
        self.start(Work::Shortening, Rc::default(), async move {
            hud::show("Shortening…", "link", HudOptions { duration: 60.0, ..HudOptions::default() });
            match Destinations::shared().upload(&shorten_input(&link), shortener, None).await {
                Ok(result) => {
                    clipboard::copy_text(&result.url);
                    hud::show("Short link copied", "link", HudOptions::default());
                    true
                }
                Err(error) => {
                    log(&format!("couldn't shorten {link}: {error}"));
                    show_problem(&format!("Couldn't shorten the link: {error}"), 5.0);
                    false
                }
            }
        });
    }

    /// Runs `batch`, which returns whether every link came back.
    fn start(self: &Rc<Self>, work: Work, stage: Rc<Stage>, batch: impl Future<Output = bool> + 'static) {
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        let uploads = Rc::clone(self);
        // The first poll is on a later turn, so the batch is in the list before it can end.
        let task = task::spawn(async move {
            let success = batch.await;
            // Gone when the batch was cancelled during its last steps; its completion has been called then.
            let ended = uploads.batches.borrow_mut().remove(&id);
            if let Some(Batch { work: Work::Files(completion), .. }) = ended {
                complete(completion, success);
            }
            uploads.changed.notify();
        });
        self.batches.borrow_mut().insert(id, Batch { task, work, stage });
        self.changed.notify();
    }
}

/// Uploads the jobs one after the other, up to the first that fails, and does the after-upload tasks. True when every
/// job got its link.
async fn upload_all(jobs: &[Job], stage: &Stage) -> bool {
    let destinations = Destinations::shared();
    let count = jobs.len();
    let mut links = Vec::with_capacity(count);
    let mut failure = None;
    for (index, job) in jobs.iter().enumerate() {
        if stage.is_cancelled.get() {
            show_cancelled();
            return false;
        }
        let Some(destination) = destinations.destination_for(job.kind) else { break };
        let title =
            if count > 1 { format!("Uploading {} of {count}…", index + 1) } else { "Uploading…".to_owned() };
        let meter = hud::show_progress(&title, "arrow.up.circle");
        let progress: Progress = Arc::new(move |fraction| task::on_main(move || hud::set_progress(meter, fraction)));
        let mut result = match destinations.upload(&job.input, destination, Some(progress)).await {
            Ok(result) => result,
            Err(error) if error.is_cancelled() => {
                show_cancelled();
                return false;
            }
            Err(error) => {
                log(&format!("upload of {} failed: {error}", job.input.file_name));
                failure = Some(error.to_string());
                break;
            }
        };
        if Preferences::shared().get().shorten_link_after_upload
            && let Some(shortener) = destinations.destination_for(UploadKind::UrlShortener)
        {
            let (stop, stopped) = task::oneshot();
            stage.stop_shortening.replace(Some(stop));
            let input = shorten_input(&result.url);
            let short = unless_stopped(destinations.upload(&input, shortener, None), stopped).await;
            stage.stop_shortening.take();
            match short {
                Some(Ok(short)) => result.url = short.url,
                other => {
                    let reason = match other {
                        Some(Err(error)) => error.to_string(),
                        _ => "cancelled".to_owned(),
                    };
                    log(&format!("couldn't shorten {}: {reason}", result.url));
                    failure = Some("The link could not be shortened".to_owned());
                }
            }
        }
        History::shared().record_upload(&result, job.file.as_deref(), job.history_kind, job.pixel_size, &job.context);
        links.push(result.url);
    }
    finish(&links, count, failure.as_deref());
    links.len() == count
}

/// The result of `work`, or `None` when `stopped` gets a value first.
async fn unless_stopped<T>(work: impl Future<Output = T>, stopped: Receiver<()>) -> Option<T> {
    let (mut work, mut stopped) = (pin!(work), pin!(stopped));
    poll_fn(|cx| {
        if let Poll::Ready(Some(())) = stopped.as_mut().poll(cx) {
            return Poll::Ready(None);
        }
        work.as_mut().poll(cx).map(Some)
    })
    .await
}

/// The path as a file URL spells it, with accents taken apart. Captures are uploaded under that name.
fn as_url_path(file: PathBuf) -> PathBuf {
    files::path_of(&files::file_url(&file)).unwrap_or(file)
}

/// The after-upload tasks, then one message that says how it went.
fn finish(links: &[String], count: usize, failure: Option<&str>) {
    let Some(first) = links.first() else {
        show_problem(&format!("Upload failed: {}", failure.unwrap_or("no link came back")), 5.0);
        return;
    };
    let prefs = Preferences::shared().get();
    if prefs.copy_link_after_upload {
        clipboard::copy_text(&links.join("\n"));
    }
    if prefs.open_link_after_upload {
        links.iter().filter_map(|link| files::web_url(link)).for_each(|url| files::open_url(&url));
    }
    if prefs.show_qr_after_upload {
        qr_code::show(first);
    }
    let done = if count > 1 { format!("Uploaded {} of {count}", links.len()) } else { "Uploaded".to_owned() };
    let copied = match (prefs.copy_link_after_upload, links.len()) {
        (false, _) => "",
        (true, 1) => ", link copied",
        (true, _) => ", links copied",
    };
    match failure {
        Some(failure) => show_problem(&format!("{done}{copied}. {failure}"), 5.0),
        None => hud::show(&format!("{done}{copied}"), "link", HudOptions::default()),
    }
}

fn complete(completion: Completion, success: bool) {
    if let Some(completion) = completion {
        completion(success);
    }
}

fn show_problem(text: &str, duration: f64) {
    hud::show(text, "exclamationmark.triangle", HudOptions { duration, ..HudOptions::default() });
}

fn show_cancelled() {
    hud::show("Upload cancelled", "xmark.circle", HudOptions::default());
}

fn file_job(file: PathBuf, context: CaptureContext, pixel_size: CGSize) -> Job {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let file_type = type_of(&name);
    let conforms = |parent: &UTType| file_type.as_ref().is_some_and(|file_type| file_type.conformsToType(parent));
    // SAFETY: the constants are valid for the life of the process.
    let (image, movie, text) = unsafe { (UTTypeImage, UTTypeMovie, UTTypeText) };
    let mut kind = UploadKind::File;
    let mut history_kind = HistoryKind::File;
    let mut input = String::new();
    if conforms(image) {
        kind = UploadKind::Image;
        history_kind = HistoryKind::Image;
    } else if conforms(movie) {
        history_kind = HistoryKind::Video;
    } else if conforms(text)
        && fs::metadata(&file).is_ok_and(|metadata| metadata.len() <= MAX_TEXT_BYTES)
        && let Ok(content) = fs::read_to_string(&file)
        // Some editors start a file with a byte order mark, which is not part of the text.
        && let content = content.strip_prefix('\u{FEFF}').unwrap_or(&content)
        && !content.is_empty()
    {
        // Text destinations (pastebins) take the content itself.
        kind = UploadKind::Text;
        input = content.to_owned();
    }
    let file_name = remote_name(&name, &context, pixel_size);
    let mime_type = mime_type(&file_name);
    let input = UploadInput { source: Source::File(file.clone()), file_name, mime_type, input };
    Job { input, kind, file: Some(file), history_kind, pixel_size, context }
}

/// A job for content that has no file, named as a capture would be.
fn clipboard_job(
    ext: &str,
    mime_type: &str,
    data: Vec<u8>,
    input: String,
    kind: UploadKind,
    history_kind: HistoryKind,
) -> Job {
    let context = CaptureContext::default();
    let pixel_size = CGSize::ZERO;
    let name = export::suggested_name(ext, &context, pixel_size);
    let file_name = remote_name(&name, &context, pixel_size);
    let input = UploadInput { source: Source::Data(data), file_name, mime_type: mime_type.to_owned(), input };
    Job { input, kind, file: None, history_kind, pixel_size, context }
}

/// The name the file gets on the server: from the upload name pattern when one is set, else its own.
fn remote_name(name: &str, context: &CaptureContext, pixel_size: CGSize) -> String {
    let preferences = Preferences::shared();
    let prefs = preferences.get();
    if prefs.upload_name_pattern.trim().is_empty() {
        return name.to_owned();
    }
    let values = Values::now(context.clone(), pixel_size, preferences.name_index());
    let base = name_pattern::file_name(&prefs.upload_name_pattern, &values);
    let ext = NSString::from_str(name).pathExtension();
    if ext.is_empty() { base } else { format!("{base}.{ext}") }
}

fn shorten_input(link: &str) -> UploadInput {
    UploadInput { source: Source::None, file_name: String::new(), mime_type: String::new(), input: link.to_owned() }
}

fn type_of(name: &str) -> Option<Retained<UTType>> {
    UTType::typeWithFilenameExtension(&NSString::from_str(name).pathExtension())
}

fn mime_type(name: &str) -> String {
    let mime_type = type_of(name).and_then(|file_type| file_type.preferredMIMEType());
    mime_type.map_or_else(|| "application/octet-stream".to_owned(), |mime_type| mime_type.to_string())
}

fn copied_files(pasteboard: &NSPasteboard) -> Vec<PathBuf> {
    let classes = NSArray::from_slice(&[NSURL::class()]);
    let yes = NSNumber::new_bool(true);
    let yes: &AnyObject = &yes;
    // SAFETY: the constant is valid for the life of the process.
    let options = NSDictionary::from_slices(&[unsafe { NSPasteboardURLReadingFileURLsOnlyKey }], &[yes]);
    // SAFETY: NSURL can be read from a pasteboard, and the option takes a boolean number.
    let urls = unsafe { pasteboard.readObjectsForClasses_options(&classes, Some(&options)) };
    let urls = urls.iter().flat_map(|urls| urls.iter());
    urls.filter_map(|url| files::path_of(&*url.downcast::<NSURL>().ok()?)).collect()
}

/// The image on the pasteboard as PNG data.
fn image_data(pasteboard: &NSPasteboard) -> Option<Vec<u8>> {
    // SAFETY: the type constants are valid for the life of the process.
    let (png, tiff) = unsafe { (NSPasteboardTypePNG, NSPasteboardTypeTIFF) };
    if let Some(png) = pasteboard.dataForType(png) {
        return Some(png.to_vec());
    }
    let tiff = pasteboard.dataForType(tiff)?;
    let rep = NSBitmapImageRep::imageRepWithData(&tiff)?;
    // SAFETY: an empty dictionary holds no value of a wrong type.
    let png = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }?;
    Some(png.to_vec())
}
