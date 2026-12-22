//! The panel under the menu bar item: ShareMac's "main window".

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::ptr::NonNull;
use std::rc::Rc;
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSBox, NSBoxType, NSColor, NSControlSize, NSEvent, NSEventMask, NSImageScaling,
    NSImageView, NSLayoutConstraintOrientation, NSPopUpMenuWindowLevel, NSSegmentSwitchTracking, NSSegmentedControl,
    NSShadow, NSStackView, NSStatusBarButton, NSTextField, NSTitlePosition, NSView, NSWindowAnimationBehavior,
    NSWindowDelegate,
};
use objc2_foundation::{
    NSArray, NSDefaultRunLoopMode, NSNotification, NSObjectProtocol, NSRunLoop, NSString, ns_string,
};

use super::kit::Action;
use super::kit::controls::{
    ButtonSpec, ButtonStyle, Design, Font, HAlign, Ink, Insets, Weight, button, divider, fill, fix_size, hstack, label,
    spacer, symbol, symbol_label, tile, vstack,
};
use super::kit::drag::{DragView, DragWriter, file_writer};
use super::kit::glass::{Corner, container, glass};
use super::kit::panel::GlassPanel;
use super::{history_window, settings, thumbnail};
use crate::core::capture_tasks::Workflow;
use crate::core::history::{History, HistoryKind};
use crate::core::prefs::{CAPTURE_DELAYS, Preferences, delay_short_title};
use crate::core::recorder::Recorder;
use crate::core::services;
use crate::core::shortcut::HotkeyAction;
use crate::platform::geometry::{RectExt, screen_with_mouse};
use crate::platform::observe::Subscription;
use crate::platform::{CGPoint, CGSize, files, mtm, task};
use crate::upload::runner::Uploads;

const WIDTH: f64 = 420.0;
const MARGIN: f64 = 16.0;
const GRID_SPACING: f64 = 10.0;
/// The space `tile` keeps free on each side of its content.
const TILE_PADDING: f64 = 12.0;
/// The least distance to the edges of the screen.
const SCREEN_MARGIN: f64 = 8.0;
/// How long the panel gets to disappear before the screen is frozen.
const CLOSE_DELAY: Duration = Duration::from_millis(250);
const SHORTCUT_FONT: Font = Font::system(10.0, Weight::Regular).design(Design::Rounded);
const THUMB_SIZE: CGSize = CGSize::new(80.0, 54.0);

thread_local! {
    static OPEN: RefCell<Option<Rc<OpenPanel>>> = const { RefCell::new(None) };
}

/// Opens the panel below `button`, or closes it when it is open.
pub fn toggle(button: &NSStatusBarButton) {
    if current().is_some() {
        dismiss();
    } else {
        open(button);
    }
}

struct OpenPanel {
    panel: Retained<GlassPanel>,
    /// Holds the content, so that it can be replaced without touching the glass.
    host: Retained<NSView>,
    content: RefCell<Content>,
    /// The panel's delegate and the target of its controls, neither of which retains it.
    controller: Retained<PanelController>,
    button: Retained<NSStatusBarButton>,
    /// Reports presses in other apps.
    monitor: Option<Retained<AnyObject>>,
    /// A refresh waits for the mouse button to be released.
    refresh_waiting: Cell<bool>,
    _subscriptions: [Subscription; 4],
}

fn current() -> Option<Rc<OpenPanel>> {
    OPEN.with_borrow(Clone::clone)
}

