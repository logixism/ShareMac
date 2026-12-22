//! Settings › Upload. Starts as one section that asks for a destination; what to pick and what to do after an upload
//! only show up once there is something to pick from.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::{Retained, Weak as ObjcWeak};
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSBackingStoreType, NSDragOperation, NSDraggingDestination, NSDraggingInfo, NSModalResponse, NSModalResponseOK,
    NSOpenPanel, NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypeURL, NSView, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{
    NSArray, NSData, NSDataReadingOptions, NSObjectProtocol, NSString, NSURL, NSURLComponents, ns_string,
};
use objc2_uniform_type_identifiers::{UTType, UTTypeJSON};

use super::after_capture::pattern_row;
use super::{LiveForm, Page, controller, lens, note, release_later};
use crate::core::prefs::Preferences;
use crate::error::AppError;
use crate::platform::{self, CGPoint, CGRect, CGSize};
use crate::ui::kit::controls::{
    ButtonSpec, ButtonStyle, Font, HAlign, Ink, Insets, button, divider, fill, hstack, padded, spacer, vstack,
};
use crate::ui::kit::form::{Row, Section};
use crate::ui::kit::{Action, Binding};
use crate::upload::custom::CustomUploader;
use crate::upload::destinations::{Destinations, UploadDestination};
use crate::upload::types::UploadKind;

const SHEET_SIZE: CGSize = CGSize::new(460.0, 540.0);

pub(super) fn page(mtm: MainThreadMarker) -> Page {
    let page = Rc::new(UploadPage::default());
    let sources = [&Preferences::shared().changed, &Destinations::shared().changed];
    let form = LiveForm::new(mtm, &sources, |_| {
        vec![
            destinations_section(&page),
            // A picker is only worth a row when there is something to decide.
            Section::dynamic(
                "Where uploads go",
                || kinds_with_choice().map(|kind| kind.raw().to_owned()).collect(),
                |_| kinds_with_choice().map(destination_picker).collect(),
            ),
            Section::new(
                "After upload",
                vec![
                    Row::toggle("Copy the link", pref!(copy_link_after_upload)),
                    Row::toggle("Open the link", pref!(open_link_after_upload)),
                    Row::toggle("Show a QR code", pref!(show_qr_after_upload)),
                    Row::toggle("Shorten the link", pref!(shorten_link_after_upload))
                        .visible(|| Destinations::shared().destination_for(UploadKind::UrlShortener).is_some()),
                    pattern_row(mtm, "Name on the server", "Same as the file", pref!(upload_name_pattern), false),
                ],
            )
            .visible(|| !is_empty()),
        ]
    });

    let weak = Rc::downgrade(&page);
    let view = DropView::new(mtm, &form.form.view(), move |files| {
        if let Some(page) = weak.upgrade() {
            page.import_uploaders(&files);
        }
    });
    let view = view.into_super();
    let _ = page.view.set(view.clone());
    let _ = page.form.set(form);
    Page { view, state: Box::new(page) }
}

/// True when there is no destination yet.
fn is_empty() -> bool {
    let destinations = Destinations::shared();
    destinations.custom().is_empty() && !destinations.s3().is_configured()
}

/// The kinds of upload with something to decide: more than one destination can take it, or one can and it isn't chosen.
fn kinds_with_choice() -> impl Iterator<Item = UploadKind> {
    let destinations = Destinations::shared();
    UploadKind::ALL.into_iter().filter(move |kind| match destinations.options(*kind)[..] {
        [] => false,
        [only] => destinations.selection().get(*kind) != Some(only),
        _ => true,
    })
}

fn destination_picker(kind: UploadKind) -> Row {
    let options = move || {
        let destinations = Destinations::shared();
        let mut options = vec![(None, "None".to_owned())];
        options
            .extend(destinations.options(kind).into_iter().map(|option| (Some(option), destinations.name_of(option))));
        options
    };
    let selection = Binding::new(
        // A choice that is gone (its bucket or uploader was removed) reads as none.
        move || {
            let destinations = Destinations::shared();
            destinations.selection().get(kind).filter(|chosen| destinations.options(kind).contains(chosen))
        },
        move |chosen| Destinations::shared().select(kind, chosen),
    );
    Row::popup(kind.title(), options, selection)
}

/// The host of `address`, or all of it when it has none.
fn host(address: &str) -> String {
    NSURLComponents::componentsWithString(&NSString::from_str(address))
        .and_then(|components| components.host())
        .map_or_else(|| address.to_owned(), |host| host.to_string())
}

