//! The General, Capture and Recording tabs.

use std::rc::Rc;

use objc2::MainThreadMarker;

use super::{LiveForm, Page, note};
use crate::annotation::annotation::AnnotationTool;
use crate::core::prefs::{CAPTURE_DELAYS, Preferences, RecordingFormat, delay_title};
use crate::core::updater::Updater;
use crate::ui::kit::Binding;
use crate::ui::kit::controls::{ButtonSpec, ButtonStyle, Font, Ink, button};
use crate::ui::kit::form::{Row, Section};

pub(super) fn general(mtm: MainThreadMarker) -> Page {
    let check = ButtonSpec::text("Check for Updates…", ButtonStyle::Standard, Rc::new(|| Updater::shared().check()));
    let check = button(mtm, check);
    let sources = [&Preferences::shared().changed, &Updater::shared().changed];
    LiveForm::new(mtm, &sources, |_| {
        vec![
            Section::new("", vec![Row::toggle("Launch ShareMac at login", pref!(launch_at_login))]),
            Section::new(
                "Text recognition",
                vec![
                    Row::toggle("Show recognized text in a window", pref!(ocr_show_window)),
                    Row::toggle("Make text in captures searchable in history", pref!(history_index_text)),
                ],
            ),
            Section::new(
                "Updates",
                vec![
                    Row::toggle(
                        "Check for updates automatically",
                        Binding::new(
                            || Updater::shared().automatically_checks(),
                            |value| Updater::shared().set_automatically_checks(value),
                        ),
                    ),
                    Row::toggle(
                        "Download and install updates automatically",
                        Binding::new(
                            || Updater::shared().automatically_installs(),
                            |value| Updater::shared().set_automatically_installs(value),
                        ),
                    )
                    .enabled(|| Updater::shared().automatically_checks()),
                    // Only the button is ever disabled, not the version.
                    Row::info(&format!("Version {}", Updater::version()), &check).on_refresh({
                        let check = check.clone();
                        move || check.setEnabled(Updater::shared().can_check())
                    }),
                ],
            ),
        ]
    })
    .into_page()
}

pub(super) fn capture(mtm: MainThreadMarker) -> Page {
    let tool_keys: Vec<String> =
        AnnotationTool::ALL.iter().map(|tool| format!("{} {}", tool.key().to_uppercase(), tool.title())).collect();
    let tool_keys = note(mtm, &tool_keys.join(" · "), Font::CALLOUT, Ink::Secondary);
    let command_keys = note(
        mtm,
        "↩ Done · ⌘C Copy · ⌘S Save As · ⌘Z Undo · ⌫ Delete · Space Full screen · Right-click Reselect · Esc Cancel",
        Font::CALLOUT,
        Ink::Secondary,
    );
    LiveForm::new(mtm, &[&Preferences::shared().changed], |_| {
        vec![
            Section::new(
                "Region capture",
                vec![
                    Row::toggle("Show magnifier", pref!(show_magnifier)),
                    Row::toggle("Show crosshair", pref!(show_crosshair)),
                    Row::toggle("Include mouse pointer", pref!(show_cursor)).subtitle(|| {
                        Some("Added as an annotation you can move or delete (M adds one anywhere)".to_owned())
                    }),
                ],
            ),
            Section::new("Window capture", vec![Row::toggle("Include window shadow", pref!(window_shadow))]),
            Section::new(
                "Screenshot delay",
                vec![
                    Row::popup(
                        "Wait before capturing",
                        || CAPTURE_DELAYS.map(|seconds| (seconds, delay_title(seconds))).into(),
                        pref!(capture_delay),
                    ),
                    Row::toggle("Turn off after one capture", pref!(capture_delay_once)),
                ],
            ),
            Section::new("Annotator keys", vec![Row::custom(&tool_keys), Row::custom(&command_keys)]),
        ]
    })
    .into_page()
}

pub(super) fn recording(mtm: MainThreadMarker) -> Page {
    // A GIF has no sound.
    let has_sound = || Preferences::shared().get().recording_format != RecordingFormat::Gif;
    LiveForm::new(mtm, &[&Preferences::shared().changed], |_| {
        vec![
            Section::new(
                "Output",
                vec![
                    Row::segmented(
                        "Format",
                        RecordingFormat::ALL.map(|format| (format, format.title().to_owned())).into(),
                        pref!(recording_format),
                    ),
                    Row::popup(
                        "Frame rate",
                        || [15, 24, 30, 60].map(|fps| (fps, format!("{fps} fps"))).into(),
                        pref!(recording_fps),
                    ),
                ],
            ),
            Section::new(
                "Content",
                vec![
                    Row::toggle("Show mouse pointer", pref!(record_cursor)),
                    Row::toggle("Record system audio", pref!(record_system_audio)).enabled(has_sound),
                    Row::toggle("Record microphone", pref!(record_microphone)).enabled(has_sound),
                ],
            ),
        ]
    })
    .into_page()
}
