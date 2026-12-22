//! The user's upload destinations, and which one each kind of upload uses.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::custom::CustomUploader;
use super::s3::S3Config;
use super::types::{Progress, UploadInput, UploadKind, UploadResult};
use crate::core::context::CaptureContext;
use crate::core::{keychain, name_pattern, uuid_upper};
use crate::error::{AppError, UploadError};
use crate::platform::observe::Observers;
use crate::platform::{CGSize, files, log};

const S3_SECRET_ACCOUNT: &str = "s3-secret-access-key";

/// Where an upload goes: the S3-compatible bucket, or one of the imported custom uploaders.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UploadDestination {
    S3 {},
    Custom {
        #[serde(with = "uuid_upper")]
        _0: Uuid,
    },
}

/// An imported ShareX custom uploader (`.sxcu`).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct CustomDestination {
    #[serde(with = "uuid_upper")]
    pub id: Uuid,
    pub uploader: CustomUploader,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<UploadDestination>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<UploadDestination>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<UploadDestination>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url_shortener: Option<UploadDestination>,
}

impl Selection {
    pub fn get(&self, kind: UploadKind) -> Option<UploadDestination> {
        match kind {
            UploadKind::Image => self.image,
            UploadKind::Text => self.text,
            UploadKind::File => self.file,
            UploadKind::UrlShortener => self.url_shortener,
        }
    }

    pub fn set(&mut self, kind: UploadKind, destination: Option<UploadDestination>) {
        match kind {
            UploadKind::Image => self.image = destination,
            UploadKind::Text => self.text = destination,
            UploadKind::File => self.file = destination,
            UploadKind::UrlShortener => self.url_shortener = destination,
        }
    }

    fn fill_unset(&mut self, destination: UploadDestination, kinds: impl IntoIterator<Item = UploadKind>) {
        for kind in kinds {
            if self.get(kind).is_none() {
                self.set(kind, Some(destination));
            }
        }
    }

    fn forget(&mut self, destination: UploadDestination) {
        for kind in UploadKind::ALL {
            if self.get(kind) == Some(destination) {
                self.set(kind, None);
            }
        }
    }
}

/// What uploads.json holds. Custom uploaders carry their tokens, as the .sxcu files do; the S3 secret is kept in the
/// keychain instead.
#[derive(Serialize, Deserialize)]
struct Stored<'a> {
    custom: Cow<'a, [CustomDestination]>,
    s3: Cow<'a, S3Config>,
    selection: Selection,
}

fn no_bucket() -> S3Config {
    S3Config {
        endpoint: String::new(),
        region: "us-east-1".to_owned(),
        bucket: String::new(),
        access_key_id: String::new(),
        key_prefix: String::new(),
        public_base_url: String::new(),
        use_path_style: true,
        public_read_acl: false,
    }
}

/// An uploader that does not say what it is for can be picked for anything, as in ShareX.
fn takes(uploader: &CustomUploader, kind: UploadKind) -> bool {
    let kinds = uploader.kinds();
    kinds.is_empty() || kinds.contains(&kind)
}

pub struct Destinations {
    pub changed: Observers,
    custom: RefCell<Rc<Vec<CustomDestination>>>,
    s3: RefCell<S3Config>,
    selection: Cell<Selection>,
    store: PathBuf,
}

impl Destinations {
    pub fn shared() -> Rc<Destinations> {
        thread_local! {
            static SHARED: Rc<Destinations> = Rc::new(Destinations::load(files::app_support().join("uploads.json")));
        }
        SHARED.with(Rc::clone)
    }

    /// Reads `store`; a missing or unreadable file gives no destinations.
    fn load(store: PathBuf) -> Self {
        let stored = std::fs::read(&store).ok().and_then(|data| serde_json::from_slice::<Stored>(&data).ok());
        let (custom, s3, selection) = match stored {
            Some(stored) => (stored.custom.into_owned(), stored.s3.into_owned(), stored.selection),
            None => (Vec::new(), no_bucket(), Selection::default()),
        };
        Destinations {
            changed: Observers::default(),
            custom: RefCell::new(Rc::new(custom)),
            s3: RefCell::new(s3),
            selection: Cell::new(selection),
            store,
        }
    }

    pub fn custom(&self) -> Rc<Vec<CustomDestination>> {
        self.custom.borrow().clone()
    }

    pub fn s3(&self) -> S3Config {
        self.s3.borrow().clone()
    }

    /// A bucket that just became usable takes over every kind of upload that has no destination yet.
    pub fn set_s3(&self, config: S3Config) {
        if *self.s3.borrow() == config {
            return;
        }
        let configured = config.is_configured();
        let previous = self.s3.replace(config);
        if configured && !previous.is_configured() {
            let mut selection = self.selection.get();
            selection.fill_unset(UploadDestination::S3 {}, [UploadKind::Image, UploadKind::Text, UploadKind::File]);
            self.selection.set(selection);
        }
        self.commit();
    }

    pub fn selection(&self) -> Selection {
        self.selection.get()
    }

    pub fn select(&self, kind: UploadKind, destination: Option<UploadDestination>) {
        let mut selection = self.selection.get();
        if selection.get(kind) == destination {
            return;
        }
        selection.set(kind, destination);
        self.selection.set(selection);
        self.commit();
    }

    /// The S3 secret access key, read from the keychain on demand.
    pub fn s3_secret(&self) -> String {
        keychain::get(S3_SECRET_ACCOUNT).unwrap_or_default()
    }

