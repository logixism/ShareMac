//! Keyboard shortcuts and the actions they trigger.
// Key codes keep the names of Carbon's headers.
#![allow(non_upper_case_globals)]

use std::ptr::NonNull;

use objc2_app_kit::NSEventModifierFlags;
use objc2_core_foundation::{CFData, CFRetained};
use serde::{Deserialize, Serialize};

use crate::platform::carbon::*;

/// A global keyboard shortcut (virtual key code + modifiers).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Shortcut {
    pub key_code: u32,
    /// `NSEventModifierFlags` raw value, device-independent subset.
    pub modifiers: u64,
}

impl Shortcut {
    pub const RELEVANT: NSEventModifierFlags = NSEventModifierFlags::Command
        .union(NSEventModifierFlags::Option)
        .union(NSEventModifierFlags::Control)
        .union(NSEventModifierFlags::Shift);

    pub fn new(key_code: u32, modifiers: NSEventModifierFlags) -> Self {
        Shortcut { key_code, modifiers: modifiers.intersection(Self::RELEVANT).0 as u64 }
    }

    fn has(&self, flag: NSEventModifierFlags) -> bool {
        self.modifiers & flag.0 as u64 != 0
    }

    pub fn carbon_modifiers(&self) -> u32 {
        [
            (NSEventModifierFlags::Command, cmdKey),
            (NSEventModifierFlags::Option, optionKey),
            (NSEventModifierFlags::Control, controlKey),
            (NSEventModifierFlags::Shift, shiftKey),
        ]
        .into_iter()
        .filter(|(flag, _)| self.has(*flag))
        .fold(0, |all, (_, key)| all | key)
    }

    /// "⌥⇧4".
    pub fn display(&self) -> String {
        let mut text = String::new();
        for (flag, symbol) in [
            (NSEventModifierFlags::Control, '⌃'),
            (NSEventModifierFlags::Option, '⌥'),
            (NSEventModifierFlags::Shift, '⇧'),
            (NSEventModifierFlags::Command, '⌘'),
        ] {
            if self.has(flag) {
                text.push(symbol);
            }
        }
        text + &key_name(self.key_code)
    }

    pub fn is_function_key(key_code: u32) -> bool {
        matches!(
            key_code,
            kVK_F1
                | kVK_F2
                | kVK_F3
                | kVK_F4
                | kVK_F5
                | kVK_F6
                | kVK_F7
                | kVK_F8
                | kVK_F9
                | kVK_F10
                | kVK_F11
                | kVK_F12
                | kVK_F13
                | kVK_F14
                | kVK_F15
                | kVK_F16
                | kVK_F17
                | kVK_F18
                | kVK_F19
        )
    }
}

/// The name of a key; for a key that types something, its character in the current keyboard layout.
fn key_name(code: u32) -> String {
    match special_key(code) {
        Some(name) => name.to_owned(),
        None => layout_character(code).unwrap_or_else(|| format!("#{code}")),
    }
}

fn special_key(code: u32) -> Option<&'static str> {
    Some(match code {
        kVK_Return => "↩",
        kVK_Tab => "⇥",
        kVK_Space => "Space",
        kVK_Delete => "⌫",
        kVK_Escape => "⎋",
        kVK_ForwardDelete => "⌦",
        kVK_LeftArrow => "←",
        kVK_RightArrow => "→",
        kVK_UpArrow => "↑",
        kVK_DownArrow => "↓",
        kVK_Home => "↖",
        kVK_End => "↘",
        kVK_PageUp => "⇞",
        kVK_PageDown => "⇟",
        kVK_F1 => "F1",
        kVK_F2 => "F2",
        kVK_F3 => "F3",
        kVK_F4 => "F4",
        kVK_F5 => "F5",
        kVK_F6 => "F6",
        kVK_F7 => "F7",
        kVK_F8 => "F8",
        kVK_F9 => "F9",
        kVK_F10 => "F10",
        kVK_F11 => "F11",
        kVK_F12 => "F12",
        kVK_F13 => "F13",
        kVK_F14 => "F14",
        kVK_F15 => "F15",
        kVK_F16 => "F16",
        kVK_F17 => "F17",
        kVK_F18 => "F18",
        kVK_F19 => "F19",
        _ => return None,
    })
}

/// What `code` types without modifiers, in upper case.
fn layout_character(code: u32) -> Option<String> {
    let code = u16::try_from(code).ok()?;
    // SAFETY: the call takes no arguments and the result is ours to release.
    let source = unsafe { NonNull::new(TISCopyCurrentKeyboardLayoutInputSource()).map(|s| CFRetained::from_raw(s)) }?;
    // SAFETY: the source is alive, and the key is a constant of the framework.
    let data = unsafe { TISGetInputSourceProperty(&*source, kTISPropertyUnicodeKeyLayoutData) }.cast::<CFData>();
    // SAFETY: this property is a CFData owned by `source`, which outlives the reference.
    let layout = unsafe { data.as_ref() }?.byte_ptr();
    let mut dead_keys = 0;
    let mut length = 0;
    let mut characters = [0u16; 4];
    // SAFETY: `layout` points into `data`, and the output pointers are valid for the capacity passed along.
    let status = unsafe {
        UCKeyTranslate(
            layout.cast(),
            code,
            kUCKeyActionDisplay,
            0,
            LMGetKbdType().into(),
            kUCKeyTranslateNoDeadKeysBit,
            &mut dead_keys,
            characters.len(),
            &mut length,
            characters.as_mut_ptr(),
        )
    };
    (status == 0 && length > 0).then(|| String::from_utf16_lossy(&characters[..length]).to_uppercase())
}