fn open(button: &NSStatusBarButton) {
    let mtm = mtm();
    let controller = PanelController::new(mtm);
    let content = Content::new(mtm, Model::current(), &controller);
    let host = NSView::new(mtm);
    fix_size(&host, Some(WIDTH), None);
    fill(&host, &content.view, Insets::all(MARGIN));

    let panel = GlassPanel::new(mtm, &glass(mtm, &host, Corner::Radius(16.0), None), true);
    panel.setLevel(NSPopUpMenuWindowLevel);
    panel.setMovableByWindowBackground(false);
    // Opening it doesn't activate the app.
    panel.setAllowsToolTipsWhenApplicationIsInactive(true);
    // The content is replaced while the panel is open, and Tab has to find the new buttons.
    panel.setAutorecalculatesKeyViewLoop(true);
    panel.setHasShadow(true);
    // Fading out would leave it in a screenshot.
    panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
    panel.setDelegate(Some(ProtocolObject::from_ref(&*controller)));
    panel.set_on_escape(Rc::new(dismiss));
    place(&panel, button);

    let pressed_outside = RcBlock::new(|_event: NonNull<NSEvent>| {
        // A press on the menu bar item is left to `toggle`, which would open the panel again.
        if current().is_some_and(|open| !open.is_pointer_over_button()) {
            dismiss();
        }
    });
    let presses = NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown | NSEventMask::OtherMouseDown;
    let refresh = || {
        if let Some(open) = current() {
            open.refresh();
        }
    };
    let open = Rc::new(OpenPanel {
        panel,
        host,
        content: RefCell::new(content),
        controller,
        button: button.retain(),
        monitor: NSEvent::addGlobalMonitorForEventsMatchingMask_handler(presses, &pressed_outside),
        refresh_waiting: Cell::new(false),
        _subscriptions: [
            Preferences::shared().changed.subscribe(refresh),
            History::shared().changed.subscribe(refresh),
            Recorder::shared().changed.subscribe(refresh),
            Uploads::shared().changed.subscribe(refresh),
        ],
    });
    OPEN.set(Some(open.clone()));
    open.panel.makeKeyAndOrderFront(None);
    // No control has the focus until Tab is pressed.
    open.panel.makeFirstResponder(None);
    button.highlight(true);
    // The button removes its highlight when the press that opened the panel ends. Only then does the run loop return to
    // its default mode.
    let highlight = RcBlock::new(|| {
        if let Some(open) = current() {
            open.button.highlight(true);
        }
    });
    // SAFETY: the block captures nothing, and the main run loop calls it on the main thread. The constant is immutable.
    unsafe {
        NSRunLoop::mainRunLoop().performInModes_block(&NSArray::from_slice(&[NSDefaultRunLoopMode]), &highlight);
    }
}

/// Puts the panel below the menu bar item, inside the screen.
fn place(panel: &GlassPanel, button: &NSStatusBarButton) {
    let Some(window) = button.window() else { return };
    let Some(screen) = window.screen().or_else(screen_with_mouse) else { return };
    let anchor = window.convertRectToScreen(button.convertRect_toView(button.bounds(), None));
    let area = screen.visibleFrame().inset(SCREEN_MARGIN, SCREEN_MARGIN);
    let x = anchor.min_x().min(area.max_x() - panel.frame().width()).max(area.min_x());
    panel.setFrameTopLeftPoint(CGPoint::new(x, anchor.min_y().min(area.max_y())));
}

fn dismiss() {
    // Taken first: ordering the panel out makes it resign key, which leads back here.
    let Some(open) = OPEN.take() else { return };
    if let Some(monitor) = &open.monitor {
        // SAFETY: this is the monitor AppKit returned, removed once.
        unsafe { NSEvent::removeMonitor(monitor) };
    }
    open.panel.orderOut(None);
    open.button.highlight(false);
    // Freed on a later turn, because the panel may be in the middle of handling the event that closes it.
    task::spawn(async move { drop(open) });
}

/// Closes the panel, then runs `action` once it is off the screen.
fn close(action: impl FnOnce() + 'static) {
    dismiss();
    task::after_main(CLOSE_DELAY, action);
}

/// A button action that closes the panel first.
fn closing(action: impl Fn() + 'static) -> Action {
    let action = Rc::new(action);
    Rc::new(move || {
        let action = action.clone();
        close(move || action());
    })
}

impl OpenPanel {
    fn refresh(self: &Rc<Self>) {
        // Replacing the content under a pressed button would swallow the click.
        if NSEvent::pressedMouseButtons() != 0 {
            if !self.refresh_waiting.replace(true) {
                let this = Rc::downgrade(self);
                task::after_main(Duration::from_millis(100), move || {
                    if let Some(this) = this.upgrade() {
                        this.refresh_waiting.set(false);
                        this.refresh();
                    }
                });
            }
            return;
        }

        let model = Model::current();
        if self.content.borrow().model == model {
            let delay = self.content.borrow().delay.clone();
            select_delay(&delay);
            return;
        }
        let content = Content::new(mtm(), model, &self.controller);
        let view = content.view.clone();
        let old = self.content.replace(content);
        old.view.removeFromSuperview();
        fill(&self.host, &view, Insets::all(MARGIN));
        self.panel.fit_to_content();
        self.panel.invalidateShadow();
    }

