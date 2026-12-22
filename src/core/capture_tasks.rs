//! What happens to a capture once it is taken, and the workflows that carry their own set of tasks.

use serde::de::{DeserializeOwned, IntoDeserializer, value::Error as ValueError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::name_pattern::is_blank;
use super::shortcut::{HotkeyAction, Shortcut};

/// The variant of a plain enum that is stored as `raw`.
pub(super) fn from_raw<T: DeserializeOwned>(raw: &str) -> Option<T> {
    T::deserialize(IntoDeserializer::<ValueError>::into_deserializer(raw)).ok()
}

/// What a capture leaves on the clipboard. An upload that copies its link, or recognized text, replaces it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ClipboardContent {
    Nothing,
    Image,
    File,
    FilePath,
}

impl ClipboardContent {
    pub const ALL: [ClipboardContent; 4] =
        [ClipboardContent::Nothing, ClipboardContent::Image, ClipboardContent::File, ClipboardContent::FilePath];

    pub fn title(self) -> &'static str {
        match self {
            ClipboardContent::Nothing => "Nothing",
            ClipboardContent::Image => "The image",
            ClipboardContent::File => "The file",
            ClipboardContent::FilePath => "The file's path",
        }
    }

    pub fn needs_file(self) -> bool {
        matches!(self, ClipboardContent::File | ClipboardContent::FilePath)
    }
}

/// What happens to a capture once it is taken (ShareX "After capture tasks").
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "StoredTasks")]
pub struct CaptureTasks {
    pub clipboard: ClipboardContent,
    pub save: bool,
    pub upload: bool,
    pub show_preview: bool,
    /// Annotate first; the other tasks run on what comes out of the editor.
    pub open_in_editor: bool,
    pub pin: bool,
    pub recognize_text: bool,
    pub show_in_finder: bool,
    pub run_script: bool,
    /// Shell command for `run_script`; the file's path is `$1`.
    pub script: String,
    /// Remove the local file once it is uploaded (or once the script ran, when nothing is uploaded).
    pub delete_file: bool,
    pub play_sound: bool,
}

impl Default for CaptureTasks {
    fn default() -> Self {
        CaptureTasks {
            clipboard: ClipboardContent::Image,
            save: true,
            upload: false,
            show_preview: true,
            open_in_editor: false,
            pin: false,
            recognize_text: false,
            show_in_finder: false,
            run_script: false,
            script: String::new(),
            delete_file: false,
            play_sound: true,
        }
    }
}

/// Every member is optional on disk, so task sets saved by other versions still load.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredTasks {
    clipboard: Option<String>,
    save: Option<bool>,
    upload: Option<bool>,
    show_preview: Option<bool>,
    open_in_editor: Option<bool>,
    pin: Option<bool>,
    recognize_text: Option<bool>,
    show_in_finder: Option<bool>,
    run_script: Option<bool>,
    script: Option<String>,
    delete_file: Option<bool>,
    play_sound: Option<bool>,
}

impl From<StoredTasks> for CaptureTasks {
    fn from(stored: StoredTasks) -> Self {
        let fallback = CaptureTasks::default();
        CaptureTasks {
            clipboard: stored.clipboard.and_then(|raw| from_raw(&raw)).unwrap_or(fallback.clipboard),
            save: stored.save.unwrap_or(fallback.save),
            upload: stored.upload.unwrap_or(fallback.upload),
            show_preview: stored.show_preview.unwrap_or(fallback.show_preview),
            open_in_editor: stored.open_in_editor.unwrap_or(fallback.open_in_editor),
            pin: stored.pin.unwrap_or(fallback.pin),
            recognize_text: stored.recognize_text.unwrap_or(fallback.recognize_text),
            show_in_finder: stored.show_in_finder.unwrap_or(fallback.show_in_finder),
            run_script: stored.run_script.unwrap_or(fallback.run_script),
            script: stored.script.unwrap_or(fallback.script),
            delete_file: stored.delete_file.unwrap_or(fallback.delete_file),
            play_sound: stored.play_sound.unwrap_or(fallback.play_sound),
        }
    }
}

impl CaptureTasks {
    /// The script to run, when there is one.
    pub fn script_command(&self) -> Option<String> {
        let command = self.script.trim_matches(|c: char| c.is_whitespace() || is_blank(c));
        (self.run_script && !command.is_empty()).then(|| command.to_owned())
    }

    /// The tasks for a capture that has already been through the annotator or the editor.
    pub fn after_annotation(&self) -> CaptureTasks {
        CaptureTasks { open_in_editor: false, ..self.clone() }
    }
}

/// A capture action with its own shortcut and, when the defaults don't fit, its own after-capture tasks (a ShareX
/// hotkey). Every action has one built-in workflow; the user can add more.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "StoredWorkflow")]
pub struct Workflow {
    #[serde(with = "super::uuid_upper")]
    pub id: Uuid,
    pub action: HotkeyAction,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<Shortcut>,
    /// `None` uses the default tasks from the settings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tasks: Option<CaptureTasks>,
    /// The user's name for a workflow they added.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// One per action, made by the app: its shortcut can be cleared, but it cannot be removed.
    pub is_built_in: bool,
}

/// Only the action is required on disk, so workflows saved by other versions still load.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredWorkflow {
    id: Option<StoredId>,
    action: HotkeyAction,
    shortcut: Option<Shortcut>,
    tasks: Option<CaptureTasks>,
    name: Option<String>,
    is_built_in: Option<bool>,
}

#[derive(Deserialize)]
struct StoredId(#[serde(with = "super::uuid_upper")] Uuid);

impl From<StoredWorkflow> for Workflow {
    fn from(stored: StoredWorkflow) -> Self {
        Workflow {
            id: stored.id.map_or_else(Uuid::new_v4, |id| id.0),
            action: stored.action,
            shortcut: stored.shortcut,
            tasks: stored.tasks,
            name: stored.name,
            is_built_in: stored.is_built_in.unwrap_or(false),
        }
    }
}

impl Workflow {
    /// A workflow of the user's: new id, no shortcut, tasks or name.
    pub fn new(action: HotkeyAction) -> Self {
        Workflow { id: Uuid::new_v4(), action, shortcut: None, tasks: None, name: None, is_built_in: false }
    }

    pub fn title(&self) -> String {
        let name = self.name.as_deref().unwrap_or_default().trim_matches(is_blank);
        let title = if name.is_empty() { self.action.title() } else { name };
        title.to_owned()
    }

    /// The built-in workflows with their default shortcuts.
    pub fn built_in() -> Vec<Workflow> {
        HotkeyAction::ALL
            .into_iter()
            .map(|action| Workflow { shortcut: action.default_shortcut(), is_built_in: true, ..Workflow::new(action) })
            .collect()
    }
}
