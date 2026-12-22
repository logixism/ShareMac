//! Central coordinator: hotkeys → capture workflows → after-capture actions.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use objc2::rc::Retained;
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSApplicationActivationOptions, NSModalResponseOK, NSOpenPanel,
    NSRunningApplication, NSScreen, NSWorkspace,
};
use objc2_core_graphics::CGRequestScreenCaptureAccess;
use objc2_foundation::{NSArray, NSString, NSURL, ns_string};
use objc2_uniform_type_identifiers::UTTypeImage;

use super::capture_tasks::{CaptureTasks, Workflow};
use super::context::CaptureScene;
use super::prefs::{LastRegion, Preferences};
use super::recorder::Recorder;
use super::screen_capture::{self, FrozenDisplay};
use super::shortcut::{HotkeyAction, Shortcut};
use super::updater::Updater;
use super::{after_capture, clipboard, export, hotkeys, recognition, sound};
use crate::annotation::annotation::AnnotatorAction;
use crate::annotation::canvas::Purpose;
use crate::error::{AppError, CaptureError};
use crate::overlay::{self, Outcome};
use crate::platform::geometry::{RectExt, display_id, screen_with_mouse, to_global, to_screen_local};
use crate::platform::graphics::cropped;
use crate::platform::task::{self, Priority};
use crate::platform::{CGRect, Image, activate_app, files, log, mtm};
use crate::ui::hud::{self, HudOptions};
use crate::ui::{editor, pin, text_result};
use crate::upload::runner::Uploads;

thread_local! {
    /// The app the user was in before the overlay appeared.
    static PREVIOUS_APP: RefCell<Option<Retained<NSRunningApplication>>> = const { RefCell::new(None) };
}

pub fn start() {
    register_hotkeys();
    Updater::shared().start();
    if !screen_capture::has_permission() {
        CGRequestScreenCaptureAccess();
    }
}

/// Registers the shortcuts of every workflow.
pub fn register_hotkeys() {
    let prefs = Preferences::shared().get();
    let bindings = prefs.workflows.iter().filter_map(|workflow| {
        let shortcut = workflow.shortcut?;
        let id = workflow.id;
        // Looked up when the key is pressed, so a change of tasks needs no new registration.
        let action: Rc<dyn Fn()> = Rc::new(move || {
            let prefs = Preferences::shared().get();
            if let Some(current) = prefs.workflows.iter().find(|workflow| workflow.id == id) {
                run(current);
            }
        });
        Some((shortcut, action))
    });
    hotkeys::register(bindings.collect::<Vec<(Shortcut, Rc<dyn Fn()>)>>());
}

/// Runs the built-in workflow of `action`, as its menu tile does.
pub fn run_action(action: HotkeyAction) {
    run(&Preferences::shared().workflow_for(action));
}

pub fn run(workflow: &Workflow) {
    let action = workflow.action;
    let tasks = workflow.tasks.clone().unwrap_or_else(|| Preferences::shared().get().tasks.clone());
    let delay = if action.is_screenshot() { take_delay() } else { 0 };
    match action {
        HotkeyAction::CaptureRegion => begin_overlay(Purpose::Region, delay, tasks),
        HotkeyAction::CaptureWindow => begin_overlay(Purpose::Window, delay, tasks),
        HotkeyAction::CaptureFullscreen => capture_fullscreen(delay, tasks),
        HotkeyAction::CaptureActiveWindow => capture_active_window(delay, tasks),
        HotkeyAction::CaptureLastRegion => capture_last_region(delay, tasks),
        HotkeyAction::RecordScreen => {
            let recorder = Recorder::shared();
            if recorder.is_recording() {
                recorder.stop(false);
            } else {
                begin_overlay(Purpose::RecordRegion, 0, tasks);
            }
        }
        HotkeyAction::RecognizeText => begin_overlay(Purpose::OcrRegion, 0, tasks),
        HotkeyAction::PickColor => begin_overlay(Purpose::ColorPicker, 0, tasks),
        HotkeyAction::UploadFile => Uploads::shared().choose_files(),
        HotkeyAction::UploadClipboard => Uploads::shared().upload_clipboard(),
    }
}

/// The screenshot delay to use now, in seconds. A delay set for one capture only turns itself off here.
fn take_delay() -> i64 {
    let preferences = Preferences::shared();
    let prefs = preferences.get();
    if prefs.capture_delay_once && prefs.capture_delay > 0 {
        preferences.update(|prefs| prefs.capture_delay = 0);
    }
    prefs.capture_delay
}

/// Whether an overlay can open now: one that is in use is not taken away from the user.
fn can_begin(purpose: Purpose) -> bool {
    !overlay::is_active() && (purpose != Purpose::RecordRegion || !Recorder::shared().is_busy())
}

