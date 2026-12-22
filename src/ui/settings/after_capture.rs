//! Settings › After Capture: the default tasks, and how saved files are named and encoded.

use std::cell::Cell;
use std::rc::Rc;

use objc2::MainThreadMarker;
use objc2_app_kit::{NSAccessibility, NSMenu, NSMenuItem, NSModalResponseOK, NSOpenPanel};
use objc2_foundation::NSString;

use super::{FormRef, LiveForm, Page, lens, menu_button};
use crate::core::capture_tasks::{CaptureTasks, ClipboardContent};
use crate::core::context::CaptureContext;
use crate::core::name_pattern::{self, DEFAULT_FILE_NAME, TOKENS, Values};
use crate::core::prefs::{ImageFormat, Preferences};
use crate::platform::files::file_url;
use crate::platform::{self, CGSize};
use crate::ui::kit::Binding;
use crate::ui::kit::controls::{
    ButtonSpec, ButtonStyle, Font, Ink, Weight, button, fix_size, hstack, label, menu_item, path_label, plain_button,
    spacer, symbol, symbol_image,
};
use crate::ui::kit::form::{Row, Section};
use crate::upload::destinations::Destinations;

pub(super) fn page(mtm: MainThreadMarker) -> Page {
    let sources = [&Preferences::shared().changed, &Destinations::shared().changed];
    LiveForm::new(mtm, &sources, |form| {
        vec![
            Section::new("", capture_tasks_rows(mtm, pref!(tasks), false, form)),
            Section::new(
                "Saved files",
                vec![
                    folder_row(mtm),
                    pattern_row(mtm, "Name", DEFAULT_FILE_NAME, pref!(file_name_pattern), true)
                        .subtitle(|| Some(name_example()))
                        .subtitle_single_line(),
                    Row::popup(
                        "Format",
                        || ImageFormat::ALL.map(|format| (format, format.title().to_owned())).into(),
                        pref!(image_format),
                    ),
                    Row::slider("Quality", 0.4..=1.0, pref!(jpeg_quality))
                        .visible(|| Preferences::shared().get().image_format != ImageFormat::Png),
                ],
            ),
        ]
    })
    .into_page()
}

fn folder_row(mtm: MainThreadMarker) -> Row {
    let path = path_label(mtm, "", Font::BODY, Ink::Secondary);
    let choose = button(mtm, ButtonSpec::text("Choose…", ButtonStyle::Standard, Rc::new(choose_folder)));
    Row::info("Folder", &hstack(mtm, 8.0, &[&path, &choose])).on_refresh(move || {
        let folder = NSString::from_str(&Preferences::shared().get().save_folder_path);
        path.setStringValue(&folder.stringByAbbreviatingWithTildeInPath());
    })
}

fn choose_folder() {
    let prefs = Preferences::shared();
    let panel = NSOpenPanel::openPanel(platform::mtm());
    panel.setCanChooseDirectories(true);
    panel.setCanChooseFiles(false);
    panel.setCanCreateDirectories(true);
    panel.setDirectoryURL(Some(&file_url(&prefs.save_folder())));
    if panel.runModal() == NSModalResponseOK
        && let Some(path) = panel.URL().and_then(|url| url.path())
    {
        prefs.update(|data| data.save_folder_path = path.to_string());
    }
}

/// What the name pattern gives a capture of a Safari window, as a path below the capture folder.
fn name_example() -> String {
    let prefs = Preferences::shared();
    let data = prefs.get();
    let context = CaptureContext { app_name: "Safari".to_owned(), window_title: "Apple".to_owned() };
    let values = Values::now(context, CGSize::new(1920.0, 1080.0), prefs.name_index());
    let (mut parts, name) = name_pattern::path(&data.file_name_pattern, &values);
    parts.push(format!("{name}.{}", data.image_format.file_extension()));
    parts.join("/")
}

/// The rows that edit a set of after-capture tasks: the defaults, or the set of one workflow. The everyday tasks are
/// always there; the rest sit behind "More tasks". `form` is the form the rows go into.
///
/// A recording has no image and is always saved, so with `for_recording` the tasks that are about those are left out.
pub(super) fn capture_tasks_rows(
    mtm: MainThreadMarker,
    tasks: Binding<CaptureTasks>,
    for_recording: bool,
    form: &FormRef,
) -> Vec<Row> {
    // Open when one of them is in use, so nothing that runs is out of sight.
    let shows_more = Rc::new(Cell::new(!extras(&tasks.get(), for_recording).is_empty()));
    let toggle = |title: &str, part: fn(&mut CaptureTasks) -> &mut bool| Row::toggle(title, lens(&tasks, part));
    let extra = |row: Row| {
        let shows_more = shows_more.clone();
        row.visible(move || shows_more.get())
    };
    let needs_file = |row: Row| {
        let tasks = tasks.clone();
        row.enabled(move || for_recording || tasks.get().save)
    };

    let mut rows = vec![clipboard_row(&tasks, for_recording)];
    if !for_recording {
        rows.push(toggle("Save to capture folder", |tasks| &mut tasks.save));
    }
    rows.push(toggle("Upload", |tasks| &mut tasks.upload).subtitle(|| {
        (!Destinations::shared().can_upload()).then(|| "Add a destination in the Upload tab first".to_owned())
    }));
    rows.push(toggle("Show floating preview", |tasks| &mut tasks.show_preview));
    rows.push(toggle("Play sound", |tasks| &mut tasks.play_sound));
    rows.push(more_row(mtm, &tasks, for_recording, &shows_more, form));
    if !for_recording {
        rows.push(extra(
            toggle("Open in editor", |tasks| &mut tasks.open_in_editor)
                .subtitle(|| Some("The other tasks wait until you press Done".to_owned())),
        ));
        rows.push(extra(toggle("Pin to screen", |tasks| &mut tasks.pin)));
        rows.push(extra(toggle("Recognize text", |tasks| &mut tasks.recognize_text)));
    }
    rows.push(extra(needs_file(toggle("Show in Finder", |tasks| &mut tasks.show_in_finder))));
    rows.push(extra(needs_file(
        toggle("Run a script", |tasks| &mut tasks.run_script)
            .subtitle(|| Some("Before the upload; \"$1\" is the file".to_owned())),
    )));
    let command = Row::text("Command", "pngquant --force --ext .png \"$1\"", lens(&tasks, |tasks| &mut tasks.script))
        .monospaced()
        .no_autocorrection();
    rows.push(needs_file(command).visible({
        let (tasks, shows_more) = (tasks.clone(), shows_more.clone());
        move || shows_more.get() && tasks.get().run_script
    }));
    rows.push(extra(needs_file(
        toggle("Delete the file afterwards", |tasks| &mut tasks.delete_file)
            .subtitle(|| Some("After the upload, when there is one".to_owned())),
    )));
    rows
}

