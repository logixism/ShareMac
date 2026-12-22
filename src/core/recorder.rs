//! Records a display or a region of it to MP4 (optionally converted to GIF) with ScreenCaptureKit.

use std::cell::{Cell, RefCell};
use std::fs;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::process;
use std::ptr;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use block2::{DynBlock, RcBlock};
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send};
use objc2_app_kit::{
    NSBackingStoreType, NSBezierPath, NSColor, NSScreen, NSStatusWindowLevel, NSTextField, NSView, NSWindow,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_av_foundation::{AVFileTypeMPEG4, AVVideoCodecTypeH264};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_foundation::{NSArray, NSError, NSFileManager, NSNumber, NSString, ns_string};
use objc2_quartz_core::{CABasicAnimation, CAMediaTiming, CAMediaTimingFunction, kCAMediaTimingFunctionEaseInEaseOut};
use objc2_screen_capture_kit::{
    SCContentFilter, SCRecordingOutput, SCRecordingOutputConfiguration, SCRecordingOutputDelegate, SCShareableContent,
    SCStream, SCStreamConfiguration, SCStreamDelegate, SCStreamOutput, SCStreamOutputType,
};
use uuid::Uuid;

use super::capture_tasks::CaptureTasks;
use super::context::CaptureContext;
use super::history::{History, HistoryKind};
use super::prefs::{Preferences, RecordingFormat};
use super::screen_capture::FrozenDisplay;
use super::{after_capture, export, gif, services, sound};
use crate::error::{AppError, CaptureError};
use crate::platform::files::{file_url, temp_dir};
use crate::platform::geometry::{RectExt, to_global};
use crate::platform::observe::Observers;
use crate::platform::task::{self, Task, oneshot};
use crate::platform::{CGPoint, CGRect, CGSize, SendBox, log, mtm};
use crate::ui::hud::{self, HudOptions};
use crate::ui::kit::controls::{
    ButtonSpec, ButtonStyle, Design, Font, Ink, Insets, Weight, button, fix_size, hstack, label, padded,
};
use crate::ui::kit::glass::{Corner, container, glass};
use crate::ui::kit::panel::GlassPanel;

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Idle,
    Starting,
    Recording,
    Finishing,
}

pub struct Recorder {
    pub changed: Observers,
    state: Cell<State>,
    start_date: Cell<Option<f64>>,
    discard: Cell<bool>,
    session: RefCell<Option<Session>>,
    chrome: RefCell<Option<Chrome>>,
    sample_queue: DispatchRetained<DispatchQueue>,
}

/// What ScreenCaptureKit needs while it records. It holds the delegate weakly.
struct Session {
    stream: Retained<SCStream>,
    _output: Retained<SCRecordingOutput>,
    _events: Retained<StreamEvents>,
    recording: Recording,
}

/// The movie being made, and what happens to it afterwards.
struct Recording {
    movie: PathBuf,
    pixel_size: CGSize,
    context: CaptureContext,
    tasks: CaptureTasks,
}

/// What is on screen during a recording.
struct Chrome {
    /// `None` when the whole display is recorded.
    frame: Option<Retained<NSWindow>>,
    hud: Retained<GlassPanel>,
    timer: Task,
}

impl Recorder {
    pub fn shared() -> Rc<Recorder> {
        thread_local! {
            // Never destroyed, so that no window or stream is released while the process exits.
            static SHARED: ManuallyDrop<Rc<Recorder>> = ManuallyDrop::new(Rc::new(Recorder::new()));
        }
        SHARED.with(|shared| Rc::clone(shared))
    }

    fn new() -> Self {
        Recorder {
            changed: Observers::default(),
            state: Cell::new(State::Idle),
            start_date: Cell::new(None),
            discard: Cell::new(false),
            session: RefCell::new(None),
            chrome: RefCell::new(None),
            sample_queue: DispatchQueue::new("ShareMac.recording", None),
        }
    }

