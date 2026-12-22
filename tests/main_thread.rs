//! Checks that need the real main thread and its run loop, which the standard test harness does not give a test.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::{NSData, NSDate, NSDictionary, NSRunLoop, NSString, NSUserDefaults};
use uuid::Uuid;

use sharemac::core::capture_script;
use sharemac::core::capture_tasks::{CaptureTasks, ClipboardContent, Workflow};
use sharemac::core::context::CaptureContext;
use sharemac::core::history::{History, HistoryKind};
use sharemac::core::prefs::Preferences;
use sharemac::core::shortcut::HotkeyAction;
use sharemac::platform::observe::Observers;
use sharemac::platform::task::{self, Priority, Task};
use sharemac::platform::{CGSize, mtm};
use sharemac::ui::{history_window, settings};
use sharemac::upload::types::UploadResult;

/// Runs the main run loop until `done`, or fails after five seconds.
#[track_caller]
fn pump_until(done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "timed out");
        pump(5);
    }
}

fn pump(milliseconds: u64) {
    let until = NSDate::dateWithTimeIntervalSinceNow(milliseconds as f64 / 1000.0);
    NSRunLoop::currentRunLoop().runUntilDate(&until);
}

/// Sets its flag when dropped.
struct DropFlag(Rc<Cell<bool>>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.set(true);
    }
}

fn cancel_while_waiting() {
    let (dropped, finished) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
    let (guard, finished2) = (DropFlag(dropped.clone()), finished.clone());
    let task = task::spawn(async move {
        let _guard = guard;
        task::sleep(Duration::from_millis(50)).await;
        finished2.set(true);
    });
    pump(10);
    assert!(!dropped.get());
    task.cancel();
    assert!(dropped.get(), "cancelling drops the future right away");
    pump(80);
    assert!(!finished.get());
    task.cancel();
}

fn cancel_from_inside() {
    let handle: Rc<RefCell<Option<Task>>> = Rc::default();
    let (dropped, finished) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
    let (guard, finished2, handle2) = (DropFlag(dropped.clone()), finished.clone(), handle.clone());
    let task = task::spawn(async move {
        let _guard = guard;
        let own = handle2.borrow().clone();
        own.unwrap().cancel();
        task::sleep(Duration::from_millis(1)).await;
        finished2.set(true);
    });
    *handle.borrow_mut() = Some(task);
    pump(50);
    assert!(dropped.get() && !finished.get());
}

fn results_from_other_threads() {
    let seen: Rc<RefCell<Vec<Option<i32>>>> = Rc::default();
    let seen2 = seen.clone();
    let (sender, receiver) = task::oneshot();
    let (abandoned, nothing) = task::oneshot::<i32>();
    task::spawn(async move {
        let first = receiver.await;
        let second = nothing.await;
        let third = task::background(Priority::Utility, || 3).await;
        seen2.borrow_mut().extend([first, second, Some(third)]);
    });
    std::thread::spawn(move || {
        let clone = sender.clone();
        clone.send(1);
        sender.send(2);
        drop(abandoned);
    });
    pump_until(|| seen.borrow().len() == 3);
    assert_eq!(*seen.borrow(), [Some(1), None, Some(3)]);
}

fn notifications_are_combined() {
    let observers = Observers::default();
    let (calls, other) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let (calls2, other2) = (calls.clone(), other.clone());
    let _subscription = observers.subscribe(move || calls2.set(calls2.get() + 1));
    let unsubscribed = observers.subscribe(move || other2.set(other2.get() + 1));
    for _ in 0..3 {
        observers.notify();
    }
    assert_eq!(calls.get(), 0, "observers hear on the next turn");
    drop(unsubscribed);
    pump(20);
    assert_eq!((calls.get(), other.get()), (1, 0));
    observers.notify();
    pump(20);
    assert_eq!(calls.get(), 2);
}

/// A defaults suite of its own.
struct Suite {
    defaults: Retained<NSUserDefaults>,
}

impl Suite {
    fn new() -> Self {
        // A path as the name keeps the file out of the user's preferences.
        let path = Path::new(&std::env::var_os("CFFIXED_USER_HOME").unwrap()).join(Uuid::new_v4().to_string());
        let name = NSString::from_str(path.to_str().unwrap());
        Suite { defaults: NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&name)).unwrap() }
    }

    fn set_data(&self, key: &str, json: &str) {
        // SAFETY: NSData is a property list type.
        unsafe { self.defaults.setObject_forKey(Some(&NSData::with_bytes(json.as_bytes())), &NSString::from_str(key)) };
    }

    fn data(&self, key: &str) -> Option<Vec<u8>> {
        self.defaults.dataForKey(&NSString::from_str(key)).map(|data| data.to_vec())
    }
}

