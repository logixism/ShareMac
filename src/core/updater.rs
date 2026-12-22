//! Auto-updates from GitHub releases with Sparkle, which is loaded from the app bundle at run time.
//!
//! The feed (`SUFeedURL` in Info.plist) is the `appcast.xml` that `.github/workflows/release.yml` attaches to every
//! release; updates are verified against `SUPublicEDKey`.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::ptr;
use std::rc::Rc;

use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, NSObject};
use objc2::{AnyThread, define_class, msg_send};
use objc2_foundation::{
    NSBundle, NSDictionary, NSKeyValueChangeKey, NSKeyValueObservingOptions, NSObjectNSKeyValueObserverRegistration,
    NSString, ns_string,
};

use crate::platform::observe::Observers;
use crate::platform::{activate_app, log, task};

pub struct Updater {
    pub changed: Observers,
    /// `None` outside an app bundle: Sparkle updates a bundle in place, and a bare binary has nothing to update.
    sparkle: Option<Sparkle>,
}

struct Sparkle {
    /// An `SPUStandardUpdaterController`.
    controller: Retained<NSObject>,
    /// Its `SPUUpdater`.
    updater: Retained<NSObject>,
    /// Sparkle and key-value observing hold it weakly.
    _bridge: Retained<Bridge>,
}

impl Updater {
    pub fn shared() -> Rc<Updater> {
        thread_local! {
            // Never destroyed, so that Sparkle is not torn down while the process exits.
            static SHARED: ManuallyDrop<Rc<Updater>> = ManuallyDrop::new(Rc::new(Updater {
                changed: Observers::default(),
                sparkle: Sparkle::load(),
            }));
        }
        SHARED.with(|shared| Rc::clone(shared))
    }

    /// The app's version, "?" outside a bundle.
    pub fn version() -> String {
        NSBundle::mainBundle()
            .objectForInfoDictionaryKey(ns_string!("CFBundleShortVersionString"))
            .and_then(|version| version.downcast::<NSString>().ok())
            .map_or_else(|| "?".to_owned(), |version| version.to_string())
    }

    pub fn start(&self) {
        if let Some(sparkle) = &self.sparkle {
            // SAFETY: `startUpdater` takes no arguments and returns nothing.
            unsafe { msg_send![&*sparkle.controller, startUpdater] }
        }
    }

    pub fn can_check(&self) -> bool {
        self.sparkle.as_ref().is_some_and(|sparkle| {
            // SAFETY: a BOOL property of SPUUpdater.
            unsafe { msg_send![&*sparkle.updater, canCheckForUpdates] }
        })
    }

    pub fn check(&self) {
        if let Some(sparkle) = &self.sparkle {
            // SAFETY: an action method, whose sender is optional.
            unsafe { msg_send![&*sparkle.controller, checkForUpdates: None::<&AnyObject>] }
        }
    }

    pub fn automatically_checks(&self) -> bool {
        self.sparkle.as_ref().is_some_and(|sparkle| {
            // SAFETY: a BOOL property of SPUUpdater.
            unsafe { msg_send![&*sparkle.updater, automaticallyChecksForUpdates] }
        })
    }

    pub fn set_automatically_checks(&self, value: bool) {
        if let Some(sparkle) = &self.sparkle {
            // SAFETY: a BOOL property of SPUUpdater.
            let _: () = unsafe { msg_send![&*sparkle.updater, setAutomaticallyChecksForUpdates: value] };
            self.changed.notify();
        }
    }

    pub fn automatically_installs(&self) -> bool {
        self.sparkle.as_ref().is_some_and(|sparkle| {
            // SAFETY: a BOOL property of SPUUpdater.
            unsafe { msg_send![&*sparkle.updater, automaticallyDownloadsUpdates] }
        })
    }

    pub fn set_automatically_installs(&self, value: bool) {
        if let Some(sparkle) = &self.sparkle {
            // SAFETY: a BOOL property of SPUUpdater.
            let _: () = unsafe { msg_send![&*sparkle.updater, setAutomaticallyDownloadsUpdates: value] };
            self.changed.notify();
        }
    }
}

impl Sparkle {
    fn load() -> Option<Self> {
        let app = NSBundle::mainBundle().bundlePath().to_string();
        if !app.ends_with(".app") {
            return None;
        }
        let path = NSString::from_str(&format!("{app}/Contents/Frameworks/Sparkle.framework"));
        let framework = NSBundle::bundleWithPath(&path)?;
        // SAFETY: the framework is part of the signed app, and loading it has no other requirements.
        if let Err(error) = unsafe { framework.loadAndReturnError() } {
            log(&format!("couldn't load Sparkle: {}", error.localizedDescription()));
            return None;
        }
        let class = AnyClass::get(c"SPUStandardUpdaterController")?;

        let bridge = Bridge::new();
        // SAFETY: every class can be allocated, and this one descends from NSObject.
        let controller: Allocated<NSObject> = unsafe { msg_send![class, alloc] };
        // SAFETY: the designated initializer; both delegates are optional, and the bridge has the methods that Sparkle
        // calls on a user driver delegate.
        let controller: Retained<NSObject> = unsafe {
            msg_send![
                controller,
                initWithStartingUpdater: false,
                updaterDelegate: None::<&AnyObject>,
                userDriverDelegate: &*bridge
            ]
        };
        // SAFETY: an object property that is never nil.
        let updater: Retained<NSObject> = unsafe { msg_send![&*controller, updater] };
        // SAFETY: the bridge implements the observer method and lives as long as the updater; there is no context.
        unsafe {
            updater.addObserver_forKeyPath_options_context(
                &bridge,
                ns_string!("canCheckForUpdates"),
                NSKeyValueObservingOptions::New,
                ptr::null_mut(),
            );
        }
        Some(Sparkle { controller, updater, _bridge: bridge })
    }
}

define_class!(
    /// The user driver delegate of Sparkle and the observer of its updater. The protocol is not adopted formally,
    /// because it only exists once Sparkle is loaded.
    // SAFETY: NSObject has no subclassing requirements; Bridge does not implement Drop.
    #[unsafe(super(NSObject))]
    struct Bridge;

    impl Bridge {
        #[unsafe(method(supportsGentleScheduledUpdateReminders))]
        fn supports_gentle_scheduled_update_reminders(&self) -> bool {
            true
        }

        // ShareMac is a menu bar app and is rarely active, so an update alert from a scheduled check would open behind
        // other apps' windows. Activate the app first so the alert is seen.
        #[unsafe(method(standardUserDriverWillHandleShowingUpdate:forUpdate:state:))]
        fn will_handle_showing_update(&self, handles: bool, _update: &AnyObject, state: &AnyObject) {
            // SAFETY: a BOOL property of SPUUserUpdateState.
            let user_initiated: bool = unsafe { msg_send![state, userInitiated] };
            if handles && !user_initiated {
                activate_app();
            }
        }

        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe_value(
            &self,
            _key_path: Option<&NSString>,
            _object: Option<&AnyObject>,
            _change: Option<&NSDictionary<NSKeyValueChangeKey, AnyObject>>,
            _context: *mut c_void,
        ) {
            // The change can arrive while the shared updater is still being made.
            task::on_main(|| Updater::shared().changed.notify());
        }
    }
);

impl Bridge {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(());
        // SAFETY: NSObject's `init` takes no arguments and returns the object.
        unsafe { msg_send![super(this), init] }
    }
}
