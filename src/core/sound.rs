//! The capture sounds. Whether one plays is up to the task set of the capture.

use std::thread::LocalKey;

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_app_kit::NSSound;
use objc2_foundation::NSString;

/// `None` when this version of macOS has no such file.
type Sound = Option<Retained<NSSound>>;

thread_local! {
    static SHUTTER: Sound = load("Screen Capture.aif");
    static BEGIN_RECORD: Sound = load("begin_record.caf");
    static END_RECORD: Sound = load("end_record.caf");
}

pub fn shutter() {
    play(&SHUTTER);
}

pub fn begin_record() {
    play(&BEGIN_RECORD);
}

pub fn end_record() {
    play(&END_RECORD);
}

fn load(name: &str) -> Sound {
    const FOLDER: &str = "/System/Library/Components/CoreAudio.component/Contents/SharedSupport/SystemSounds/system";
    let path = NSString::from_str(&format!("{FOLDER}/{name}"));
    NSSound::initWithContentsOfFile_byReference(NSSound::alloc(), &path, true)
}

fn play(sound: &'static LocalKey<Sound>) {
    sound.with(|sound| {
        if let Some(sound) = sound {
            // A sound that is still playing ignores `play`.
            sound.stop();
            sound.play();
        }
    });
}