/// "example.com · Images, Text"
fn summary(uploader: &CustomUploader) -> String {
    let host = host(&uploader.request_url);
    let takes = uploader.kinds();
    let kinds: Vec<&str> =
        UploadKind::ALL.into_iter().filter(|kind| takes.contains(kind)).map(UploadKind::title).collect();
    if kinds.is_empty() { host } else { format!("{host} · {}", kinds.join(", ")) }
}

/// The name and address of the bucket, when there is one.
fn bucket() -> Option<(String, String)> {
    let destinations = Destinations::shared();
    let config = destinations.s3();
    config.is_configured().then(|| (destinations.name_of(UploadDestination::S3 {}), host(&config.endpoint)))
}

fn destinations_section(page: &Rc<UploadPage>) -> Section {
    let (for_keys, for_rows) = (Rc::downgrade(page), Rc::downgrade(page));
    Section::dynamic(
        "Destinations",
        // Everything the rows show.
        move || {
            let custom = Destinations::shared().custom();
            let mut keys: Vec<String> = custom
                .iter()
                .map(|entry| format!("{}\n{}\n{}", entry.id, entry.uploader.display_name(), summary(&entry.uploader)))
                .collect();
            keys.extend(bucket().map(|(name, host)| format!("bucket\n{name}\n{host}")));
            let error = for_keys.upgrade().and_then(|page| page.import_error.borrow().clone());
            keys.extend(error.map(|error| format!("error\n{error}")));
            keys
        },
        move |mtm| for_rows.upgrade().map(|page| page.destination_rows(mtm)).unwrap_or_default(),
    )
}

#[derive(Default)]
struct UploadPage {
    form: OnceCell<LiveForm>,
    view: OnceCell<Retained<NSView>>,
    import_error: RefCell<Option<String>>,
    /// The bucket sheet while it is open.
    sheet: RefCell<Option<BucketSheet>>,
}

impl UploadPage {
    fn destination_rows(self: &Rc<Self>, mtm: MainThreadMarker) -> Vec<Row> {
        let custom = Destinations::shared().custom();
        let bucket = bucket();
        let has_bucket = bucket.is_some();
        let mut rows = Vec::with_capacity(custom.len() + 3);
        if custom.is_empty() && !has_bucket {
            let text = "Nothing is uploaded until you add a destination: a ShareX custom uploader (.sxcu file) or an \
                        S3-compatible bucket.";
            rows.push(Row::custom(&note(mtm, text, Font::BODY, Ink::Secondary)));
        }
        for entry in custom.iter() {
            let id = entry.id;
            let remove = move || Destinations::shared().remove(id);
            let remove = ButtonSpec::icon("trash", "Remove this uploader", ButtonStyle::Borderless, Rc::new(remove));
            let summary = summary(&entry.uploader);
            rows.push(
                Row::info(&entry.uploader.display_name(), &button(mtm, remove))
                    .wrapping_title()
                    .subtitle(move || Some(summary.clone())),
            );
        }
        if let Some((name, host)) = bucket {
            let edit = ButtonSpec::text("Edit…", ButtonStyle::Standard, self.action(UploadPage::edit_bucket));
            rows.push(Row::info(&name, &button(mtm, edit)).wrapping_title().subtitle(move || Some(host.clone())));
        }

        let import = self.action(UploadPage::choose_uploaders);
        let import = button(mtm, ButtonSpec::text("Import ShareX Uploader…", ButtonStyle::Standard, import));
        rows.push(if has_bucket {
            Row::custom(&import)
        } else {
            let add = self.action(UploadPage::edit_bucket);
            let add = button(mtm, ButtonSpec::text("Add S3 Bucket…", ButtonStyle::Standard, add));
            Row::custom(&hstack(mtm, 8.0, &[&import, &add]))
        });
        let error = self.import_error.borrow().clone();
        if let Some(error) = error {
            rows.push(Row::custom(&note(mtm, &error, Font::CALLOUT, Ink::Red)));
        }
        rows
    }

    fn action(self: &Rc<Self>, run: fn(&Rc<Self>)) -> Action {
        let page = Rc::downgrade(self);
        Rc::new(move || {
            if let Some(page) = page.upgrade() {
                run(&page);
            }
        })
    }

