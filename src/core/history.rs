//! The persistent list of saved captures, recordings and uploads.

use std::cell::RefCell;
use std::fs;
use std::iter;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use objc2_foundation::{NSFileManager, NSNotFound, NSRange, NSString, NSStringCompareOptions, NSURL};
use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;
use uuid::Uuid;

use super::context::CaptureContext;
use super::prefs::Preferences;
use super::recognition;
use crate::platform::observe::Observers;
use crate::platform::task::{self, Priority};
use crate::platform::{CGSize, Image, files};
use crate::upload::types::UploadResult;

/// `File` is anything else that was uploaded: a document, a text snippet.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", from = "String")]
pub enum HistoryKind {
    Image,
    Video,
    File,
}

impl From<String> for HistoryKind {
    /// A kind written by a newer version is listed as a plain file instead of failing the whole history.
    fn from(raw: String) -> Self {
        match raw.as_str() {
            "image" => HistoryKind::Image,
            "video" => HistoryKind::Video,
            _ => HistoryKind::File,
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItem {
    #[serde(with = "crate::core::uuid_upper")]
    pub id: Uuid,
    /// Seconds since 1970; stored with whole seconds.
    #[serde(with = "iso_date")]
    pub date: f64,
    /// Empty for an upload that has no local copy.
    pub path: String,
    pub kind: HistoryKind,
    pub width: i64,
    pub height: i64,
    /// The app and window the capture shows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_title: Option<String>,
    /// Text and QR codes recognized in the image, so search finds it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Where the capture was uploaded to, and the address that deletes it there (when the host gave one).
    #[serde(rename = "remoteURL", skip_serializing_if = "Option::is_none")]
    pub remote_url: Option<String>,
    #[serde(rename = "deletionURL", skip_serializing_if = "Option::is_none")]
    pub deletion_url: Option<String>,
}

impl HistoryItem {
    fn new(path: String, kind: HistoryKind, pixel_size: CGSize, context: &CaptureContext) -> Self {
        let known = |text: &String| (!text.is_empty()).then(|| text.clone());
        HistoryItem {
            id: Uuid::new_v4(),
            date: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |elapsed| elapsed.as_secs_f64()),
            path,
            kind,
            width: pixel_size.width as i64,
            height: pixel_size.height as i64,
            app_name: known(&context.app_name),
            window_title: known(&context.window_title),
            text: None,
            remote_url: None,
            deletion_url: None,
        }
    }

    pub fn file(&self) -> PathBuf {
        PathBuf::from(&self.path)
    }

    pub fn exists(&self) -> bool {
        !self.path.is_empty() && Path::new(&self.path).exists()
    }

    /// The file name, or the last part of the link for an upload without a local copy.
    pub fn title(&self) -> String {
        match &self.remote_url {
            Some(link) if self.path.is_empty() => NSURL::URLWithString(&NSString::from_str(link))
                .and_then(|url| url.lastPathComponent())
                .map(|name| name.to_string())
                .filter(|name| !name.is_empty() && name != "/")
                .unwrap_or_else(|| link.clone()),
            _ => Path::new(&self.path).file_name().unwrap_or_default().to_string_lossy().into_owned(),
        }
    }

    pub fn context(&self) -> CaptureContext {
        CaptureContext {
            app_name: self.app_name.clone().unwrap_or_default(),
            window_title: self.window_title.clone().unwrap_or_default(),
        }
    }

    /// "Safari — Apple", or whichever of the two is known.
    pub fn source(&self) -> Option<String> {
        match (&self.app_name, &self.window_title) {
            (Some(app), Some(title)) => Some(format!("{app} — {title}")),
            (app, title) => app.as_ref().or(title.as_ref()).cloned(),
        }
    }

    /// True when the file name, link, app, window title or recognized text contains `query`.
    pub fn matches(&self, query: &str) -> bool {
        let query = NSString::from_str(query);
        find(&self.title(), &query).is_some()
            || [&self.remote_url, &self.app_name, &self.window_title, &self.text]
                .into_iter()
                .flatten()
                .any(|text| find(text, &query).is_some())
    }

    /// The recognized text around the first match of `query`, to show why the item was found.
    pub fn text_snippet(&self, query: &str) -> Option<String> {
        /// Characters shown on either side of the match.
        const MARGIN: usize = 30;
        let text = self.text.as_deref()?;
        let found = find(text, &NSString::from_str(query))?;
        let lower = byte_offset(text, found.location);
        let upper = byte_offset(text, found.location + found.length);
        let start = text[..lower].grapheme_indices(true).nth_back(MARGIN - 1).map_or(0, |(offset, _)| offset);
        let end = text[upper..].grapheme_indices(true).nth(MARGIN).map_or(text.len(), |(offset, _)| upper + offset);
        let excerpt = text[start..end].replace('\n', " ");
        let before = if start > 0 { "…" } else { "" };
        let after = if end < text.len() { "…" } else { "" };
        Some(format!("{before}{excerpt}{after}"))
    }
}

/// The first match of `query` in `text`, in UTF-16 units, ignoring case and diacritics.
fn find(text: &str, query: &NSString) -> Option<NSRange> {
    let options = NSStringCompareOptions::CaseInsensitiveSearch | NSStringCompareOptions::DiacriticInsensitiveSearch;
    let range = NSString::from_str(text).rangeOfString_options(query, options);
    (range.location != NSNotFound as usize).then_some(range)
}

/// Where the UTF-16 offset `utf16` lies in the UTF-8 bytes of `text`.
fn byte_offset(text: &str, utf16: usize) -> usize {
    let mut units = 0;
    for (offset, character) in text.char_indices() {
        if units >= utf16 {
            return offset;
        }
        units += character.len_utf16();
    }
    text.len()
}

/// True when `path`, as stored, names `file`. The paths of files that the user picks can come with their accents
/// decomposed, which is the same name to the file system.
fn same_file(path: &str, file: &Path) -> bool {
    let file = file.to_string_lossy();
    let composed = |text: &str| NSString::from_str(text).precomposedStringWithCanonicalMapping();
    path == file || (!path.is_ascii() && !file.is_ascii() && composed(path) == composed(&file))
}

pub struct History {
    pub changed: Observers,
    items: RefCell<Rc<Vec<HistoryItem>>>,
    store: PathBuf,
}

impl History {
    /// Keeps history.json small even when captures are full of text.
    const MAX_TEXT_LENGTH: usize = 10_000;
    const MAX_ITEMS: usize = 500;

    pub fn shared() -> Rc<History> {
        thread_local! {
            static SHARED: Rc<History> = Rc::new(History::load(files::app_support().join("history.json")));
        }
        SHARED.with(Rc::clone)
    }

    fn load(store: PathBuf) -> Self {
        let mut items: Vec<HistoryItem> =
            fs::read(&store).ok().and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default();
        // An upload is still worth listing after its local copy is gone.
        items.retain(|item| item.remote_url.is_some() || item.exists());
        History { changed: Observers::default(), items: RefCell::new(Rc::new(items)), store }
    }

    /// Newest first.
    pub fn items(&self) -> Rc<Vec<HistoryItem>> {
        self.items.borrow().clone()
    }

    /// Records a saved capture. With `image`, the text in it is recognized in the background and made searchable.
    pub fn add(
        self: &Rc<Self>,
        file: &Path,
        kind: HistoryKind,
        pixel_size: CGSize,
        context: &CaptureContext,
        image: Option<Image>,
    ) {
        let item = HistoryItem::new(file.to_string_lossy().into_owned(), kind, pixel_size, context);
        let id = item.id;
        self.mutate(|items| {
            items.retain(|other| !same_file(&other.path, file));
            Self::insert(items, item);
        });
        let Some(image) = image else { return };
        if !Preferences::shared().get().history_index_text {
            return;
        }
        let history = Rc::downgrade(self);
        task::spawn(async move {
            let result = recognition::recognize(image, Priority::Utility).await;
            let parts: Vec<String> =
                iter::once(result.text).chain(result.codes).filter(|part| !part.is_empty()).collect();
            if let Some(history) = history.upgrade()
                && !parts.is_empty()
            {
                history.set_text(id, parts.join("\n"));
            }
        });
    }

    /// Stores the text recognized in the image of an item, unless the item was removed in the meantime.
    fn set_text(&self, id: Uuid, mut text: String) {
        let Some(index) = self.items.borrow().iter().position(|item| item.id == id) else { return };
        if let Some((end, _)) = text.grapheme_indices(true).nth(Self::MAX_TEXT_LENGTH) {
            text.truncate(end);
        }
        self.mutate(|items| items[index].text = Some(text));
    }

    /// The app and window recorded for the capture saved at `file`.
    pub fn context_for(&self, file: &Path) -> CaptureContext {
        let items = self.items.borrow();
        items.iter().find(|item| same_file(&item.path, file)).map(HistoryItem::context).unwrap_or_default()
    }

    /// Stores the link of an upload with the capture saved at `file`, or as an entry of its own when history has no
    /// such capture.
    pub fn record_upload(
        &self,
        result: &UploadResult,
        file: Option<&Path>,
        kind: HistoryKind,
        pixel_size: CGSize,
        context: &CaptureContext,
    ) {
        self.mutate(|items| {
            let known = file.and_then(|file| items.iter_mut().find(|item| same_file(&item.path, file)));
            if let Some(item) = known {
                item.remote_url = Some(result.url.clone());
                item.deletion_url = result.deletion_url.clone();
                return;
            }
            let path = file.map(|file| file.to_string_lossy().into_owned()).unwrap_or_default();
            let mut item = HistoryItem::new(path, kind, pixel_size, context);
            item.remote_url = Some(result.url.clone());
            item.deletion_url = result.deletion_url.clone();
            Self::insert(items, item);
        });
    }

    pub fn remove(&self, id: Uuid, trash_file: bool) {
        let Some(index) = self.items.borrow().iter().position(|item| item.id == id) else { return };
        let mut removed = None;
        self.mutate(|items| removed = Some(items.remove(index)));
        if let Some(item) = removed.filter(|item| trash_file && item.exists()) {
            // The entry is gone either way; a file that cannot be moved to the Trash stays where it is.
            let _ = NSFileManager::defaultManager()
                .trashItemAtURL_resultingItemURL_error(&files::file_url(Path::new(&item.path)), None);
        }
    }

    /// Drops the entry of a capture whose file was deleted, unless it still has a link to offer.
    pub fn forget(&self, file: &Path) {
        let stale = |item: &HistoryItem| item.remote_url.is_none() && same_file(&item.path, file);
        let found = self.items.borrow().iter().any(stale);
        if found {
            self.mutate(|items| items.retain(|item| !stale(item)));
        }
    }

    pub fn clear(&self) {
        self.mutate(Vec::clear);
    }

    fn insert(items: &mut Vec<HistoryItem>, item: HistoryItem) {
        items.insert(0, item);
        items.truncate(Self::MAX_ITEMS);
    }

    /// Changes the list, saves it and tells the observers. `change` must not call back into the history.
    fn mutate(&self, change: impl FnOnce(&mut Vec<HistoryItem>)) {
        change(Rc::make_mut(&mut self.items.borrow_mut()));
        if let Ok(data) = serde_json::to_vec(&*self.items()) {
            // Without a writable store the history still works until the app quits.
            let _ = files::write_atomic(&self.store, &data);
        }
        self.changed.notify();
    }
}

/// Serde format for dates: ISO 8601 in UTC with whole seconds, `2026-12-17T14:03:02Z`.
mod iso_date {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    const SECONDS_PER_DAY: i64 = 86_400;
    const DAYS_PER_ERA: i64 = 146_097;
    /// Days from 1 March of year 0 to 1 January 1970.
    const EPOCH_OFFSET: i64 = 719_468;

    pub fn serialize<S: Serializer>(date: &f64, serializer: S) -> Result<S::Ok, S::Error> {
        let seconds = date.floor() as i64;
        let (year, month, day) = civil_from_days(seconds.div_euclid(SECONDS_PER_DAY));
        let time = seconds.rem_euclid(SECONDS_PER_DAY);
        let (hour, minute, second) = (time / 3600, time / 60 % 60, time % 60);
        serializer.collect_str(&format_args!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z"))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
        let text = String::deserialize(deserializer)?;
        parse(&text).ok_or_else(|| D::Error::custom("expected an ISO 8601 date"))
    }

    fn parse(text: &str) -> Option<f64> {
        const SHAPE: &[u8; 20] = b"0000-00-00T00:00:00Z";
        let matches_shape = text.len() == SHAPE.len()
            && text.bytes().zip(SHAPE).all(
                |(byte, &shape)| {
                    if shape == b'0' { byte.is_ascii_digit() } else { byte == shape }
                },
            );
        if !matches_shape {
            return None;
        }
        let number = |start: usize, end: usize| text[start..end].parse::<i64>().ok();
        let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
        let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
        let valid = (1..=12).contains(&month) && (1..=31).contains(&day) && hour < 24 && minute < 60 && second < 60;
        let days = days_from_civil(year, month, day);
        valid.then_some((days * SECONDS_PER_DAY + hour * 3600 + minute * 60 + second) as f64)
    }

    // Both conversions count years from March, which puts the leap day at the end of the year, in eras of 400 years.

    fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
        let year = if month <= 2 { year - 1 } else { year };
        let year_of_era = year.rem_euclid(400);
        let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        year.div_euclid(400) * DAYS_PER_ERA + day_of_era - EPOCH_OFFSET
    }

    fn civil_from_days(days: i64) -> (i64, i64, i64) {
        let days = days + EPOCH_OFFSET;
        let day_of_era = days.rem_euclid(DAYS_PER_ERA);
        let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let shifted_month = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
        let month = if shifted_month < 10 { shifted_month + 3 } else { shifted_month - 9 };
        let year = days.div_euclid(DAYS_PER_ERA) * 400 + year_of_era + i64::from(month <= 2);
        (year, month, day)
    }
}
