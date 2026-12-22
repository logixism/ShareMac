//! Settings, capture, and what happens to a capture afterwards.

pub mod after_capture;
pub mod capture_script;
pub mod capture_tasks;
pub mod clipboard;
pub mod context;
pub mod export;
pub mod gif;
pub mod history;
pub mod hotkeys;
pub mod keychain;
pub mod name_pattern;
pub mod prefs;
pub mod recognition;
pub mod recorder;
pub mod screen_capture;
pub mod services;
pub mod shortcut;
pub mod sound;
pub mod updater;

/// Serde format for UUIDs in upper case, the way Foundation writes them. Use with `#[serde(with = "…")]`.
pub mod uuid_upper {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};
    use uuid::Uuid;

    pub fn serialize<S: Serializer>(id: &Uuid, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(id.hyphenated().encode_upper(&mut Uuid::encode_buffer()))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Uuid, D::Error> {
        Uuid::try_parse(&String::deserialize(deserializer)?).map_err(D::Error::custom)
    }
}