fn begin_overlay(purpose: Purpose, delay: i64, tasks: CaptureTasks) {
    if !can_begin(purpose) {
        return;
    }
    task::spawn(async move {
        // Another capture can have opened its overlay during the countdown.
        if !ready(delay).await || !can_begin(purpose) {
            return;
        }
        let windows = if purpose == Purpose::ColorPicker { Vec::new() } else { screen_capture::visible_windows() };
        let scene = CaptureScene::new(windows);
        match screen_capture::freeze_displays(None).await {
            Ok(displays) => {
                if !can_begin(purpose) {
                    return;
                }
                remember_frontmost_app();
                overlay::begin(displays, scene.windows.clone(), purpose, move |outcome| {
                    handle(outcome, purpose, scene, tasks);
                });
            }
            Err(error) => report(&error),
        }
    });
}

/// Runs a capture that needs no overlay: countdown, permission check, error reporting.
fn capture(delay: i64, body: impl AsyncFnOnce(CaptureScene) -> Result<(), AppError> + 'static) {
    task::spawn(async move {
        if !ready(delay).await {
            return;
        }
        if let Err(error) = body(CaptureScene::new(screen_capture::visible_windows())).await {
            report(&error);
        }
    });
}

fn capture_fullscreen(delay: i64, tasks: CaptureTasks) {
    capture(delay, async move |scene: CaptureScene| {
        let screen = screen_with_mouse();
        if let Some(display) = screen_capture::freeze_displays(screen.as_deref()).await?.first() {
            let image = display.image_with_cursor(Preferences::shared().get().show_cursor);
            after_capture::process_image(image, display.pixel_scale(), scene.frontmost, tasks);
        }
        Ok(())
    });
}

fn capture_active_window(delay: i64, tasks: CaptureTasks) {
    capture(delay, async move |scene: CaptureScene| {
        let id = scene.active_window.as_ref().ok_or(CaptureError::NoActiveWindow)?.id;
        capture_window(id, &scene, tasks).await
    });
}

async fn capture_window(id: u32, scene: &CaptureScene, tasks: CaptureTasks) -> Result<(), AppError> {
    let (image, scale) = screen_capture::capture_window(id).await?;
    after_capture::process_image(image, scale, scene.context_for(id), tasks);
    Ok(())
}

/// Captures the area of the last region capture again, without the overlay (ShareX "Last region").
fn capture_last_region(delay: i64, tasks: CaptureTasks) {
    let target = Preferences::shared().last_region().and_then(|region| {
        let screen = NSScreen::screens(mtm()).iter().find(|screen| display_id(screen) == Some(region.display_id))?;
        Some((region.rect, screen))
    });
    let Some((rect, screen)) = target else {
        // Nothing to repeat yet, or that display is gone: let the user pick a region.
        begin_overlay(Purpose::Region, delay, tasks);
        return;
    };
    capture(delay, async move |scene: CaptureScene| {
        if let Some(display) = screen_capture::freeze_displays(Some(&screen)).await?.first() {
            process_area(display, rect, &scene, tasks);
        }
        Ok(())
    });
}

/// Hands the part of a frozen display under `rect` (its top-left-origin points) to the after-capture tasks.
fn process_area(display: &FrozenDisplay, rect: CGRect, scene: &CaptureScene, tasks: CaptureTasks) {
    let scale = display.pixel_scale();
    let image = display.image_with_cursor(Preferences::shared().get().show_cursor);
    if let Some(image) = cropped(&image, rect, scale) {
        let context = scene.context_at(to_global(rect, &display.screen));
        after_capture::process_image(image, scale, context, tasks);
    }
}

fn remember_region(screen_rect: CGRect) {
    let center = screen_rect.center();
    let Some(screen) = NSScreen::screens(mtm()).iter().find(|screen| screen.frame().contains(center)) else { return };
    if let Some(display_id) = display_id(&screen) {
        let rect = to_screen_local(screen_rect, &screen);
        Preferences::shared().set_last_region(LastRegion { display_id, rect });
    }
}