    fn is_pointer_over_button(&self) -> bool {
        // The pointer can sit on the very edge of the screen, which `contains` leaves out.
        self.button.window().is_some_and(|window| window.frame().inset(-1.0, -1.0).contains(NSEvent::mouseLocation()))
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; PanelController does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct PanelController;

    impl PanelController {
        #[unsafe(method(pickDelay:))]
        fn pick_delay(&self, sender: &NSSegmentedControl) {
            let index = usize::try_from(sender.selectedSegment()).ok();
            if let Some(&delay) = index.and_then(|index| CAPTURE_DELAYS.get(index)) {
                Preferences::shared().update(|prefs| prefs.capture_delay = delay);
            }
        }
    }

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for PanelController {}

    // SAFETY: the method has the signature the protocol declares.
    unsafe impl NSWindowDelegate for PanelController {
        #[unsafe(method(windowDidResignKey:))]
        fn did_resign_key(&self, _notification: &NSNotification) {
            // As with presses outside, one on the menu bar item is left to `toggle`.
            let is_toggling =
                NSEvent::pressedMouseButtons() != 0 && current().is_some_and(|open| open.is_pointer_over_button());
            if !is_toggling {
                dismiss();
            }
        }
    }
);

impl PanelController {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: `init` is NSObject's initializer.
        unsafe { msg_send![super(this), init] }
    }
}

/// What the content is built from. The screenshot delay is not part of it: its control is updated in place.
#[derive(PartialEq)]
struct Model {
    is_recording: bool,
    is_uploading: bool,
    workflows: Vec<Workflow>,
    has_history: bool,
    recent: Vec<Recent>,
}

#[derive(Clone, PartialEq)]
struct Recent {
    path: PathBuf,
    kind: HistoryKind,
}

impl Model {
    fn current() -> Self {
        let items = History::shared().items();
        Model {
            is_recording: Recorder::shared().is_recording(),
            is_uploading: Uploads::shared().is_uploading(),
            workflows: Preferences::shared().get().workflows.clone(),
            has_history: !items.is_empty(),
            // Uploads without a local copy have nothing to show or open here.
            recent: items
                .iter()
                .filter(|item| !item.path.is_empty())
                .take(4)
                .map(|item| Recent { path: item.file(), kind: item.kind })
                .collect(),
        }
    }
}

struct Content {
    model: Model,
    view: Retained<NSStackView>,
    delay: Retained<NSSegmentedControl>,
}

impl Content {
    fn new(mtm: MainThreadMarker, model: Model, controller: &PanelController) -> Self {
        let header = header(mtm, &model);
        let captures = container(mtm, &capture_grid(mtm, model.is_recording), GRID_SPACING);
        let workflows = workflow_grid(mtm, &model.workflows);
        let delay = delay_control(mtm, controller);
        let delay_row = hstack(
            mtm,
            8.0,
            &[&symbol_label(mtm, "timer", "Screenshot delay", Font::CALLOUT, Ink::Secondary), &spacer(mtm), &delay],
        );
        let recent = model.has_history.then(|| recent(mtm, &model.recent));
        let line = divider(mtm, false);
        let footer = footer(mtm);

        let mut rows: Vec<&NSView> = vec![&header, &captures, &workflows, &delay_row];
        if let Some(recent) = &recent {
            rows.push(recent);
        }
        rows.push(&line);
        rows.push(&footer);
        let view = vstack(mtm, 14.0, HAlign::Leading, &rows);
        Content { model, view, delay }
    }
}