    pub fn is_recording(&self) -> bool {
        self.state.get() == State::Recording
    }

    /// Starting, recording or finishing.
    pub fn is_busy(&self) -> bool {
        self.state.get() != State::Idle
    }

    /// Seconds since 1970.
    pub fn start_date(&self) -> Option<f64> {
        self.start_date.get()
    }

    fn set_state(&self, state: State) {
        self.state.set(state);
        self.changed.notify();
    }

    /// Records `rect` (the display's top-left-origin points) until `stop`.
    pub fn start(self: &Rc<Self>, display: &FrozenDisplay, rect: CGRect, context: CaptureContext, tasks: CaptureTasks) {
        if self.is_busy() {
            return;
        }
        self.set_state(State::Starting);
        let recorder = Rc::clone(self);
        let display = display.clone();
        task::spawn(async move {
            if let Err(error) = recorder.begin(display, rect, context, tasks).await {
                recorder.cleanup();
                services::report(&error);
            }
        });
    }

    async fn begin(
        &self,
        display: FrozenDisplay,
        rect: CGRect,
        context: CaptureContext,
        tasks: CaptureTasks,
    ) -> Result<(), AppError> {
        let filter = display_filter(display.display_id).await?;
        let is_full_screen = rect.size == display.frame().size;
        let config = stream_configuration(&filter, rect, is_full_screen);
        // SAFETY: plain getters.
        let (width, height) = unsafe { (config.width(), config.height()) };

        let movie = temp_dir().join(format!("ShareMac-{:X}.mp4", Uuid::new_v4()));
        let events = StreamEvents::new();
        let output = recording_output(&movie, &events);
        // SAFETY: the delegate can be called on any thread, and the session keeps it alive.
        let stream = unsafe {
            SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filter,
                &config,
                Some(ProtocolObject::from_ref(&*events)),
            )
        };
        // SAFETY: the output can be called on any queue; this one is serial.
        unsafe {
            stream.addStreamOutput_type_sampleHandlerQueue_error(
                ProtocolObject::from_ref(&*events),
                SCStreamOutputType::Screen,
                Some(&self.sample_queue),
            )?;
        }
        // SAFETY: the output was made for this stream only.
        unsafe { stream.addRecordingOutput_error(&output)? };
        // SAFETY: the handler only passes on the error, which any thread can do.
        if let Some(error) = failure_of(|done| unsafe { stream.startCaptureWithCompletionHandler(Some(done)) }).await {
            return Err(error.into());
        }