    pub fn set_s3_secret(&self, secret: &str) {
        keychain::set(S3_SECRET_ACCOUNT, secret);
    }

    /// Adds an uploader, or updates the one with the same name and request URL. It becomes the destination for the
    /// kinds it is meant for that have none yet.
    pub fn add(&self, uploader: CustomUploader) -> Uuid {
        let kinds = uploader.kinds();
        let mut shared = self.custom.borrow_mut();
        let custom = Rc::make_mut(&mut shared);
        let existing = custom
            .iter_mut()
            .find(|entry| entry.uploader.name == uploader.name && entry.uploader.request_url == uploader.request_url);
        let id = match existing {
            Some(entry) => {
                entry.uploader = uploader;
                entry.id
            }
            None => {
                let id = Uuid::new_v4();
                custom.push(CustomDestination { id, uploader });
                id
            }
        };
        drop(shared);
        let mut selection = self.selection.get();
        selection.fill_unset(UploadDestination::Custom { _0: id }, kinds);
        self.selection.set(selection);
        self.commit();
        id
    }

    pub fn remove(&self, id: Uuid) {
        Rc::make_mut(&mut self.custom.borrow_mut()).retain(|entry| entry.id != id);
        let mut selection = self.selection.get();
        selection.forget(UploadDestination::Custom { _0: id });
        self.selection.set(selection);
        self.commit();
    }

    /// Forgets the bucket, its secret key, and every choice that pointed at it.
    pub fn remove_s3(&self) {
        self.set_s3_secret("");
        let mut selection = self.selection.get();
        selection.forget(UploadDestination::S3 {});
        let previous_selection = self.selection.replace(selection);
        let empty = no_bucket();
        let bucket_changed = *self.s3.borrow() != empty;
        if bucket_changed {
            *self.s3.borrow_mut() = empty;
        }
        if bucket_changed || previous_selection != selection {
            self.commit();
        }
    }

    /// The destinations that can take `kind`, for the pickers.
    pub fn options(&self, kind: UploadKind) -> Vec<UploadDestination> {
        let bucket = self.bucket_takes(kind).then_some(UploadDestination::S3 {});
        let custom = self.custom();
        let uploaders = custom.iter().filter(|entry| takes(&entry.uploader, kind));
        bucket.into_iter().chain(uploaders.map(|entry| UploadDestination::Custom { _0: entry.id })).collect()
    }

    pub fn name_of(&self, destination: UploadDestination) -> String {
        match destination {
            UploadDestination::S3 {} => format!("S3 bucket {}", self.s3.borrow().bucket),
            UploadDestination::Custom { _0: id } => self
                .custom()
                .iter()
                .find(|entry| entry.id == id)
                .map_or_else(|| "Removed uploader".to_owned(), |entry| entry.uploader.display_name()),
        }
    }

    /// Where `kind` uploads go. Images and text fall back to the destination for files.
    pub fn destination_for(&self, kind: UploadKind) -> Option<UploadDestination> {
        let chosen = self.selection.get().get(kind).filter(|destination| self.is_option(*destination, kind));
        match kind {
            UploadKind::Image | UploadKind::Text => chosen.or_else(|| self.destination_for(UploadKind::File)),
            UploadKind::File | UploadKind::UrlShortener => chosen,
        }
    }

    /// True when captures can be uploaded somewhere.
    pub fn can_upload(&self) -> bool {
        // Images fall back to the destination for files, so this covers both.
        self.destination_for(UploadKind::Image).is_some()
    }

    pub async fn upload(
        &self,
        input: &UploadInput,
        destination: UploadDestination,
        progress: Option<Progress>,
    ) -> Result<UploadResult, AppError> {
        match destination {
            UploadDestination::S3 {} => {
                let mut config = self.s3();
                // The folder may use name codes, e.g. "shots/%y/%mo".
                let values = name_pattern::Values::now(CaptureContext::default(), CGSize::ZERO, 1);
                config.key_prefix = name_pattern::folders(&config.key_prefix, &values).join("/");
                config.upload(input, &self.s3_secret(), progress).await
            }
            UploadDestination::Custom { _0: id } => {
                let custom = self.custom();
                let Some(entry) = custom.iter().find(|entry| entry.id == id) else {
                    return Err(UploadError::Configuration("That uploader was removed.".to_owned()).into());
                };
                entry.uploader.upload(input, progress).await
            }
        }
    }

    fn bucket_takes(&self, kind: UploadKind) -> bool {
        kind != UploadKind::UrlShortener && self.s3.borrow().is_configured()
    }

    /// Whether `options(kind)` contains `destination`.
    fn is_option(&self, destination: UploadDestination, kind: UploadKind) -> bool {
        match destination {
            UploadDestination::S3 {} => self.bucket_takes(kind),
            UploadDestination::Custom { _0: id } => {
                self.custom().iter().any(|entry| entry.id == id && takes(&entry.uploader, kind))
            }
        }
    }

    /// Saves the current state and tells the observers.
    fn commit(&self) {
        let custom = self.custom();
        let s3 = self.s3();
        let stored = Stored {
            custom: Cow::Borrowed(custom.as_slice()),
            s3: Cow::Borrowed(&s3),
            selection: self.selection.get(),
        };
        let saved = serde_json::to_vec(&stored)
            .map_err(|error| error.to_string())
            .and_then(|data| files::write_atomic(&self.store, &data).map_err(|error| error.to_string()));
        if let Err(error) = saved {
            log(&format!("couldn't save upload destinations: {error}"));
        }
        self.changed.notify();
    }
}
