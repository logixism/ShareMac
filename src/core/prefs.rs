//! User settings, persisted in UserDefaults.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

use objc2::Message;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{
    NSData, NSDictionary, NSNumber, NSSearchPathDirectory, NSSearchPathDomainMask, NSSearchPathForDirectoriesInDomains,
    NSString, NSUserDefaults,
};
use objc2_service_management::{SMAppService, SMAppServiceStatus};
use objc2_uniform_type_identifiers::{UTType, UTTypeHEIC, UTTypeJPEG, UTTypePNG};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::capture_tasks::{CaptureTasks, ClipboardContent, Workflow, from_raw};
use super::name_pattern::DEFAULT_FILE_NAME;
use super::services;
use super::shortcut::{HotkeyAction, Shortcut};
use crate::platform::observe::Observers;
use crate::platform::{self, CGRect};

/// The area of the most recent region capture, for "Capture Last Region".
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct LastRegion {
    #[serde(rename = "displayID")]
    pub display_id: u32,
    /// In the display's top-left-origin points.
    #[serde(with = "rect_pairs")]
    pub rect: CGRect,
}

/// Serde format for a rectangle as `[[x, y], [width, height]]`.
mod rect_pairs {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use crate::platform::CGRect;
    use crate::platform::geometry::rect;