        let play_sound = tasks.play_sound;
        let pixel_size = CGSize::new(width as f64, height as f64);
        let recording = Recording { movie, pixel_size, context, tasks };
        self.session.replace(Some(Session { stream, _output: output, _events: events, recording }));
        self.discard.set(false);
        let start_date = now();
        self.start_date.set(Some(start_date));
        self.set_state(State::Recording);
        if play_sound {
            sound::begin_record();
        }
        self.show_chrome(to_global(rect, &display.screen), &display.screen, is_full_screen, start_date);
        Ok(())
    }

    pub fn stop(self: &Rc<Self>, discard: bool) {
        if !self.is_recording() {
            return;
        }
        let Some(stream) = self.session.borrow().as_ref().map(|session| session.stream.clone()) else { return };
        self.discard.set(discard);
        self.set_state(State::Finishing);
        self.hide_chrome();
        let recorder = Rc::clone(self);
        task::spawn(async move {
            // SAFETY: the handler only passes on the error, which any thread can do.
            if let Some(error) = failure_of(|done| unsafe { stream.stopCaptureWithCompletionHandler(Some(done)) }).await
            {
                log(&format!("stopCapture failed: {error:?}"));
            }
            // The recording output reports completion through its delegate; don't wait forever for it.
            task::sleep(Duration::from_secs(3)).await;
            // By now another recording may be running, which is not this task's to finish.
            if recorder.is_current(&stream) {
                recorder.finish();
            }
        });
    }

    fn is_current(&self, stream: &SCStream) -> bool {
        self.session.borrow().as_ref().is_some_and(|session| ptr::eq(&*session.stream, stream))
    }

    /// Hands over the finished movie. Whichever of the delegate and the fallback in `stop` comes first does this; the
    /// recorder is idle for the other one.
    fn finish(&self) {
        if self.state.get() != State::Finishing {
            return;
        }
        let session = self.session.take();
        let discard = self.discard.get();
        self.cleanup();
        let Some(Session { recording, .. }) = session else { return };
        if discard {
            // There is no file yet when the recording failed early.
            let _ = fs::remove_file(&recording.movie);
            hud::show("Recording discarded", "trash", HudOptions::default());
            return;
        }
        if recording.tasks.play_sound {
            sound::end_record();
        }
        task::spawn(deliver(recording));
    }

    fn cleanup(&self) {
        self.session.take();
        self.start_date.set(None);
        self.set_state(State::Idle);
        self.hide_chrome();
    }

    /// The stream ended by itself, e.g. because the display was disconnected.
    fn stream_stopped(&self, error: Retained<NSError>) {
        if self.is_recording() {
            self.set_state(State::Finishing);
            self.hide_chrome();
            services::report(&error.into());
        }
        self.finish();
    }

    fn recording_failed(&self, error: Retained<NSError>) {
        services::report(&error.into());
        self.discard.set(true);
        if self.is_recording() {
            self.set_state(State::Finishing);
        }
        self.finish();
    }

    /// Shows the frame around the recorded `rect` (global Cocoa coordinates) and the panel with the controls.
    fn show_chrome(&self, rect: CGRect, screen: &NSScreen, is_full_screen: bool, start_date: f64) {
        let mtm = mtm();
        let frame = (!is_full_screen).then(|| frame_window(mtm, rect));
        if let Some(frame) = &frame {
            frame.orderFrontRegardless();
        }

        let dot = red_dot(mtm);
        let font = Font::BODY.weight(Weight::Semibold).design(Design::Rounded).with_fixed_digits();
        let time = label(mtm, &elapsed_text(0), font, Ink::Primary);
        time.widthAnchor().constraintGreaterThanOrEqualToConstant(44.0).setActive(true);
        let hud = GlassPanel::new(mtm, &controls(mtm, &dot, &time), false);
        hud.setLevel(NSStatusWindowLevel);
        let size = hud.frame().size;
        let visible = screen.visibleFrame();
        let mut origin = CGPoint::new(rect.mid_x() - size.width / 2.0, rect.max_y() + 6.0);
        if origin.y + size.height > visible.max_y() {
            origin.y = rect.min_y() - size.height - 6.0;
        }
        if origin.y < visible.min_y() || is_full_screen {
            origin.y = visible.max_y() - size.height - 8.0;
        }
        origin.x = origin.x.max(visible.min_x() + 8.0).min(visible.max_x() - size.width - 8.0);
        hud.setFrameOrigin(origin);
        hud.orderFrontRegardless();
        pulse(&dot);

        let timer = task::spawn(run_timer(start_date, time, hud.clone()));
        self.chrome.replace(Some(Chrome { frame, hud, timer }));
    }

    fn hide_chrome(&self) {
        let Some(chrome) = self.chrome.take() else { return };
        chrome.timer.cancel();
        if let Some(frame) = &chrome.frame {
            frame.orderOut(None);
        }
        chrome.hud.orderOut(None);
    }
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64()
}