fn handle(outcome: Outcome, purpose: Purpose, scene: CaptureScene, tasks: CaptureTasks) {
    match outcome {
        Outcome::Cancelled => restore_focus(),
        Outcome::Color(color) => {
            let hex = color.hex();
            clipboard::copy_text(&hex);
            let options = HudOptions { swatch: Some(color), ..HudOptions::default() };
            hud::show(&format!("Copied {hex}"), "eyedropper", options);
            restore_focus();
        }
        Outcome::Annotated { image, scale, screen_rect, action } => {
            remember_region(screen_rect);
            match action {
                AnnotatorAction::Done => {
                    // The capture was annotated in place; it does not go through the editor as well.
                    let context = scene.context_at(screen_rect);
                    after_capture::process_image(image, scale, context, tasks.after_annotation());
                    restore_focus();
                }
                AnnotatorAction::Copy => {
                    if tasks.play_sound {
                        sound::shutter();
                    }
                    clipboard::copy_image(&image, scale);
                    hud::show("Copied to clipboard", "doc.on.clipboard", HudOptions::default());
                    restore_focus();
                }
                AnnotatorAction::SaveAs => {
                    PREVIOUS_APP.set(None);
                    export::save_as(&image, scale, &scene.context_at(screen_rect));
                }
                AnnotatorAction::Pin => {
                    pin::show(image, scale, Some(screen_rect));
                    restore_focus();
                }
                AnnotatorAction::Ocr => {
                    PREVIOUS_APP.set(None);
                    recognize_text(image);
                }
                AnnotatorAction::Cancel => restore_focus(),
            }
        }
        Outcome::Area { display, rect, window_id } => match purpose {
            Purpose::Window => {
                restore_focus();
                task::spawn(async move {
                    let Some(id) = window_id else {
                        process_area(&display, rect, &scene, tasks);
                        return;
                    };
                    if let Err(error) = capture_window(id, &scene, tasks).await {
                        report(&error);
                    }
                });
            }
            Purpose::OcrRegion => {
                PREVIOUS_APP.set(None);
                if let Some(image) = cropped(&display.image, rect, display.pixel_scale()) {
                    recognize_text(image);
                }
            }
            Purpose::RecordRegion => {
                restore_focus();
                let context = scene.context_at(to_global(rect, &display.screen));
                Recorder::shared().start(&display, rect, context, tasks);
            }
            Purpose::Region | Purpose::ColorPicker | Purpose::Editor => restore_focus(),
        },
    }
}

pub fn recognize_text(image: Image) {
    task::spawn(async move {
        let result = recognition::recognize(image, Priority::UserInitiated).await;
        if result.is_empty() {
            hud::show("No text found", "text.viewfinder", HudOptions::default());
            return;
        }
        clipboard::copy_text(&result.combined());
        if Preferences::shared().get().ocr_show_window {
            text_result::show(result);
        } else {
            hud::show("Text copied to clipboard", "text.viewfinder", HudOptions::default());
        }
    });
}

/// Asks for an image file and opens it in the editor.
pub fn open_image_in_editor() {
    activate_app();
    let panel = NSOpenPanel::openPanel(mtm());
    // SAFETY: the constant is valid for the life of the process.
    panel.setAllowedContentTypes(&NSArray::from_slice(&[unsafe { UTTypeImage }]));
    panel.setAllowsMultipleSelection(false);
    panel.setDirectoryURL(Some(&files::file_url(&Preferences::shared().save_folder())));
    if panel.runModal() != NSModalResponseOK {
        return;
    }
    if let Some(file) = panel.URL().and_then(|url| url.to_file_path()) {
        open_in_editor(&file);
    }
}

pub fn open_in_editor(file: &Path) {
    match export::load(file) {
        Some((image, scale)) => editor::open(image, scale, Some(file.to_owned()), None, None),
        None => {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            hud::show(&format!("Couldn't open {name}"), "exclamationmark.triangle", HudOptions::default());
        }
    }
}

/// Counts down `delay` seconds; true when the screen may be captured then.
async fn ready(delay: i64) -> bool {
    if delay > 0 {
        countdown(delay).await;
    }
    ensure_permission()
}

async fn countdown(seconds: i64) {
    for remaining in (1..=seconds).rev() {
        let options = HudOptions { duration: 0.9, ..HudOptions::default() };
        hud::show(&format!("Capturing in {remaining}…"), "timer", options);
        task::sleep(Duration::from_secs(1)).await;
    }
    hud::hide();
    // Time for the message to leave the screen.
    task::sleep(Duration::from_millis(150)).await;
}

/// True when the screen may be captured; otherwise explains what to do.
fn ensure_permission() -> bool {
    if screen_capture::ensure_permission() {
        return true;
    }
    activate_app();
    let alert = NSAlert::new(mtm());
    alert.setMessageText(ns_string!("Screen Recording Permission Needed"));
    alert.setInformativeText(&NSString::from_str(&CaptureError::PermissionDenied.to_string()));
    alert.addButtonWithTitle(ns_string!("Open System Settings"));
    alert.addButtonWithTitle(ns_string!("Cancel"));
    if alert.runModal() == NSAlertFirstButtonReturn {
        let settings = ns_string!("x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture");
        if let Some(url) = NSURL::URLWithString(settings) {
            files::open_url(&url);
        }
    }
    false
}

fn remember_frontmost_app() {
    let own = std::process::id() as i32;
    let front = NSWorkspace::sharedWorkspace().frontmostApplication();
    PREVIOUS_APP.set(front.filter(|app| app.processIdentifier() != own));
}

/// Gives focus back to the app the user was in before the overlay appeared.
fn restore_focus() {
    if let Some(app) = PREVIOUS_APP.take() {
        app.activateWithOptions(NSApplicationActivationOptions::empty());
    }
}

/// Logs an error and shows it to the user.
pub fn report(error: &AppError) {
    let message = error.to_string();
    log(&message);
    hud::show(&message, "exclamationmark.triangle", HudOptions { duration: 4.0, ..HudOptions::default() });
}