fn header(mtm: MainThreadMarker, model: &Model) -> Retained<NSStackView> {
    let icon = NSImageView::new(mtm);
    icon.setImage(NSApplication::sharedApplication(mtm).applicationIconImage().as_deref());
    icon.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
    fix_size(&icon, Some(34.0), Some(34.0));

    let (status, ink) = match (model.is_recording, model.is_uploading) {
        (true, _) => ("Recording…", Ink::Red),
        (false, true) => ("Uploading…", Ink::Secondary),
        (false, false) => ("Capture, annotate, share", Ink::Secondary),
    };
    let titles = vstack(
        mtm,
        1.0,
        HAlign::Leading,
        &[&label(mtm, "ShareMac", Font::HEADLINE, Ink::Primary), &label(mtm, status, Font::CAPTION, ink)],
    );
    let space = spacer(mtm);
    let stop = model
        .is_uploading
        .then(|| header_button(mtm, "xmark", "Stop uploading", Rc::new(|| Uploads::shared().cancel_all())));
    let gear = header_button(mtm, "gearshape", "Settings", closing(|| settings::show(None)));

    let mut views: Vec<&NSView> = vec![&icon, &titles, &space];
    if let Some(stop) = &stop {
        views.push(stop);
    }
    views.push(&gear);
    hstack(mtm, 10.0, &views)
}

fn header_button(mtm: MainThreadMarker, symbol: &'static str, help: &str, action: Action) -> Retained<NSView> {
    let spec =
        ButtonSpec { label_size: Some((18.0, 18.0)), ..ButtonSpec::icon(symbol, help, ButtonStyle::Glass, action) };
    button(mtm, spec).into_super().into_super()
}

/// The width of one of `columns` equal columns.
const fn column_width(columns: usize) -> f64 {
    (WIDTH - 2.0 * MARGIN - GRID_SPACING * (columns - 1) as f64) / columns as f64
}

/// Lays out views of one size, row by row.
fn grid(mtm: MainThreadMarker, columns: usize, cells: &[Retained<NSView>]) -> Retained<NSStackView> {
    let rows: Vec<Retained<NSStackView>> = cells
        .chunks(columns)
        .map(|row| {
            let row: Vec<&NSView> = row.iter().map(|cell| &**cell).collect();
            hstack(mtm, GRID_SPACING, &row)
        })
        .collect();
    let rows: Vec<&NSView> = rows.iter().map(|row| row as &NSView).collect();
    vstack(mtm, GRID_SPACING, HAlign::Leading, &rows)
}

/// `content` in the middle of a view of the given size, cut short when it is wider.
fn centered(mtm: MainThreadMarker, content: &NSView, width: f64, height: f64) -> Retained<NSView> {
    let view = NSView::new(mtm);
    fix_size(&view, Some(width), Some(height));
    content.setTranslatesAutoresizingMaskIntoConstraints(false);
    view.addSubview(content);
    content.centerXAnchor().constraintEqualToAnchor(&view.centerXAnchor()).setActive(true);
    content.centerYAnchor().constraintEqualToAnchor(&view.centerYAnchor()).setActive(true);
    content.widthAnchor().constraintLessThanOrEqualToAnchor(&view.widthAnchor()).setActive(true);
    view
}

fn capture_grid(mtm: MainThreadMarker, is_recording: bool) -> Retained<NSStackView> {
    let tiles: Vec<Retained<NSView>> = HotkeyAction::ALL
        .into_iter()
        .filter(|action| !action.is_upload())
        .map(|action| capture_tile(mtm, action, is_recording && action == HotkeyAction::RecordScreen))
        .collect();
    grid(mtm, 4, &tiles)
}

fn capture_tile(mtm: MainThreadMarker, action: HotkeyAction, stops_recording: bool) -> Retained<NSView> {
    const WIDTH: f64 = column_width(4);
    const LABEL_WIDTH: f64 = WIDTH - 2.0 * TILE_PADDING;

    let (name, ink, title) = if stops_recording {
        ("stop.circle.fill", Ink::Red, "Stop Recording")
    } else {
        (action.symbol(), Ink::Primary, action.short_title())
    };
    let shortcut = Preferences::shared().workflow_for(action).shortcut.map(|shortcut| shortcut.display());
    let spoken = spoken_name(title, shortcut.as_deref());
    let labels = vstack(
        mtm,
        5.0,
        HAlign::Center,
        &[
            &centered(mtm, &symbol(mtm, name, 20.0, Weight::Medium, ink), LABEL_WIDTH, 24.0),
            &shrinking_label(mtm, title, LABEL_WIDTH),
            // A blank line keeps the tiles aligned.
            &label(mtm, shortcut.as_deref().unwrap_or(" "), SHORTCUT_FONT, Ink::Secondary),
        ],
    );
    let content = centered(mtm, &labels, LABEL_WIDTH, 70.0);
    let run = closing(move || services::run_action(action));
    let tile = tile(mtm, &content, 16.0, &spoken, action.title(), run);
    fix_size(&tile, Some(WIDTH), None);
    tile
}