    fn choose_uploaders(self: &Rc<Self>) {
        let panel = NSOpenPanel::openPanel(platform::mtm());
        panel.setAllowsMultipleSelection(true);
        // SAFETY: the constant is valid for the life of the process.
        let json = unsafe { UTTypeJSON };
        let sxcu = UTType::typeWithFilenameExtension(ns_string!("sxcu"));
        let types: Vec<&UTType> = sxcu.as_deref().into_iter().chain([json]).collect();
        panel.setAllowedContentTypes(&NSArray::from_slice(&types));
        panel.setMessage(Some(ns_string!("Choose ShareX custom uploader files (.sxcu)")));
        if panel.runModal() == NSModalResponseOK {
            self.import_uploaders(&panel.URLs().to_vec());
        }
    }

    fn import_uploaders(&self, files: &[Retained<NSURL>]) {
        let mut problem = None;
        for file in files {
            match read_uploader(file) {
                Ok(uploader) => {
                    Destinations::shared().add(uploader);
                }
                Err(error) => {
                    let name = file.lastPathComponent().map(|name| name.to_string()).unwrap_or_default();
                    problem = Some(format!("{name}: {error}"));
                }
            }
        }
        self.import_error.replace(problem);
        if let Some(form) = self.form.get() {
            form.form.refresh();
        }
    }

    fn edit_bucket(self: &Rc<Self>) {
        let Some(parent) = self.view.get().and_then(|view| view.window()) else { return };
        let sheet = BucketSheet::new(platform::mtm());
        let window = sheet.window.clone();
        self.sheet.replace(Some(sheet));
        let page = Rc::downgrade(self);
        let ended = RcBlock::new(move |_: NSModalResponse| {
            if let Some(page) = page.upgrade() {
                release_later(page.sheet.take());
            }
        });
        parent.beginSheet_completionHandler(&window, Some(&ended));
    }
}

fn read_uploader(file: &NSURL) -> Result<CustomUploader, AppError> {
    let data = NSData::dataWithContentsOfURL_options_error(file, NSDataReadingOptions::empty())?;
    Ok(CustomUploader::from_sxcu(&data.to_vec())?)
}

define_class!(
    /// A sheet that Escape closes.
    // SAFETY: NSWindow has no subclassing requirements beyond those met here; SheetWindow does not implement Drop.
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    struct SheetWindow;

    impl SheetWindow {
        #[unsafe(method(cancelOperation:))]
        fn cancel_operation(&self, _sender: Option<&AnyObject>) {
            self.end();
        }
    }
);

impl SheetWindow {
    fn new(mtm: MainThreadMarker, size: CGSize) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: this is NSWindow's designated initializer, with arguments of the declared types. The owner holds the
        // window in a `Retained`, so closing must not release it.
        unsafe {
            let this: Retained<Self> = msg_send![
                super(this),
                initWithContentRect: CGRect::new(CGPoint::ZERO, size),
                styleMask: NSWindowStyleMask::Titled,
                backing: NSBackingStoreType::Buffered,
                defer: false
            ];
            this.setReleasedWhenClosed(false);
            this
        }
    }

    fn end(&self) {
        if let Some(parent) = self.sheetParent() {
            parent.endSheet(self);
        }
    }
}

/// Sheet with the S3 bucket: where it is, the keys, and how its links look.
struct BucketSheet {
    window: Retained<SheetWindow>,
    _form: LiveForm,
}

impl BucketSheet {
    fn new(mtm: MainThreadMarker) -> Self {
        let window = SheetWindow::new(mtm, SHEET_SIZE);
        let form = LiveForm::new(mtm, &[&Destinations::shared().changed], |_| bucket_sections(mtm));

        let dismiss = {
            let window = ObjcWeak::from_retained(&window);
            move || {
                if let Some(window) = window.load() {
                    window.end();
                }
            }
        };
        let remove = {
            let dismiss = dismiss.clone();
            move || {
                Destinations::shared().remove_s3();
                dismiss();
            }
        };
        let remove = button(mtm, ButtonSpec::text("Remove Bucket", ButtonStyle::Standard, Rc::new(remove)));
        remove.setHasDestructiveAction(true);
        let done = ButtonSpec { key: "\r", ..ButtonSpec::text("Done", ButtonStyle::Standard, Rc::new(dismiss)) };
        let done = button(mtm, done);

        let form_view = form.form.view();
        let buttons = padded(mtm, &hstack(mtm, 8.0, &[&remove, &spacer(mtm), &done]), Insets::all(16.0));
        let column = vstack(mtm, 0.0, HAlign::Leading, &[&form_view, &divider(mtm, false), &buttons]);
        form_view.widthAnchor().constraintEqualToAnchor(&column.widthAnchor()).setActive(true);
        window.setContentViewController(Some(&controller(mtm, &column, SHEET_SIZE)));
        BucketSheet { window, _form: form }
    }
}