/// Things a global hotkey can trigger.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HotkeyAction {
    CaptureRegion,
    CaptureWindow,
    CaptureFullscreen,
    CaptureActiveWindow,
    CaptureLastRegion,
    RecordScreen,
    RecognizeText,
    PickColor,
    UploadFile,
    UploadClipboard,
}

impl HotkeyAction {
    pub const ALL: [HotkeyAction; 10] = [
        HotkeyAction::CaptureRegion,
        HotkeyAction::CaptureWindow,
        HotkeyAction::CaptureFullscreen,
        HotkeyAction::CaptureActiveWindow,
        HotkeyAction::CaptureLastRegion,
        HotkeyAction::RecordScreen,
        HotkeyAction::RecognizeText,
        HotkeyAction::PickColor,
        HotkeyAction::UploadFile,
        HotkeyAction::UploadClipboard,
    ];

    pub fn title(self) -> &'static str {
        match self {
            HotkeyAction::CaptureRegion => "Capture Region",
            HotkeyAction::CaptureWindow => "Capture Window",
            HotkeyAction::CaptureFullscreen => "Capture Full Screen",
            HotkeyAction::CaptureActiveWindow => "Capture Active Window",
            HotkeyAction::CaptureLastRegion => "Capture Last Region",
            HotkeyAction::RecordScreen => "Record Screen",
            HotkeyAction::RecognizeText => "Capture Text (OCR)",
            HotkeyAction::PickColor => "Screen Color Picker",
            HotkeyAction::UploadFile => "Upload File",
            HotkeyAction::UploadClipboard => "Upload from Clipboard",
        }
    }

    /// The label of its menu tile.
    pub fn short_title(self) -> &'static str {
        match self {
            HotkeyAction::CaptureRegion => "Region",
            HotkeyAction::CaptureWindow => "Window",
            HotkeyAction::CaptureFullscreen => "Full Screen",
            HotkeyAction::CaptureActiveWindow => "Active Window",
            HotkeyAction::CaptureLastRegion => "Last Region",
            HotkeyAction::RecordScreen => "Record",
            HotkeyAction::RecognizeText => "Text (OCR)",
            HotkeyAction::PickColor => "Color Picker",
            HotkeyAction::UploadFile => "Upload File…",
            HotkeyAction::UploadClipboard => "Upload Clipboard",
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            HotkeyAction::CaptureRegion => "rectangle.dashed",
            HotkeyAction::CaptureWindow => "macwindow",
            HotkeyAction::CaptureFullscreen => "display",
            HotkeyAction::CaptureActiveWindow => "macwindow.on.rectangle",
            HotkeyAction::CaptureLastRegion => "repeat",
            HotkeyAction::RecordScreen => "record.circle",
            HotkeyAction::RecognizeText => "text.viewfinder",
            HotkeyAction::PickColor => "eyedropper",
            HotkeyAction::UploadFile => "arrow.up.doc",
            HotkeyAction::UploadClipboard => "arrow.up.doc.on.clipboard",
        }
    }

    /// Uploads have no shortcut until the user gives them one, as in ShareX.
    pub fn default_shortcut(self) -> Option<Shortcut> {
        let key_code = match self {
            HotkeyAction::CaptureRegion => kVK_ANSI_4,
            HotkeyAction::CaptureWindow => kVK_ANSI_5,
            HotkeyAction::CaptureFullscreen => kVK_ANSI_3,
            HotkeyAction::CaptureActiveWindow => kVK_ANSI_7,
            HotkeyAction::CaptureLastRegion => kVK_ANSI_1,
            HotkeyAction::RecordScreen => kVK_ANSI_6,
            HotkeyAction::RecognizeText => kVK_ANSI_2,
            HotkeyAction::PickColor => kVK_ANSI_C,
            HotkeyAction::UploadFile | HotkeyAction::UploadClipboard => return None,
        };
        Some(Shortcut::new(key_code, NSEventModifierFlags::Option.union(NSEventModifierFlags::Shift)))
    }

    pub fn is_upload(self) -> bool {
        matches!(self, HotkeyAction::UploadFile | HotkeyAction::UploadClipboard)
    }

    /// Takes a still image, so the screenshot delay applies to it.
    pub fn is_screenshot(self) -> bool {
        matches!(
            self,
            HotkeyAction::CaptureRegion
                | HotkeyAction::CaptureWindow
                | HotkeyAction::CaptureFullscreen
                | HotkeyAction::CaptureActiveWindow
                | HotkeyAction::CaptureLastRegion
        )
    }

    /// Produces a capture, so after-capture tasks apply to it.
    pub fn has_tasks(self) -> bool {
        self.is_screenshot() || self == HotkeyAction::RecordScreen
    }
}