/// The display without ShareMac's own windows, so the recording controls and frame never show up in the video.
async fn display_filter(display_id: u32) -> Result<Retained<SCContentFilter>, AppError> {
    let content = shareable_content().await?;
    // SAFETY: plain getters on an immutable snapshot.
    let (displays, applications) = unsafe { (content.displays(), content.applications()) };
    // SAFETY: as above.
    let display = displays.iter().find(|display| unsafe { display.displayID() } == display_id);
    let display = display.ok_or(CaptureError::NoDisplay)?;
    let own_id = process::id() as i32;
    // SAFETY: as above.
    let own: Vec<_> = applications.iter().filter(|app| unsafe { app.processID() } == own_id).collect();
    // SAFETY: the arguments have the declared types.
    Ok(unsafe {
        SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
            SCContentFilter::alloc(),
            &display,
            &NSArray::from_retained_slice(&own),
            &NSArray::new(),
        )
    })
}

async fn shareable_content() -> Result<Retained<SCShareableContent>, AppError> {
    let (sender, receiver) = oneshot();
    {
        let handler = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
            // SAFETY: each argument is nil or an object that lives for the duration of the call.
            let (content, error) = unsafe { (Retained::retain(content), Retained::retain(error)) };
            sender.send(SendBox(content.ok_or(error)));
        });
        // SAFETY: the handler only passes on its arguments, which any thread can do.
        unsafe {
            SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
                false, true, &handler,
            );
        }
    }
    match receiver.await.map(SendBox::into_inner) {
        Some(Ok(content)) => Ok(content),
        Some(Err(Some(error))) => Err(error.into()),
        Some(Err(None)) | None => Err(CaptureError::NoDisplay.into()),
    }
}

fn stream_configuration(
    filter: &SCContentFilter,
    rect: CGRect,
    is_full_screen: bool,
) -> Retained<SCStreamConfiguration> {
    let prefs = Preferences::shared().get();
    // SAFETY: a plain getter.
    let scale = f64::from(unsafe { filter.pointPixelScale() });
    // Video encoders need even sizes.
    let pixels = |points: f64| ((points * scale).round() as usize & !1).max(2);
    let wants_audio = prefs.recording_format == RecordingFormat::Mp4;
    // SAFETY: the setters take these values, and the configuration is not in use yet.
    unsafe {
        let config = SCStreamConfiguration::new();
        if !is_full_screen {
            config.setSourceRect(rect);
        }
        config.setWidth(pixels(rect.width()));
        config.setHeight(pixels(rect.height()));
        config.setMinimumFrameInterval(CMTime::new(1, prefs.recording_fps.max(1) as i32));
        config.setShowsCursor(prefs.record_cursor);
        config.setQueueDepth(6);
        config.setCapturesAudio(wants_audio && prefs.record_system_audio);
        config.setCaptureMicrophone(wants_audio && prefs.record_microphone);
        config
    }
}

fn recording_output(movie: &Path, events: &StreamEvents) -> Retained<SCRecordingOutput> {
    // SAFETY: the setters take these values, and the delegate can be called on any thread.
    unsafe {
        let config = SCRecordingOutputConfiguration::new();
        config.setOutputURL(&file_url(movie));
        if let Some(file_type) = AVFileTypeMPEG4 {
            config.setOutputFileType(file_type);
        }
        if let Some(codec) = AVVideoCodecTypeH264 {
            config.setVideoCodecType(codec);
        }
        SCRecordingOutput::initWithConfiguration_delegate(
            SCRecordingOutput::alloc(),
            &config,
            ProtocolObject::from_ref(events),
        )
    }
}

/// Calls `run` with a completion handler, and resolves to the error that the handler gets.
async fn failure_of(run: impl FnOnce(&DynBlock<dyn Fn(*mut NSError)>)) -> Option<Retained<NSError>> {
    let (sender, receiver) = oneshot();
    run(&RcBlock::new(move |error: *mut NSError| {
        // SAFETY: the argument is nil or an object that lives for the duration of the call.
        sender.send(unsafe { Retained::retain(error) });
    }));
    receiver.await.flatten()
}