/// What VoiceOver says for a tile: the texts on it.
fn spoken_name(title: &str, shortcut: Option<&str>) -> String {
    shortcut.map_or_else(|| title.to_owned(), |shortcut| format!("{title}, {shortcut}"))
}

/// A label set up to 20 % smaller when it is wider than `width`.
fn shrinking_label(mtm: MainThreadMarker, text: &str, width: f64) -> Retained<NSTextField> {
    const FONT: Font = Font::system(11.0, Weight::Medium);
    let label = label(mtm, text, FONT, Ink::Primary);
    let natural = label.fittingSize().width;
    if natural > width {
        // A point less than there is, because glyph widths don't scale evenly.
        let scale = ((width - 1.0) / natural).max(0.8);
        label.setFont(Some(&Font { size: FONT.size * scale, ..FONT }.ns()));
    }
    label
}

/// The uploads, then the workflows the user added.
fn workflow_grid(mtm: MainThreadMarker, workflows: &[Workflow]) -> Retained<NSStackView> {
    let tiles: Vec<Retained<NSView>> = workflows
        .iter()
        .filter(|workflow| workflow.action.is_upload() || !workflow.is_built_in)
        .map(|workflow| workflow_tile(mtm, workflow))
        .collect();
    grid(mtm, 2, &tiles)
}

fn workflow_tile(mtm: MainThreadMarker, workflow: &Workflow) -> Retained<NSView> {
    const WIDTH: f64 = column_width(2);

    let title = workflow.title();
    let shown = if workflow.is_built_in { workflow.action.short_title() } else { &title };
    let icon = symbol(mtm, workflow.action.symbol(), 11.0, Weight::Medium, Ink::Primary);
    let name = label(mtm, shown, Font::system(11.0, Weight::Medium), Ink::Primary);
    let keys = workflow.shortcut.map(|shortcut| shortcut.display());
    let spoken = spoken_name(shown, keys.as_deref());
    let shortcut = keys.map(|keys| {
        let view = label(mtm, &keys, SHORTCUT_FONT, Ink::Secondary);
        // A long name gives way to it.
        view.setContentCompressionResistancePriority_forOrientation(750.0, NSLayoutConstraintOrientation::Horizontal);
        view
    });
    let mut views: Vec<&NSView> = vec![&icon, &name];
    if let Some(shortcut) = &shortcut {
        views.push(shortcut);
    }
    let content = centered(mtm, &hstack(mtm, 6.0, &views), WIDTH - 2.0 * TILE_PADDING, 22.0);
    let workflow = workflow.clone();
    let tile = tile(mtm, &content, 12.0, &spoken, &title, closing(move || services::run(&workflow)));
    fix_size(&tile, Some(WIDTH), None);
    tile
}

fn delay_control(mtm: MainThreadMarker, controller: &PanelController) -> Retained<NSSegmentedControl> {
    let control = NSSegmentedControl::new(mtm);
    control.setTranslatesAutoresizingMaskIntoConstraints(false);
    control.setControlSize(NSControlSize::Small);
    control.setTrackingMode(NSSegmentSwitchTracking::SelectOne);
    control.setSegmentCount(CAPTURE_DELAYS.len() as isize);
    for (index, seconds) in CAPTURE_DELAYS.into_iter().enumerate() {
        control.setLabel_forSegment(&NSString::from_str(&delay_short_title(seconds)), index as isize);
    }
    control.setToolTip(Some(ns_string!("Wait before a screenshot is taken, from here or from a shortcut")));
    control.setAccessibilityLabel(Some(ns_string!("Screenshot delay")));
    // SAFETY: the controller lives as long as the panel, and implements `pickDelay:`.
    unsafe {
        control.setTarget(Some(controller));
        control.setAction(Some(sel!(pickDelay:)));
    }
    select_delay(&control);
    control
}

fn select_delay(control: &NSSegmentedControl) {
    let delay = Preferences::shared().get().capture_delay;
    let index = CAPTURE_DELAYS.iter().position(|choice| *choice == delay);
    control.setSelectedSegment(index.map_or(-1, |index| index as isize));
}