fn clipboard_row(tasks: &Binding<CaptureTasks>, for_recording: bool) -> Row {
    let stored = lens(tasks, |tasks| &mut tasks.clipboard);
    let setter = stored.clone();
    // For a recording "the image" already means its file, so the picker shows it as that.
    let shown = Binding::new(
        move || match stored.get() {
            ClipboardContent::Image if for_recording => ClipboardContent::File,
            content => content,
        },
        move |content| setter.set(content),
    );
    let options = move || {
        ClipboardContent::ALL
            .into_iter()
            .filter(|content| !for_recording || *content != ClipboardContent::Image)
            .map(|content| (content, content.title().to_owned()))
            .collect()
    };
    let tasks = tasks.clone();
    Row::popup("Copy to clipboard", options, shown).subtitle(move || {
        let tasks = tasks.get();
        (!for_recording && !tasks.save && tasks.clipboard.needs_file())
            .then(|| "Needs Save to capture folder".to_owned())
    })
}

/// The row that shows and hides the less common tasks, with the ones in use at its end.
fn more_row(
    mtm: MainThreadMarker,
    tasks: &Binding<CaptureTasks>,
    for_recording: bool,
    shows_more: &Rc<Cell<bool>>,
    form: &FormRef,
) -> Row {
    let summary = label(mtm, "", Font::BODY, Ink::Secondary);
    let chevron = symbol(mtm, "chevron.right", Font::CAPTION.size, Weight::Semibold, Ink::Secondary);
    // One width for both directions, so the summary stays put.
    fix_size(&chevron, Some(12.0), None);
    let title = label(mtm, "More tasks", Font::BODY, Ink::Primary);
    let content = hstack(mtm, 6.0, &[&title, &spacer(mtm), &summary, &chevron]);
    let toggle = {
        let (shows_more, form) = (shows_more.clone(), form.clone());
        move || {
            shows_more.set(!shows_more.get());
            form.refresh();
        }
    };
    let disclosure = plain_button(mtm, &content, Rc::new(toggle));
    let (tasks, shows_more) = (tasks.clone(), shows_more.clone());
    Row::custom(&disclosure).on_refresh(move || {
        let names = extras(&tasks.get(), for_recording);
        let text = if names.is_empty() { "None".to_owned() } else { names.join(", ") };
        summary.setStringValue(&NSString::from_str(&text));
        disclosure.setAccessibilityLabel(Some(&NSString::from_str(&format!("More tasks, {text}"))));
        let direction = if shows_more.get() { "chevron.down" } else { "chevron.right" };
        chevron.setImage(symbol_image(direction, Font::CAPTION.size, Weight::Semibold).as_deref());
    })
}

/// Short names of the tasks behind "More tasks" that will run.
fn extras(tasks: &CaptureTasks, for_recording: bool) -> Vec<&'static str> {
    let on_image = !for_recording;
    let on_file = for_recording || tasks.save;
    [
        ("Editor", on_image && tasks.open_in_editor),
        ("Pin", on_image && tasks.pin),
        ("Text", on_image && tasks.recognize_text),
        ("Finder", on_file && tasks.show_in_finder),
        ("Script", on_file && tasks.script_command().is_some()),
        ("Delete", on_file && tasks.delete_file),
    ]
    .into_iter()
    .filter_map(|(name, runs)| runs.then_some(name))
    .collect()
}

/// A text row for a name pattern, with a menu that lists the codes and appends them. With `allows_folders` the pattern
/// may name subfolders, so the menu offers the slash too.
pub(super) fn pattern_row(
    mtm: MainThreadMarker,
    title: &str,
    prompt: &str,
    pattern: Binding<String>,
    allows_folders: bool,
) -> Row {
    let codes = {
        let pattern = pattern.clone();
        move |mtm: MainThreadMarker| {
            let menu = NSMenu::new(mtm);
            let add = |title: &str, code: &'static str| {
                let pattern = pattern.clone();
                let append = move || pattern.set(pattern.get() + code);
                menu.addItem(&menu_item(mtm, title, None, Rc::new(append)));
            };
            if allows_folders {
                add("/   Subfolder", "/");
                menu.addItem(&NSMenuItem::separatorItem(mtm));
            }
            for token in &TOKENS {
                add(&format!("{}   {}", token.code, token.help), token.code);
            }
            menu
        }
    };
    let help = "Insert a code such as the date or the window title";
    let insert =
        menu_button(mtm, |action| ButtonSpec::icon("plus.circle", help, ButtonStyle::Borderless, action), codes);
    Row::text(title, prompt, pattern).accessory(&insert).no_autocorrection()
}