/// Moves the recording into the capture folder (as a GIF if that is the format), then runs its tasks.
async fn deliver(recording: Recording) {
    let Recording { movie, pixel_size, context, tasks } = recording;
    match save(&movie, pixel_size, &context).await {
        Ok(file) => {
            History::shared().add(&file, HistoryKind::Video, pixel_size, &context, None);
            after_capture::process_recording(file, context, tasks);
        }
        Err(error) => services::report(&error),
    }
}

async fn save(movie: &Path, pixel_size: CGSize, context: &CaptureContext) -> Result<PathBuf, AppError> {
    let format = Preferences::shared().get().recording_format;
    let file = export::capture_path(format.raw(), context, pixel_size)?;
    match format {
        RecordingFormat::Mp4 => {
            NSFileManager::defaultManager().moveItemAtURL_toURL_error(&file_url(movie), &file_url(&file))?;
        }
        RecordingFormat::Gif => {
            hud::show("Creating GIF…", "hourglass", HudOptions { duration: 30.0, ..HudOptions::default() });
            gif::convert(movie, &file).await?;
            // A movie left in the temporary folder is cleaned up by the system.
            let _ = fs::remove_file(movie);
            hud::hide();
        }
    }
    Ok(file)
}

define_class!(
    /// Passes what ScreenCaptureKit reports, on queues of its own, to the recorder on the main thread.
    // SAFETY: NSObject has no subclassing requirements; StreamEvents does not implement Drop.
    #[unsafe(super(NSObject))]
    struct StreamEvents;

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for StreamEvents {}

    // SAFETY: the method has the signature the protocol declares.
    unsafe impl SCStreamDelegate for StreamEvents {
        #[unsafe(method(stream:didStopWithError:))]
        fn stream_did_stop(&self, _stream: &SCStream, error: &NSError) {
            let error = error.retain();
            task::on_main(move || Recorder::shared().stream_stopped(error));
        }
    }

    // SAFETY: the methods have the signatures the protocol declares.
    unsafe impl SCRecordingOutputDelegate for StreamEvents {
        #[unsafe(method(recordingOutputDidFinishRecording:))]
        fn did_finish_recording(&self, _output: &SCRecordingOutput) {
            task::on_main(|| Recorder::shared().finish());
        }

        #[unsafe(method(recordingOutput:didFailWithError:))]
        fn did_fail(&self, _output: &SCRecordingOutput, error: &NSError) {
            let error = error.retain();
            task::on_main(move || Recorder::shared().recording_failed(error));
        }
    }

    // SAFETY: the method has the signature the protocol declares.
    unsafe impl SCStreamOutput for StreamEvents {
        // A stream needs an output, but the frames are written by the SCRecordingOutput.
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(&self, _stream: &SCStream, _buffer: &CMSampleBuffer, _kind: SCStreamOutputType) {}
    }
);

impl StreamEvents {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(());
        // SAFETY: NSObject's `init` takes no arguments and returns the object.
        unsafe { msg_send![super(this), init] }
    }
}

define_class!(
    /// A dashed outline just outside the recorded area.
    // SAFETY: NSView has no subclassing requirements beyond those met here; FrameView does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    struct FrameView;

    impl FrameView {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: CGRect) {
            const DASHES: [f64; 2] = [6.0, 4.0];
            let path = NSBezierPath::bezierPathWithRect(self.bounds().inset(1.5, 1.5));
            path.setLineWidth(2.0);
            // SAFETY: the pattern has two lengths, which are copied.
            unsafe { path.setLineDash_count_phase(DASHES.as_ptr(), 2, 0.0) };
            NSColor::systemRedColor().colorWithAlphaComponent(0.9).setStroke();
            path.stroke();
        }
    }
);

