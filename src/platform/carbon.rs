//! The parts of Carbon's HIToolbox that have no Rust binding: global hotkeys and keyboard layouts.
#![allow(non_upper_case_globals, non_snake_case)]

use std::ffi::c_void;

use objc2_core_foundation::{CFString, CFType};

pub type OSStatus = i32;
pub type OSType = u32;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct EventHotKeyID {
    pub signature: OSType,
    pub id: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct EventTypeSpec {
    pub event_class: OSType,
    pub event_kind: u32,
}

pub type EventHotKeyRef = *mut c_void;
pub type EventRef = *mut c_void;
pub type EventTargetRef = *mut c_void;
pub type EventHandlerRef = *mut c_void;
pub type EventHandlerCallRef = *mut c_void;
pub type EventHandlerUPP = extern "C" fn(EventHandlerCallRef, EventRef, *mut c_void) -> OSStatus;

pub const kEventClassKeyboard: OSType = u32::from_be_bytes(*b"keyb");
pub const kEventHotKeyPressed: u32 = 5;
pub const kEventParamDirectObject: OSType = u32::from_be_bytes(*b"----");
pub const typeEventHotKeyID: OSType = u32::from_be_bytes(*b"hkid");

pub const cmdKey: u32 = 1 << 8;
pub const shiftKey: u32 = 1 << 9;
pub const optionKey: u32 = 1 << 11;
pub const controlKey: u32 = 1 << 12;

pub const kUCKeyActionDisplay: u16 = 3;
pub const kUCKeyTranslateNoDeadKeysBit: u32 = 0;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    pub fn RegisterEventHotKey(
        key_code: u32,
        modifiers: u32,
        id: EventHotKeyID,
        target: EventTargetRef,
        options: u32,
        out_ref: *mut EventHotKeyRef,
    ) -> OSStatus;
    pub fn UnregisterEventHotKey(hot_key: EventHotKeyRef) -> OSStatus;
    pub fn InstallEventHandler(
        target: EventTargetRef,
        handler: EventHandlerUPP,
        type_count: usize,
        types: *const EventTypeSpec,
        user_data: *mut c_void,
        out_ref: *mut EventHandlerRef,
    ) -> OSStatus;
    pub fn GetApplicationEventTarget() -> EventTargetRef;
    pub fn GetEventParameter(
        event: EventRef,
        name: OSType,
        desired_type: OSType,
        actual_type: *mut OSType,
        buffer_size: usize,
        actual_size: *mut usize,
        data: *mut c_void,
    ) -> OSStatus;

    /// Follows the Create rule: the caller releases the result.
    pub fn TISCopyCurrentKeyboardLayoutInputSource() -> *mut CFType;
    /// Follows the Get rule. For `kTISPropertyUnicodeKeyLayoutData` the result is a `CFData`.
    pub fn TISGetInputSourceProperty(source: *const CFType, key: *const CFString) -> *const c_void;
    pub static kTISPropertyUnicodeKeyLayoutData: *const CFString;
    pub fn UCKeyTranslate(
        layout: *const c_void,
        virtual_key_code: u16,
        key_action: u16,
        modifier_key_state: u32,
        keyboard_type: u32,
        options: u32,
        dead_key_state: *mut u32,
        max_length: usize,
        actual_length: *mut usize,
        string: *mut u16,
    ) -> OSStatus;
    pub fn LMGetKbdType() -> u8;
}

pub const kVK_ANSI_C: u32 = 0x08;
pub const kVK_ANSI_1: u32 = 0x12;
pub const kVK_ANSI_2: u32 = 0x13;
pub const kVK_ANSI_3: u32 = 0x14;
pub const kVK_ANSI_4: u32 = 0x15;
pub const kVK_ANSI_6: u32 = 0x16;
pub const kVK_ANSI_5: u32 = 0x17;
pub const kVK_ANSI_7: u32 = 0x1A;
pub const kVK_ANSI_KeypadEnter: u32 = 0x4C;
pub const kVK_Return: u32 = 0x24;
pub const kVK_Tab: u32 = 0x30;
pub const kVK_Space: u32 = 0x31;
pub const kVK_Delete: u32 = 0x33;
pub const kVK_Escape: u32 = 0x35;
pub const kVK_F17: u32 = 0x40;
pub const kVK_F18: u32 = 0x4F;
pub const kVK_F19: u32 = 0x50;
pub const kVK_F5: u32 = 0x60;
pub const kVK_F6: u32 = 0x61;
pub const kVK_F7: u32 = 0x62;
pub const kVK_F3: u32 = 0x63;
pub const kVK_F8: u32 = 0x64;
pub const kVK_F9: u32 = 0x65;
pub const kVK_F11: u32 = 0x67;
pub const kVK_F13: u32 = 0x69;
pub const kVK_F16: u32 = 0x6A;
pub const kVK_F14: u32 = 0x6B;
pub const kVK_F10: u32 = 0x6D;
pub const kVK_F12: u32 = 0x6F;
pub const kVK_F15: u32 = 0x71;
pub const kVK_Home: u32 = 0x73;
pub const kVK_PageUp: u32 = 0x74;
pub const kVK_ForwardDelete: u32 = 0x75;
pub const kVK_F4: u32 = 0x76;
pub const kVK_End: u32 = 0x77;
pub const kVK_F2: u32 = 0x78;
pub const kVK_PageDown: u32 = 0x79;
pub const kVK_F1: u32 = 0x7A;
pub const kVK_LeftArrow: u32 = 0x7B;
pub const kVK_RightArrow: u32 = 0x7C;
pub const kVK_DownArrow: u32 = 0x7D;
pub const kVK_UpArrow: u32 = 0x7E;