fn legacy_settings_are_migrated() {
    let suite = Suite::new();
    suite.defaults.setBool_forKey(false, &NSString::from_str("copyToClipboard"));
    suite.defaults.setBool_forKey(true, &NSString::from_str("uploadAfterCapture"));
    let keys = [NSString::from_str("captureRegion"), NSString::from_str("captureWindow")];
    // ⌘4 for the region; an empty blob marks a shortcut the user cleared on purpose.
    let blobs = [NSData::with_bytes(br#"{"keyCode":21,"modifiers":1048576}"#), NSData::with_bytes(b"")];
    let hotkeys = NSDictionary::from_retained_objects(&keys.each_ref().map(|key| &**key), &blobs);
    // SAFETY: a dictionary of strings to data is a property list.
    unsafe { suite.defaults.setObject_forKey(Some(&hotkeys), &NSString::from_str("hotkeys")) };

    let prefs = Preferences::with_defaults(suite.defaults.clone());
    let data = prefs.get();
    let expected = CaptureTasks { clipboard: ClipboardContent::Nothing, upload: true, ..CaptureTasks::default() };
    assert_eq!(data.tasks, expected);
    assert_eq!(data.workflows.len(), HotkeyAction::ALL.len());
    let shortcut = |action| prefs.workflow_for(action).shortcut.map(|shortcut| shortcut.display());
    assert_eq!(shortcut(HotkeyAction::CaptureRegion).as_deref(), Some("⌘4"));
    assert_eq!(shortcut(HotkeyAction::CaptureWindow), None);
    assert_eq!(shortcut(HotkeyAction::CaptureFullscreen).as_deref(), Some("⌥⇧3"), "new actions get their default");
    assert_eq!((data.jpeg_quality, data.recording_fps, data.capture_delay_once), (0.9, 60, true));
    assert_eq!(prefs.name_index(), 1);
}

fn damaged_workflows_are_skipped() {
    let suite = Suite::new();
    suite.set_data(
        "workflows",
        r#"[{"action":"timeTravel"},{"action":"captureRegion","name":"Mine","id":"0F3A1B2C-1111-4222-8333-ABCDEFABCDEF"}]"#,
    );
    let prefs = Preferences::with_defaults(suite.defaults.clone());
    let workflows = &prefs.get().workflows;
    assert_eq!(workflows.len(), HotkeyAction::ALL.len() + 1);
    let mine = workflows.last().unwrap();
    assert_eq!((mine.title().as_str(), mine.is_built_in), ("Mine", false));
}

fn settings_are_saved_and_announced() {
    let suite = Suite::new();
    let prefs = Preferences::with_defaults(suite.defaults.clone());
    let calls = Rc::new(Cell::new(0));
    let calls2 = calls.clone();
    let _subscription = prefs.changed.subscribe(move || calls2.set(calls2.get() + 1));

    prefs.update(|_| {});
    pump(20);
    assert_eq!((calls.get(), suite.data("captureTasks")), (0, None), "nothing changed, nothing written");

    let added = Workflow { name: Some("Upload".into()), ..Workflow::new(HotkeyAction::CaptureRegion) };
    prefs.update(|data| {
        data.tasks.pin = true;
        data.file_name_pattern = "%i".into();
        data.workflows.push(added.clone());
    });
    // The shortcut moves from the built-in workflow to the new one.
    let region = prefs.workflow_for(HotkeyAction::CaptureRegion).shortcut;
    assert!(region.is_some());
    prefs.set_shortcut(region, added.id);
    assert_eq!(prefs.workflow_for(HotkeyAction::CaptureRegion).shortcut, None);
    prefs.set_name_index(8);
    pump(20);
    assert_eq!(calls.get(), 1);
    assert_eq!(suite.data("workflows").map(|json| json[0]), Some(b'['));

    let again = Preferences::with_defaults(suite.defaults.clone());
    assert_eq!(again.get(), prefs.get());
    assert_eq!(again.name_index(), 8);
    again.restore_default_shortcuts();
    assert_eq!(again.workflow_for(HotkeyAction::CaptureRegion).shortcut, region);
    assert_eq!(again.get().workflows.last().unwrap().shortcut, None);
}

fn scripts_can_be_stopped() {
    let file = std::env::temp_dir().join("sharemac script test.png");
    let commands = [
        // Has no effect when the script inherits a mask that blocks the signal.
        ("kill -TERM $$; exit 0", Some("The script failed (exit 15)")),
        ("[[ $1 == */'sharemac script test.png' && $PWD -ef ${1:h} ]]", None),
        ("echo one >&2; echo two >&2; exit 1", Some("The script failed: two")),
        ("exit 3", Some("The script failed (exit 3)")),
    ];
    for (command, expected) in commands {
        let result: Rc<RefCell<Option<Option<String>>>> = Rc::default();
        let (result2, file) = (result.clone(), file.clone());
        task::spawn(async move {
            let problem = capture_script::run(command.into(), file).await;
            result2.replace(Some(problem));
        });
        pump_until(|| result.borrow().is_some());
        assert_eq!(result.borrow().as_ref().unwrap().as_deref(), expected, "{command}");
    }
}

fn history_finds_files_with_accents() {
    let (composed, decomposed) = (Path::new("/tmp/Caf\u{e9}.png"), Path::new("/tmp/Cafe\u{301}.png"));
    let history = History::shared();
    let context = CaptureContext { app_name: "Safari".into(), window_title: "Caf\u{e9}".into() };
    let size = CGSize::new(10.0, 10.0);
    history.add(composed, HistoryKind::Image, size, &context, None);
    assert_eq!(history.context_for(decomposed), context);

    let result = UploadResult { url: "https://x.example/a".into(), thumbnail_url: None, deletion_url: None };
    history.record_upload(&result, Some(decomposed), HistoryKind::Image, size, &context);
    let items = history.items();
    assert_eq!(items.len(), 1, "the link belongs to the capture");
    assert_eq!(items[0].remote_url.as_deref(), Some("https://x.example/a"));
}

fn switcher_follows_open_windows() {
    let app = NSApplication::sharedApplication(mtm());
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let standalone =
        || app.windows().iter().filter(|window| window.canBecomeMainWindow() && window.isVisible()).collect::<Vec<_>>();

    settings::show(None);
    assert_eq!(app.activationPolicy(), NSApplicationActivationPolicy::Regular);
    history_window::show();
    settings::show(None);
    let windows = standalone();
    assert_eq!(windows.len(), 2, "raising Settings should leave History independently visible");
    windows[0].close();
    assert_eq!(app.activationPolicy(), NSApplicationActivationPolicy::Regular);
    windows[1].close();
    assert_eq!(app.activationPolicy(), NSApplicationActivationPolicy::Accessory);

    // History reuses its window after close.
    history_window::show();
    assert_eq!(app.activationPolicy(), NSApplicationActivationPolicy::Regular);
    standalone()[0].close();
    assert_eq!(app.activationPolicy(), NSApplicationActivationPolicy::Accessory);
}

fn main() {
    // Application Support and the settings go to a folder of this run's own. Foundation reads this when first used.
    let home = std::env::temp_dir().join(format!("sharemac-tests-{}", Uuid::new_v4()));
    std::fs::create_dir_all(home.join("Library/Preferences")).unwrap();
    // SAFETY: no other thread is running yet.
    unsafe { std::env::set_var("CFFIXED_USER_HOME", &home) };

    let checks: [(&str, fn()); 10] = [
        ("cancel_while_waiting", cancel_while_waiting),
        ("cancel_from_inside", cancel_from_inside),
        ("results_from_other_threads", results_from_other_threads),
        ("notifications_are_combined", notifications_are_combined),
        ("legacy_settings_are_migrated", legacy_settings_are_migrated),
        ("damaged_workflows_are_skipped", damaged_workflows_are_skipped),
        ("settings_are_saved_and_announced", settings_are_saved_and_announced),
        ("scripts_can_be_stopped", scripts_can_be_stopped),
        ("history_finds_files_with_accents", history_finds_files_with_accents),
        ("switcher_follows_open_windows", switcher_follows_open_windows),
    ];
    for (name, check) in checks {
        check();
        println!("test {name} ... ok");
    }
    std::fs::remove_dir_all(&home).unwrap();
}