fn frame_window(mtm: MainThreadMarker, rect: CGRect) -> Retained<NSWindow> {
    // SAFETY: the designated initializer, with arguments of the declared types.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            rect.inset(-3.0, -3.0),
            NSWindowStyleMask::Borderless,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setIgnoresMouseEvents(true);
    window.setHasShadow(false);
    window.setLevel(NSStatusWindowLevel);
    // SAFETY: the window is owned by its `Retained` references, so closing must not release it.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary,
    );
    let view = FrameView::alloc(mtm).set_ivars(());
    // SAFETY: `init` is NSView's initializer.
    let view: Retained<FrameView> = unsafe { msg_send![super(view), init] };
    window.setContentView(Some(&view));
    window
}

/// The content of the recording panel: the running time, a stop button and a discard button.
fn controls(mtm: MainThreadMarker, dot: &NSView, time: &NSTextField) -> Retained<NSView> {
    let status = padded(mtm, &hstack(mtm, 8.0, &[dot, time]), Insets::symmetric(14.0, 0.0));
    fix_size(&status, None, Some(38.0));
    let font = Font::BODY.weight(Weight::Semibold);
    let stop = button(
        mtm,
        ButtonSpec {
            symbol: Some("stop.fill"),
            font,
            tint: Some(NSColor::systemRedColor()),
            label_size: Some((60.0, 26.0)),
            help: "Stop and save the recording".to_owned(),
            ..ButtonSpec::text("Stop", ButtonStyle::Prominent, Rc::new(|| Recorder::shared().stop(false)))
        },
    );
    let discard = button(
        mtm,
        ButtonSpec {
            font,
            label_size: Some((26.0, 26.0)),
            ..ButtonSpec::icon(
                "xmark",
                "Discard recording",
                ButtonStyle::Glass,
                Rc::new(|| Recorder::shared().stop(true)),
            )
        },
    );
    let row = hstack(mtm, 8.0, &[&glass(mtm, &status, Corner::Capsule, None), &stop, &discard]);
    padded(mtm, &container(mtm, &row, 8.0), Insets::all(12.0))
}

fn red_dot(mtm: MainThreadMarker) -> Retained<NSView> {
    let dot = NSView::new(mtm);
    fix_size(&dot, Some(10.0), Some(10.0));
    dot.setWantsLayer(true);
    if let Some(layer) = dot.layer() {
        layer.setBackgroundColor(Some(&NSColor::systemRedColor().CGColor()));
        layer.setCornerRadius(5.0);
    }
    dot
}

/// Fades `view` out and in for as long as it is on screen.
fn pulse(view: &NSView) {
    let Some(layer) = view.layer() else { return };
    let animation = CABasicAnimation::animationWithKeyPath(Some(ns_string!("opacity")));
    // SAFETY: opacity is a number.
    unsafe {
        animation.setFromValue(Some(&NSNumber::new_f64(1.0)));
        animation.setToValue(Some(&NSNumber::new_f64(0.35)));
    }
    animation.setDuration(0.8);
    animation.setAutoreverses(true);
    animation.setRepeatCount(f32::INFINITY);
    // SAFETY: the constant is immutable.
    let easing = CAMediaTimingFunction::functionWithName(unsafe { kCAMediaTimingFunctionEaseInEaseOut });
    animation.setTimingFunction(Some(&easing));
    layer.addAnimation_forKey(&animation, Some(ns_string!("pulse")));
}

/// Keeps `label` at the time since `start_date` until the task is cancelled.
async fn run_timer(start_date: f64, label: Retained<NSTextField>, panel: Retained<GlassPanel>) {
    let mut length = label.stringValue().length();
    loop {
        let elapsed = (now() - start_date).max(0.0);
        let text = elapsed_text(elapsed as u64);
        label.setStringValue(&NSString::from_str(&text));
        // The digits are equally wide, so only another digit can need more room.
        if text.len() != length {
            length = text.len();
            panel.fit_to_content();
        }
        task::sleep(Duration::from_secs_f64(elapsed.floor() + 1.0 - elapsed)).await;
    }
}

/// "1:05", or "1:00:05" from an hour.
fn elapsed_text(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}
