//! System-wide hotkeys with the Carbon event manager (no Accessibility permission needed).

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr;
use std::rc::Rc;

use super::services;
use super::shortcut::Shortcut;
use crate::platform::carbon::{
    EventHandlerCallRef, EventHotKeyID, EventHotKeyRef, EventRef, EventTypeSpec, GetApplicationEventTarget,
    GetEventParameter, InstallEventHandler, OSStatus, OSType, RegisterEventHotKey, UnregisterEventHotKey,
    kEventClassKeyboard, kEventHotKeyPressed, kEventParamDirectObject, typeEventHotKeyID,
};
use crate::platform::log;
use crate::platform::task::on_main;

const SIGNATURE: OSType = u32::from_be_bytes(*b"SMAC");

struct Hotkey {
    id: u32,
    reference: EventHotKeyRef,
    handler: Rc<dyn Fn()>,
}

#[derive(Default)]
struct Center {
    hotkeys: RefCell<Vec<Hotkey>>,
    installed: Cell<bool>,
    suspended: Cell<bool>,
}

thread_local! {
    static CENTER: Center = Center::default();
}

/// Replaces every registered hotkey.
pub fn register(bindings: Vec<(Shortcut, Rc<dyn Fn()>)>) {
    CENTER.with(|center| {
        center.unregister_all();
        center.install_if_needed();
        if center.suspended.get() {
            return;
        }
        let hotkeys = (1..).zip(bindings).filter_map(|(id, (shortcut, handler))| {
            let mut reference = ptr::null_mut();
            let hotkey_id = EventHotKeyID { signature: SIGNATURE, id };
            // SAFETY: the target lives as long as the application, and `reference` outlives the call.
            let status = unsafe {
                RegisterEventHotKey(
                    shortcut.key_code,
                    shortcut.carbon_modifiers(),
                    hotkey_id,
                    GetApplicationEventTarget(),
                    0,
                    &mut reference,
                )
            };
            if status != 0 || reference.is_null() {
                log(&format!("failed to register hotkey {} ({status})", shortcut.display()));
                return None;
            }
            Some(Hotkey { id, reference, handler })
        });
        let hotkeys = hotkeys.collect();
        center.hotkeys.replace(hotkeys);
    });
}

/// Temporarily disables hotkeys (while the user records a new shortcut).
pub fn set_suspended(suspended: bool) {
    CENTER.with(|center| {
        center.suspended.set(suspended);
        if suspended {
            center.unregister_all();
        }
    });
    if !suspended {
        services::register_hotkeys();
    }
}

impl Center {
    fn unregister_all(&self) {
        for hotkey in self.hotkeys.take() {
            // SAFETY: the reference comes from a successful registration and is used for the last time.
            unsafe { UnregisterEventHotKey(hotkey.reference) };
        }
    }

    fn install_if_needed(&self) {
        if self.installed.replace(true) {
            return;
        }
        let pressed = EventTypeSpec { event_class: kEventClassKeyboard, event_kind: kEventHotKeyPressed };
        // SAFETY: the one event type outlives the call, and the handler uses no user data.
        unsafe {
            InstallEventHandler(
                GetApplicationEventTarget(),
                hotkey_pressed,
                1,
                &pressed,
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
    }
}

extern "C" fn hotkey_pressed(_call: EventHandlerCallRef, event: EventRef, _user_data: *mut c_void) -> OSStatus {
    let mut hotkey = EventHotKeyID::default();
    // SAFETY: the buffer is as large as stated and has the type that is asked for.
    unsafe {
        GetEventParameter(
            event,
            kEventParamDirectObject,
            typeEventHotKeyID,
            ptr::null_mut(),
            size_of::<EventHotKeyID>(),
            ptr::null_mut(),
            (&raw mut hotkey).cast(),
        )
    };
    let id = hotkey.id;
    // Outside the event handler, because the action may run a modal loop.
    on_main(move || fire(id));
    0
}

fn fire(id: u32) {
    let handler = CENTER.with(|center| {
        let hotkeys = center.hotkeys.borrow();
        hotkeys.iter().find(|hotkey| hotkey.id == id).map(|hotkey| Rc::clone(&hotkey.handler))
    });
    if let Some(handler) = handler {
        handler();
    }
}