fn recent(mtm: MainThreadMarker, items: &[Recent]) -> Retained<NSStackView> {
    let show_all = ButtonSpec {
        font: Font::CAPTION,
        ..ButtonSpec::text("Show All", ButtonStyle::Link, closing(history_window::show))
    };
    let title = hstack(
        mtm,
        8.0,
        &[
            &label(mtm, "Recent", Font::SUBHEADLINE.weight(Weight::Semibold), Ink::Primary),
            &spacer(mtm),
            &button(mtm, show_all),
        ],
    );
    let thumbs: Vec<Retained<DragView>> = items.iter().map(|item| recent_thumb(mtm, item)).collect();
    let thumbs: Vec<&NSView> = thumbs.iter().map(|thumb| thumb as &NSView).collect();
    vstack(mtm, 8.0, HAlign::Leading, &[&title, &hstack(mtm, 8.0, &thumbs)])
}

fn recent_thumb(mtm: MainThreadMarker, item: &Recent) -> Retained<DragView> {
    const RADIUS: f64 = 9.0;

    let frame = NSView::new(mtm);
    fix_size(&frame, Some(THUMB_SIZE.width), Some(THUMB_SIZE.height));
    frame.setWantsLayer(true);
    if let Some(layer) = frame.layer() {
        layer.setCornerRadius(RADIUS);
        layer.setMasksToBounds(true);
    }
    fill(&frame, &thumbnail::view(mtm, &item.path, THUMB_SIZE), Insets::default());
    if item.kind == HistoryKind::Video {
        let play = symbol(mtm, "play.fill", Font::CAPTION.size, Weight::Regular, Ink::White);
        let shadow = NSShadow::new();
        shadow.setShadowColor(Some(&NSColor::blackColor().colorWithAlphaComponent(0.33)));
        shadow.setShadowBlurRadius(2.0);
        play.setWantsLayer(true);
        play.setShadow(Some(&shadow));
        fill(&frame, &centered(mtm, &play, THUMB_SIZE.width, THUMB_SIZE.height), Insets::default());
    }
    let border = NSBox::new(mtm);
    border.setBoxType(NSBoxType::Custom);
    border.setTitlePosition(NSTitlePosition::NoTitle);
    border.setFillColor(&NSColor::clearColor());
    border.setBorderColor(&NSColor::labelColor().colorWithAlphaComponent(0.12));
    border.setBorderWidth(1.0);
    border.setCornerRadius(RADIUS);
    fill(&frame, &border, Insets::default());

    let path = item.path.clone();
    let writer: DragWriter = Rc::new(move || path.exists().then(|| file_writer(&path)));
    let clicked = item.clone();
    let open = closing(move || match clicked.kind {
        HistoryKind::Image => services::open_in_editor(&clicked.path),
        HistoryKind::Video | HistoryKind::File => files::open_file(&clicked.path),
    });
    let thumb = DragView::new(mtm, &frame, writer, Some(open), None, None);
    let name = NSString::from_str(&item.path.file_name().unwrap_or_default().to_string_lossy());
    thumb.setToolTip(Some(&name));
    thumb.setAccessibilityLabel(Some(&name));
    thumb
}

fn footer(mtm: MainThreadMarker) -> Retained<NSStackView> {
    let small = |spec: ButtonSpec| button(mtm, ButtonSpec { small: true, ..spec });
    let annotate = closing(services::open_image_in_editor);
    let quit: Action = Rc::new(move || {
        dismiss();
        NSApplication::sharedApplication(mtm).terminate(None);
    });
    hstack(
        mtm,
        8.0,
        &[
            &small(ButtonSpec {
                symbol: Some("photo.badge.plus"),
                ..ButtonSpec::text("Annotate Image…", ButtonStyle::Glass, annotate)
            }),
            &small(ButtonSpec {
                symbol: Some("clock.arrow.circlepath"),
                ..ButtonSpec::text("History", ButtonStyle::Glass, closing(history_window::show))
            }),
            &spacer(mtm),
            &small(ButtonSpec::icon("power", "Quit ShareMac", ButtonStyle::Glass, quit)),
        ],
    )
}