fn bucket_sections(mtm: MainThreadMarker) -> Vec<Section> {
    let bucket = Binding::new(|| Destinations::shared().s3(), |config| Destinations::shared().set_s3(config));
    // The secret as typed; the keychain is only read when the sheet opens.
    let typed = Rc::new(RefCell::new(Destinations::shared().s3_secret()));
    let secret = {
        let shown = typed.clone();
        Binding::new(
            move || shown.borrow().clone(),
            move |secret: String| {
                Destinations::shared().set_s3_secret(&secret);
                typed.replace(secret);
            },
        )
    };
    vec![
        Section::new(
            "S3-compatible bucket",
            vec![
                Row::text(
                    "Endpoint",
                    "https://s3.eu-central-1.amazonaws.com",
                    lens(&bucket, |config| &mut config.endpoint),
                )
                .no_autocorrection(),
                Row::text("Region", "us-east-1 (auto for R2)", lens(&bucket, |config| &mut config.region))
                    .no_autocorrection(),
                Row::text("Bucket", "", lens(&bucket, |config| &mut config.bucket)).no_autocorrection(),
            ],
        ),
        Section::new(
            "",
            vec![
                Row::text("Access key ID", "", lens(&bucket, |config| &mut config.access_key_id)).no_autocorrection(),
                Row::secure_text("Secret access key", secret),
            ],
        )
        .footer("The secret key is kept in your keychain."),
        Section::new(
            "Links",
            vec![
                pattern_row(mtm, "Folder", "None", lens(&bucket, |config| &mut config.key_prefix), true),
                Row::text(
                    "Public address",
                    "https://cdn.example.com",
                    lens(&bucket, |config| &mut config.public_base_url),
                )
                .no_autocorrection(),
                Row::toggle("Path-style addresses", lens(&bucket, |config| &mut config.use_path_style))
                    .subtitle(|| Some("endpoint/bucket/file instead of bucket.endpoint/file".to_owned())),
                Row::toggle("Make uploads public", lens(&bucket, |config| &mut config.public_read_acl))
                    .help("Sends the public-read ACL with every upload"),
            ],
        ),
    ]
}

struct DropViewIvars {
    dropped: Box<dyn Fn(Vec<Retained<NSURL>>)>,
}

define_class!(
    /// Takes files, and links to files, that are dropped anywhere on its content.
    // SAFETY: NSView has no subclassing requirements beyond those met here; DropView does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DropViewIvars]
    struct DropView;

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for DropView {}

    // SAFETY: the methods have the signatures the protocol declares.
    unsafe impl NSDraggingDestination for DropView {
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            if urls_on(&sender.draggingPasteboard()).is_empty() { NSDragOperation::None } else { NSDragOperation::Copy }
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag_operation(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            let files = urls_on(&sender.draggingPasteboard());
            let accepts = !files.is_empty();
            if accepts {
                (self.ivars().dropped)(files);
            }
            accepts
        }
    }
);

impl DropView {
    fn new(
        mtm: MainThreadMarker,
        content: &NSView,
        dropped: impl Fn(Vec<Retained<NSURL>>) + 'static,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DropViewIvars { dropped: Box::new(dropped) });
        // SAFETY: `init` is NSView's initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        fill(&this, content, Insets::default());
        // SAFETY: the constants are valid for the life of the process.
        let types = unsafe { [NSPasteboardTypeFileURL, NSPasteboardTypeURL] };
        this.registerForDraggedTypes(&NSArray::from_slice(&types));
        this
    }
}

fn urls_on(pasteboard: &NSPasteboard) -> Vec<Retained<NSURL>> {
    // SAFETY: NSURL can be read from a pasteboard, and there are no options.
    let objects = unsafe { pasteboard.readObjectsForClasses_options(&NSArray::from_slice(&[NSURL::class()]), None) };
    let Some(objects) = objects else { return Vec::new() };
    objects.iter().filter_map(|object| object.downcast::<NSURL>().ok()).collect()
}