    pub fn serialize<S: Serializer>(r: &CGRect, serializer: S) -> Result<S::Ok, S::Error> {
        [[r.origin.x, r.origin.y], [r.size.width, r.size.height]].serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<CGRect, D::Error> {
        let [[x, y], [width, height]]: [[f64; 2]; 2] = Deserialize::deserialize(deserializer)?;
        Ok(rect(x, y, width, height))
    }
}

/// The screenshot delays on offer, in seconds; 0 is off.
pub const CAPTURE_DELAYS: [i64; 4] = [0, 3, 5, 10];

/// "Off", "3s", for the menu panel.
pub fn delay_short_title(seconds: i64) -> String {
    if seconds == 0 { "Off".to_owned() } else { format!("{seconds}s") }
}

/// "None", "3 seconds", for the settings.
pub fn delay_title(seconds: i64) -> String {
    if seconds == 0 { "None".to_owned() } else { format!("{seconds} seconds") }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ImageFormat {
    Png,
    Jpeg,
    Heic,
}

impl ImageFormat {
    pub const ALL: [ImageFormat; 3] = [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::Heic];

    pub fn raw(self) -> &'static str {
        match self {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpeg",
            ImageFormat::Heic => "heic",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            ImageFormat::Png => "PNG",
            ImageFormat::Jpeg => "JPEG",
            ImageFormat::Heic => "HEIC",
        }
    }

    pub fn ut_type(self) -> Retained<UTType> {
        // SAFETY: these constants are valid for the life of the process.
        let ut_type = unsafe {
            match self {
                ImageFormat::Png => UTTypePNG,
                ImageFormat::Jpeg => UTTypeJPEG,
                ImageFormat::Heic => UTTypeHEIC,
            }
        };
        ut_type.retain()
    }

    pub fn file_extension(self) -> String {
        self.ut_type().preferredFilenameExtension().map_or_else(|| self.raw().to_owned(), |name| name.to_string())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RecordingFormat {
    Mp4,
    Gif,
}

impl RecordingFormat {
    pub const ALL: [RecordingFormat; 2] = [RecordingFormat::Mp4, RecordingFormat::Gif];

    /// Also the file extension.
    pub fn raw(self) -> &'static str {
        match self {
            RecordingFormat::Mp4 => "mp4",
            RecordingFormat::Gif => "gif",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            RecordingFormat::Mp4 => "MP4",
            RecordingFormat::Gif => "GIF",
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct PrefsData {
    /// The default after-capture tasks; a workflow can have its own.
    pub tasks: CaptureTasks,

    // After upload tasks
    pub copy_link_after_upload: bool,
    pub open_link_after_upload: bool,
    pub show_qr_after_upload: bool,
    pub shorten_link_after_upload: bool,
    /// Name pattern for the file on the server; empty keeps the file's own name.
    pub upload_name_pattern: String,

    // Capture
    pub show_cursor: bool,
    pub window_shadow: bool,
    pub show_magnifier: bool,
    pub show_crosshair: bool,
    /// Seconds to wait before a screenshot; 0 is off.
    pub capture_delay: i64,
    /// Turn the delay off again after one capture.
    pub capture_delay_once: bool,

    // Files
    pub image_format: ImageFormat,
    pub jpeg_quality: f64,
    pub save_folder_path: String,
    /// Pattern for a capture's name; slashes in it start subfolders of the capture folder.
    pub file_name_pattern: String,

    // Recording
    pub recording_format: RecordingFormat,
    pub recording_fps: i64,
    pub record_system_audio: bool,
    pub record_microphone: bool,
    pub record_cursor: bool,

    // OCR
    pub ocr_show_window: bool,
    pub history_index_text: bool,

    /// The capture actions with their shortcuts: one built-in workflow per action, then the user's own.
    pub workflows: Vec<Workflow>,
    pub launch_at_login: bool,
}

impl PrefsData {
    fn flags(&self) -> [(&'static str, bool); 14] {
        [
            ("copyLinkAfterUpload", self.copy_link_after_upload),
            ("openLinkAfterUpload", self.open_link_after_upload),
            ("showQRAfterUpload", self.show_qr_after_upload),
            ("shortenLinkAfterUpload", self.shorten_link_after_upload),
            ("showCursor", self.show_cursor),
            ("windowShadow", self.window_shadow),
            ("showMagnifier", self.show_magnifier),
            ("showCrosshair", self.show_crosshair),
            ("captureDelayOnce", self.capture_delay_once),
            ("recordSystemAudio", self.record_system_audio),
            ("recordMicrophone", self.record_microphone),
            ("recordCursor", self.record_cursor),
            ("ocrShowWindow", self.ocr_show_window),
            ("historyIndexText", self.history_index_text),
        ]
    }

    fn integers(&self) -> [(&'static str, i64); 2] {
        [("captureDelay", self.capture_delay), ("recordingFPS", self.recording_fps)]
    }

    fn strings(&self) -> [(&'static str, &str); 5] {
        [
            ("uploadNamePattern", &self.upload_name_pattern),
            ("imageFormat", self.image_format.raw()),
            ("saveFolderPath", &self.save_folder_path),
            ("fileNamePattern", &self.file_name_pattern),
            ("recordingFormat", self.recording_format.raw()),
        ]
    }

    /// The settings in `defaults`.
    fn load(defaults: &NSUserDefaults, launch_at_login: bool) -> Self {
        let flag = |key| defaults.boolForKey(&NSString::from_str(key));
        let integer = |key| defaults.integerForKey(&NSString::from_str(key)) as i64;
        let string = |key| defaults.stringForKey(&NSString::from_str(key)).map(|value| value.to_string());
        let image_format = string("imageFormat").unwrap_or_default();
        let recording_format = string("recordingFormat").unwrap_or_default();
        PrefsData {
            tasks: stored_tasks(defaults),
            copy_link_after_upload: flag("copyLinkAfterUpload"),
            open_link_after_upload: flag("openLinkAfterUpload"),
            show_qr_after_upload: flag("showQRAfterUpload"),
            shorten_link_after_upload: flag("shortenLinkAfterUpload"),
            upload_name_pattern: string("uploadNamePattern").unwrap_or_default(),
            show_cursor: flag("showCursor"),
            window_shadow: flag("windowShadow"),
            show_magnifier: flag("showMagnifier"),
            show_crosshair: flag("showCrosshair"),
            capture_delay: integer("captureDelay"),
            capture_delay_once: flag("captureDelayOnce"),
            image_format: ImageFormat::ALL.into_iter().find(|f| f.raw() == image_format).unwrap_or(ImageFormat::Png),
            jpeg_quality: defaults.doubleForKey(&NSString::from_str("jpegQuality")),
            save_folder_path: string("saveFolderPath").unwrap_or_else(default_save_folder),
            file_name_pattern: string("fileNamePattern").unwrap_or_else(|| DEFAULT_FILE_NAME.to_owned()),
            recording_format: RecordingFormat::ALL
                .into_iter()
                .find(|f| f.raw() == recording_format)
                .unwrap_or(RecordingFormat::Mp4),
            recording_fps: integer("recordingFPS"),
            record_system_audio: flag("recordSystemAudio"),
            record_microphone: flag("recordMicrophone"),
            record_cursor: flag("recordCursor"),
            ocr_show_window: flag("ocrShowWindow"),
            history_index_text: flag("historyIndexText"),
            workflows: stored_workflows(defaults),
            launch_at_login,
        }
    }
}

fn register_defaults(defaults: &NSUserDefaults) {
    let flag = |value: bool| -> Retained<AnyObject> { NSNumber::numberWithBool(value).into() };
    let integer = |value: isize| -> Retained<AnyObject> { NSNumber::numberWithInteger(value).into() };
    let string = |value: &str| -> Retained<AnyObject> { NSString::from_str(value).into() };
    let (keys, values): (Vec<_>, Vec<_>) = [
        // The first five are the switches earlier versions kept one by one; `tasks` starts from them.
        ("copyToClipboard", flag(true)),
        ("saveToFile", flag(true)),
        ("showQuickAccess", flag(true)),
        ("playSound", flag(true)),
        ("uploadAfterCapture", flag(false)),
        ("copyLinkAfterUpload", flag(true)),
        ("openLinkAfterUpload", flag(false)),
        ("showQRAfterUpload", flag(false)),
        ("shortenLinkAfterUpload", flag(false)),
        ("uploadNamePattern", string("")),
        ("showCursor", flag(false)),
        ("windowShadow", flag(true)),
        ("showMagnifier", flag(true)),
        ("showCrosshair", flag(true)),
        ("captureDelay", integer(0)),
        ("captureDelayOnce", flag(true)),
        ("imageFormat", string(ImageFormat::Png.raw())),
        ("jpegQuality", NSNumber::numberWithDouble(0.9).into()),
        ("fileNamePattern", string(DEFAULT_FILE_NAME)),
        ("nameIndex", integer(1)),
        ("recordingFormat", string(RecordingFormat::Mp4.raw())),
        ("recordingFPS", integer(60)),
        ("recordSystemAudio", flag(false)),
        ("recordMicrophone", flag(false)),
        ("recordCursor", flag(true)),
        ("ocrShowWindow", flag(true)),
        ("historyIndexText", flag(true)),
    ]
    .into_iter()
    .map(|(key, value)| (NSString::from_str(key), value))
    .unzip();
    let keys: Vec<&NSString> = keys.iter().map(|key| &**key).collect();
    let registration = NSDictionary::from_retained_objects(&keys, &values);
    // SAFETY: the values are numbers and strings, which are property list types.
    unsafe { defaults.registerDefaults(&registration) };
}

/// ~/Pictures/ShareMac.
fn default_save_folder() -> String {
    let pictures = NSSearchPathForDirectoriesInDomains(
        NSSearchPathDirectory::PicturesDirectory,
        NSSearchPathDomainMask::UserDomainMask,
        true,
    );
    let pictures = pictures.firstObject().expect("the user domain has a Pictures folder");
    format!("{pictures}/ShareMac")
}

fn stored_json<T: DeserializeOwned>(defaults: &NSUserDefaults, key: &str) -> Option<T> {
    let data = defaults.dataForKey(&NSString::from_str(key))?;
    serde_json::from_slice(&data.to_vec()).ok()
}

fn store_json(defaults: &NSUserDefaults, key: &str, value: &impl Serialize) {
    let json = serde_json::to_vec(value).expect("settings always have a JSON form");
    // SAFETY: NSData is a property list type.
    unsafe { defaults.setObject_forKey(Some(&NSData::from_vec(json)), &NSString::from_str(key)) };
}

/// The saved default tasks, or the five switches earlier versions kept one by one.
fn stored_tasks(defaults: &NSUserDefaults) -> CaptureTasks {
    stored_json(defaults, "captureTasks").unwrap_or_else(|| {
        let flag = |key| defaults.boolForKey(&NSString::from_str(key));
        CaptureTasks {
            clipboard: if flag("copyToClipboard") { ClipboardContent::Image } else { ClipboardContent::Nothing },
            save: flag("saveToFile"),
            upload: flag("uploadAfterCapture"),
            show_preview: flag("showQuickAccess"),
            play_sound: flag("playSound"),
            ..CaptureTasks::default()
        }
    })
}

/// The saved workflows, or the per-action shortcuts earlier versions kept under "hotkeys". Every action ends up with
/// its built-in workflow, including actions this version added.
fn stored_workflows(defaults: &NSUserDefaults) -> Vec<Workflow> {
    let stored: Vec<Workflow> = match stored_json::<Vec<serde_json::Value>>(defaults, "workflows") {
        // Entry by entry, so one that a newer version wrote does not cost the whole list.
        Some(saved) => saved.into_iter().filter_map(|entry| serde_json::from_value(entry).ok()).collect(),
        None => legacy_workflows(defaults),
    };
    let mut taken: HashSet<Shortcut> = stored.iter().filter_map(|workflow| workflow.shortcut).collect();
    let mut workflows: Vec<Workflow> = HotkeyAction::ALL
        .into_iter()
        .map(|action| match stored.iter().find(|workflow| workflow.is_built_in && workflow.action == action) {
            // The built-in workflows always run the default tasks; only the user's own carry a set.
            Some(existing) => Workflow { tasks: None, ..existing.clone() },
            // A new action only gets its default shortcut if the user has not given it to something else.
            None => Workflow {
                shortcut: action.default_shortcut().filter(|shortcut| taken.insert(*shortcut)),
                is_built_in: true,
                ..Workflow::new(action)
            },
        })
        .collect();
    workflows.extend(stored.into_iter().filter(|workflow| !workflow.is_built_in));
    workflows
}

fn legacy_workflows(defaults: &NSUserDefaults) -> Vec<Workflow> {
    let Some(legacy) = defaults.dictionaryForKey(&NSString::from_str("hotkeys")) else { return Vec::new() };
    let (keys, blobs) = legacy.to_vecs();
    let mut workflows = Vec::with_capacity(keys.len());
    for (key, blob) in keys.iter().zip(&blobs) {
        // Anything but data means that the dictionary is not ours.
        let Some(blob) = blob.downcast_ref::<NSData>() else { return Vec::new() };
        if let Some(action) = from_raw(&key.to_string()) {
            // An empty blob marks a shortcut the user cleared on purpose.
            let shortcut = serde_json::from_slice(&blob.to_vec()).ok();
            workflows.push(Workflow { shortcut, is_built_in: true, ..Workflow::new(action) });
        }
    }
    workflows
}

fn opens_at_login() -> bool {
    // SAFETY: the main app's service exists for every process, and reading its status has no preconditions.
    unsafe { SMAppService::mainAppService().status() == SMAppServiceStatus::Enabled }
}

fn set_opens_at_login(enabled: bool) {
    // SAFETY: registering the main app has no preconditions; problems come back as an error.
    let result = unsafe {
        let service = SMAppService::mainAppService();
        if enabled { service.registerAndReturnError() } else { service.unregisterAndReturnError() }
    };
    if let Err(error) = result {
        platform::log(&format!("launch at login failed: {}", error.localizedDescription()));
    }
}

thread_local! {
    static SHARED: Rc<Preferences> = Preferences::load(NSUserDefaults::standardUserDefaults(), true);
}

pub struct Preferences {
    pub changed: Observers,
    defaults: Retained<NSUserDefaults>,
    data: RefCell<Rc<PrefsData>>,
    /// Only the app's own instance registers hotkeys and the login item.
    live: bool,
}

impl Preferences {
    fn load(defaults: Retained<NSUserDefaults>, live: bool) -> Rc<Preferences> {
        register_defaults(&defaults);
        let data = PrefsData::load(&defaults, live && opens_at_login());
        Rc::new(Preferences { changed: Observers::default(), defaults, data: RefCell::new(Rc::new(data)), live })
    }

    /// Writes the settings that differ between `old` and `new`.
    fn save(&self, old: &PrefsData, new: &PrefsData) {
        let defaults = &self.defaults;
        if new.tasks != old.tasks {
            store_json(defaults, "captureTasks", &new.tasks);
        }
        if new.workflows != old.workflows {
            store_json(defaults, "workflows", &new.workflows);
        }
        if new.jpeg_quality != old.jpeg_quality {
            defaults.setDouble_forKey(new.jpeg_quality, &NSString::from_str("jpegQuality"));
        }
        for ((key, value), (_, before)) in new.flags().into_iter().zip(old.flags()) {
            if value != before {
                defaults.setBool_forKey(value, &NSString::from_str(key));
            }
        }
        for ((key, value), (_, before)) in new.integers().into_iter().zip(old.integers()) {
            if value != before {
                defaults.setInteger_forKey(value as isize, &NSString::from_str(key));
            }
        }
        for ((key, value), (_, before)) in new.strings().into_iter().zip(old.strings()) {
            if value != before {
                // SAFETY: NSString is a property list type.
                unsafe { defaults.setObject_forKey(Some(&NSString::from_str(value)), &NSString::from_str(key)) };
            }
        }
    }

    pub fn shared() -> Rc<Preferences> {
        SHARED.with(Rc::clone)
    }

    /// Settings kept in `defaults`, without effects on the system. For tests.
    pub fn with_defaults(defaults: Retained<NSUserDefaults>) -> Rc<Preferences> {
        Preferences::load(defaults, false)
    }

    /// A snapshot; cheap to take.
    pub fn get(&self) -> Rc<PrefsData> {
        self.data.borrow().clone()
    }

    /// Changes settings: saves the ones that differ, applies them and tells the observers.
    pub fn update(&self, f: impl FnOnce(&mut PrefsData)) {
        let old = self.get();
        let mut new = PrefsData::clone(&old);
        f(&mut new);
        if new == *old {
            return;
        }
        let new = Rc::new(new);
        *self.data.borrow_mut() = new.clone();
        self.save(&old, &new);
        if self.live {
            // A change of tasks or of a name leaves the registered keys as they are.
            let keys = |data: &PrefsData| data.workflows.iter().map(|w| (w.id, w.shortcut)).collect::<Vec<_>>();
            if keys(&new) != keys(&old) {
                services::register_hotkeys();
            }
            if new.launch_at_login != old.launch_at_login && new.launch_at_login != opens_at_login() {
                set_opens_at_login(new.launch_at_login);
            }
        }
        self.changed.notify();
    }

    pub fn save_folder(&self) -> PathBuf {
        NSString::from_str(&self.get().save_folder_path).stringByExpandingTildeInPath().to_string().into()
    }

    /// Value of `%i` for the next capture.
    pub fn name_index(&self) -> i64 {
        self.defaults.integerForKey(&NSString::from_str("nameIndex")) as i64
    }

    pub fn set_name_index(&self, index: i64) {
        self.defaults.setInteger_forKey(index as isize, &NSString::from_str("nameIndex"));
    }

    pub fn last_region(&self) -> Option<LastRegion> {
        stored_json(&self.defaults, "lastRegion")
    }

    pub fn set_last_region(&self, region: LastRegion) {
        store_json(&self.defaults, "lastRegion", &region);
    }

    /// The built-in workflow of `action`: what its menu tile runs.
    pub fn workflow_for(&self, action: HotkeyAction) -> Workflow {
        let data = self.get();
        let built_in = data.workflows.iter().find(|workflow| workflow.is_built_in && workflow.action == action);
        built_in.cloned().unwrap_or_else(|| Workflow { is_built_in: true, ..Workflow::new(action) })
    }

    /// Gives a workflow its shortcut, and takes that shortcut away from any other workflow.
    pub fn set_shortcut(&self, shortcut: Option<Shortcut>, id: Uuid) {
        self.update(|data| {
            for workflow in &mut data.workflows {
                if workflow.id == id {
                    workflow.shortcut = shortcut;
                } else if workflow.shortcut == shortcut {
                    workflow.shortcut = None;
                }
            }
        });
    }

    /// Puts the built-in workflows back on their default shortcuts; the user's own keep theirs unless they clash.
    pub fn restore_default_shortcuts(&self) {
        self.update(|data| {
            let default_keys = HotkeyAction::ALL.map(HotkeyAction::default_shortcut);
            for workflow in &mut data.workflows {
                if workflow.is_built_in {
                    workflow.shortcut = workflow.action.default_shortcut();
                } else if default_keys.contains(&workflow.shortcut) {
                    workflow.shortcut = None;
                }
            }
        });
    }
}
