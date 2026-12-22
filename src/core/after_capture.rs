//! Runs the after-capture tasks of a capture (ShareX "After capture tasks").

use std::fs;
use std::path::{Path, PathBuf};

use super::capture_script;
use super::capture_tasks::{CaptureTasks, ClipboardContent};
use super::context::CaptureContext;
use super::history::{History, HistoryKind};
use super::{clipboard, export, services, sound};
use crate::platform::{Image, files, task};
use crate::ui::hud::{self, HudOptions};
use crate::ui::quick_access::{self, QuickAccessContent};
use crate::ui::{editor, pin};
use crate::upload::runner::{Completion, Uploads};

/// What the tasks work on besides the file.
enum Product {
    Image { image: Image, scale: f64 },
    Recording,
}

/// A screenshot.
pub fn process_image(image: Image, scale: f64, context: CaptureContext, tasks: CaptureTasks) {
    if tasks.play_sound {
        sound::shutter();
    }
    if tasks.open_in_editor {
        // The other tasks run on what comes out of the editor, once the user presses Done there.
        let rest = CaptureTasks { play_sound: false, ..tasks.after_annotation() };
        editor::open(image, scale, None, Some(context), Some(rest));
        return;
    }
    if tasks.clipboard == ClipboardContent::Image {
        clipboard::copy_image(&image, scale);
    }
    if tasks.pin {
        pin::show(image.clone(), scale, None);
    }
    if tasks.recognize_text {
        services::recognize_text(image.clone());
    }
    let mut file = None;
    if tasks.save {
        match export::save_to_capture_folder(&image, scale, &context) {
            Ok(saved) => {
                let size = export::pixel_size(&image);
                History::shared().add(&saved, HistoryKind::Image, size, &context, Some(image.clone()));
                file = Some(saved);
            }
            Err(error) => {
                hud::show(&format!("Couldn't save: {error}"), "exclamationmark.triangle", HudOptions::default());
            }
        }
    }
    deliver(Product::Image { image, scale }, file, context, tasks);
}

/// A finished recording, already in the capture folder and in history.
pub fn process_recording(file: PathBuf, context: CaptureContext, tasks: CaptureTasks) {
    deliver(Product::Recording, Some(file), context, tasks);
}

/// Runs the script, if there is one, and then the tasks that come after it.
fn deliver(product: Product, file: Option<PathBuf>, context: CaptureContext, tasks: CaptureTasks) {
    match (file, tasks.script_command()) {
        (Some(file), Some(command)) => {
            task::spawn(async move {
                let problem = capture_script::run(command, file.clone()).await;
                // The script may have rewritten the file, or taken it away.
                let file = file.exists().then_some(file);
                finish(product, file, context, &tasks, problem);
            });
        }
        (file, _) => finish(product, file, context, &tasks, None),
    }
}

fn finish(
    product: Product,
    file: Option<PathBuf>,
    context: CaptureContext,
    tasks: &CaptureTasks,
    problem: Option<String>,
) {
    let mut copied = None;
    if let Some(file) = &file {
        match (tasks.clipboard, &product) {
            // A recording has no image to copy; its file stands in.
            (ClipboardContent::File, _) | (ClipboardContent::Image, Product::Recording) => {
                clipboard::copy_file(file);
                copied = Some("File copied to clipboard");
            }
            (ClipboardContent::FilePath, _) => {
                clipboard::copy_text(&file.to_string_lossy());
                copied = Some("Path copied to clipboard");
            }
            (ClipboardContent::Image, Product::Image { .. }) | (ClipboardContent::Nothing, _) => {}
        }
        if tasks.show_in_finder {
            files::reveal(file);
        }
    }
    if tasks.clipboard == ClipboardContent::Image && matches!(product, Product::Image { .. }) {
        copied = Some("Copied to clipboard");
    }

    let mut previewed = false;
    if tasks.show_preview {
        // A file that is about to be deleted is not offered in the preview.
        let kept = file.clone().filter(|_| !tasks.delete_file);
        let content = match &product {
            Product::Image { image, scale } => {
                Some(QuickAccessContent::Image { image: image.clone(), scale: *scale, path: kept })
            }
            Product::Recording => kept.map(QuickAccessContent::Video),
        };
        if let Some(content) = content {
            quick_access::show(content);
            previewed = true;
        }
    }
    if let Some(problem) = problem {
        hud::show(&problem, "exclamationmark.triangle", HudOptions { duration: 4.0, ..HudOptions::default() });
    } else if !previewed && !tasks.upload {
        if matches!(product, Product::Recording) {
            copied = copied.or(Some("Recording saved"));
        }
        if let Some(copied) = copied {
            hud::show(copied, "doc.on.clipboard", HudOptions::default());
        }
    }

    if !tasks.upload {
        if tasks.delete_file
            && let Some(file) = &file
        {
            discard(file);
        }
        return;
    }
    // Last, so that the link is what ends up on the clipboard.
    let completion: Completion = match file.clone() {
        Some(file) if tasks.delete_file => Some(Box::new(move |success: bool| {
            if success {
                discard(&file);
            }
        })),
        _ => None,
    };
    match product {
        Product::Image { image, scale } => {
            Uploads::shared().upload_capture(&image, scale, file, context, false, completion);
        }
        Product::Recording => {
            if let Some(file) = file {
                Uploads::shared().upload_files(vec![file], false, completion);
            }
        }
    }
}

/// Deletes the local copy for good; history keeps the capture only if it has a link to show for it.
fn discard(file: &Path) {
    // A file that is already gone, or cannot be deleted, needs no message.
    let _ = fs::remove_file(file);
    History::shared().forget(file);
}
