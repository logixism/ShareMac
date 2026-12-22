//! Settings › Shortcuts: the keys of every action, and the user's own workflows.

use std::cell::{Cell, OnceCell, RefCell};
use std::ptr::{self, NonNull};
use std::rc::{Rc, Weak};

use block2::RcBlock;
use objc2::rc::{Retained, Weak as ObjcWeak};
use objc2::runtime::{AnyObject, NSObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSBeep, NSButton, NSCellImagePosition, NSEvent, NSEventMask, NSForegroundColorAttributeName, NSMenu, NSPopover,
    NSPopoverBehavior, NSPopoverDelegate, NSView, NSWindowWillCloseNotification,
};
use objc2_foundation::{
    NSMutableAttributedString, NSNotification, NSNotificationCenter, NSObjectProtocol, NSRange, NSRectEdge, NSString,
};
use uuid::Uuid;

use super::after_capture::capture_tasks_rows;
use super::{LiveForm, Page, controller, lens, menu_button, release_later};
use crate::core::capture_tasks::Workflow;
use crate::core::hotkeys;
use crate::core::prefs::Preferences;
use crate::core::shortcut::{HotkeyAction, Shortcut};
use crate::platform::carbon::{kVK_Delete, kVK_Escape, kVK_ForwardDelete};
use crate::platform::observe::Subscription;
use crate::platform::{CGSize, mtm};
use crate::ui::kit::Binding;
use crate::ui::kit::controls::{
    ButtonSpec, ButtonStyle, Design, Font, Ink, Insets, Weight, button, fill, fix_size, hstack, label, menu_item,
    spacer, symbol, symbol_image,
};
use crate::ui::kit::form::{Form, Row, Section};
use crate::upload::destinations::Destinations;

const EDITOR_SIZE: CGSize = CGSize::new(420.0, 480.0);

pub(super) fn page(mtm: MainThreadMarker) -> Page {
    let page = Rc::new(ShortcutsPage::default());
    let built_in = Preferences::shared()
        .get()
        .workflows
        .iter()
        .filter(|workflow| workflow.is_built_in)
        .map(|workflow| {
            let recorder = RecorderField::new(mtm, workflow.id);
            workflow_row(mtm, workflow, &recorder, &recorder)
        })
        .collect();
    let restore = || Preferences::shared().restore_default_shortcuts();
    let restore = button(mtm, ButtonSpec::text("Restore Default Shortcuts", ButtonStyle::Standard, Rc::new(restore)));
    let owner = Rc::downgrade(&page);
    let form = Form::new(
        mtm,
        vec![
            Section::new("", built_in)
                .footer("Shortcuts work system-wide. Click one, then press the new keys. ⌫ clears it, Esc cancels."),
            // The rows follow their workflow's name and action by themselves, so the button that an open editor points
            // at stays while the user edits.
            Section::dynamic(
                "Workflows",
                || user_workflows(|workflow| workflow.id.to_string()),
                move |mtm| owner.upgrade().map(|page| page.user_rows(mtm)).unwrap_or_default(),
            )
            .footer(
                "A workflow is one more shortcut for an action, with after-capture tasks of its own: say, a region \
                 capture that uploads.",
            ),
            Section::new("", vec![Row::custom(&restore)]),
        ],
    );
    let view = form.view();
    let _ = page.form.set(form);
    let owner = Rc::downgrade(&page);
    let _ = page.subscription.set(Preferences::shared().changed.subscribe(move || {
        if let Some(page) = owner.upgrade() {
            page.refresh();
        }
    }));
    Page { view, state: Box::new(page) }
}

fn workflow(id: Uuid) -> Option<Workflow> {
    Preferences::shared().get().workflows.iter().find(|workflow| workflow.id == id).cloned()
}

/// `f` of every workflow the user added.
fn user_workflows<T>(f: impl FnMut(&Workflow) -> T) -> Vec<T> {
    Preferences::shared().get().workflows.iter().filter(|workflow| !workflow.is_built_in).map(f).collect()
}

/// The row of a workflow with `trailing`, which contains `recorder`, at its end.
fn workflow_row(mtm: MainThreadMarker, shown: &Workflow, trailing: &NSView, recorder: &Retained<RecorderField>) -> Row {
    let icon = symbol(mtm, shown.action.symbol(), Font::BODY.size, Weight::Regular, Ink::Primary);
    // One width for all icons, so that the titles line up.
    fix_size(&icon, Some(20.0), None);
    let title = label(mtm, &shown.title(), Font::BODY, Ink::Primary);
    let content = hstack(mtm, 6.0, &[&icon, &title, &spacer(mtm), trailing]);
    let (id, action, recorder) = (shown.id, Cell::new(shown.action), recorder.clone());
    Row::custom(&content).on_refresh(move || {
        recorder.update_look();
        let Some(workflow) = workflow(id) else { return };
        title.setStringValue(&NSString::from_str(&workflow.title()));
        if action.replace(workflow.action) != workflow.action {
            icon.setImage(symbol_image(workflow.action.symbol(), Font::BODY.size, Weight::Regular).as_deref());
        }
    })
}

#[derive(Default)]
struct ShortcutsPage {
    form: OnceCell<Rc<Form>>,
    subscription: OnceCell<Subscription>,
    /// The Edit… button of each of the user's workflows.
    edit_buttons: RefCell<Vec<(Uuid, Retained<NSButton>)>>,
    editor: RefCell<Option<WorkflowEditor>>,
    /// A workflow to edit as soon as its row exists, so the popover has something to point at.
    added: Cell<Option<Uuid>>,
}

impl ShortcutsPage {
    fn refresh(self: &Rc<Self>) {
        let orphan = self
            .editor
            .borrow()
            .as_ref()
            .filter(|editor| workflow(editor.id).is_none())
            .map(|editor| editor.popover.clone());
        if let Some(popover) = orphan {
            popover.close();
        }
        if let Some(form) = self.form.get() {
            form.refresh();
        }
        if let Some(id) = self.added.take() {
            self.edit(id);
        }
    }

    fn user_rows(self: &Rc<Self>, mtm: MainThreadMarker) -> Vec<Row> {
        let mut buttons = Vec::new();
        let mut rows = user_workflows(|workflow| {
            let id = workflow.id;
            let page = Rc::downgrade(self);
            let edit = move || {
                if let Some(page) = page.upgrade() {
                    page.edit(id);
                }
            };
            let edit = button(mtm, ButtonSpec::text("Edit…", ButtonStyle::Standard, Rc::new(edit)));
            let recorder = RecorderField::new(mtm, id);
            let row = workflow_row(mtm, workflow, &hstack(mtm, 6.0, &[&edit, &recorder]), &recorder);
            buttons.push((id, edit));
            row
        });
        self.edit_buttons.replace(buttons);
        rows.push(Row::custom(&self.add_button(mtm)));
        rows
    }

    fn add_button(self: &Rc<Self>, mtm: MainThreadMarker) -> Retained<NSButton> {
        let page = Rc::downgrade(self);
        let actions = move |mtm: MainThreadMarker| {
            let menu = NSMenu::new(mtm);
            for action in HotkeyAction::ALL.into_iter().filter(|action| action.has_tasks()) {
                let page = page.clone();
                let add = move || {
                    if let Some(page) = page.upgrade() {
                        page.add(action);
                    }
                };
                menu.addItem(&menu_item(mtm, action.title(), None, Rc::new(add)));
            }
            menu
        };
        let spec = |action| ButtonSpec {
            symbol: Some("chevron.down"),
            ..ButtonSpec::text("Add Workflow", ButtonStyle::Standard, action)
        };
        let add = menu_button(mtm, spec, actions);
        add.setImagePosition(NSCellImagePosition::ImageTrailing);
        add
    }

    /// Adds a workflow that starts with the default tasks, and opens it for editing.
    fn add(&self, action: HotkeyAction) {
        let prefs = Preferences::shared();
        let data = prefs.get();
        let count = data.workflows.iter().filter(|workflow| workflow.action == action).count();
        let workflow = Workflow {
            tasks: Some(data.tasks.clone()),
            name: Some(format!("{} {}", action.title(), count + 1)),
            ..Workflow::new(action)
        };
        self.added.set(Some(workflow.id));
        prefs.update(|data| data.workflows.push(workflow));
    }

    /// Opens the editor of a workflow next to its Edit… button.
    fn edit(self: &Rc<Self>, id: Uuid) {
        let anchor = self.edit_buttons.borrow().iter().find(|(owner, _)| *owner == id).map(|(_, edit)| edit.clone());
        let (Some(anchor), Some(workflow)) = (anchor, workflow(id)) else { return };
        // A popover can only point at a view in a window.
        let Some(window) = anchor.window() else { return };
        let editor = WorkflowEditor::new(mtm(), workflow, Rc::downgrade(self));
        let popover = editor.popover.clone();
        if let Some(previous) = self.editor.replace(Some(editor)) {
            previous.popover.close();
            release_later(previous);
        }
        // A row that was just added has no position yet, and may be below the visible part.
        window.layoutIfNeeded();
        let bounds = anchor.bounds();
        anchor.scrollRectToVisible(bounds);
        popover.showRelativeToRect_ofView_preferredEdge(bounds, &anchor, NSRectEdge::MaxX);
    }

    fn editor_closed(&self, popover: &NSPopover) {
        let closed = self.editor.borrow_mut().take_if(|editor| ptr::eq(&*editor.popover, popover));
        release_later(closed);
    }
}

/// Popover for one of the user's workflows: its name, what it captures and what happens afterwards.
struct WorkflowEditor {
    id: Uuid,
    popover: Retained<NSPopover>,
    _form: LiveForm,
    /// The popover doesn't retain it.
    _delegate: Retained<EditorDelegate>,
}

impl WorkflowEditor {
    fn new(mtm: MainThreadMarker, edited: Workflow, page: Weak<ShortcutsPage>) -> Self {
        let id = edited.id;
        let sources = [&Preferences::shared().changed, &Destinations::shared().changed];
        // Bound by id, not by position, so the editor survives the list changing under it.
        let binding = Binding::new(
            move || workflow(id).unwrap_or_else(|| edited.clone()),
            move |updated: Workflow| {
                Preferences::shared().update(|data| {
                    if let Some(workflow) = data.workflows.iter_mut().find(|workflow| workflow.id == id) {
                        *workflow = updated;
                    }
                });
            },
        );
        let form = LiveForm::new(mtm, &sources, |form| {
            let is_recording = {
                let binding = binding.clone();
                move || binding.get().action == HotkeyAction::RecordScreen
            };
            let tasks = {
                let (source, target) = (binding.clone(), binding.clone());
                Binding::new(
                    move || source.get().tasks.unwrap_or_else(|| Preferences::shared().get().tasks.clone()),
                    move |tasks| target.set(Workflow { tasks: Some(tasks), ..target.get() }),
                )
            };
            let form = form.clone();
            let remove = move || {
                Preferences::shared().update(|data| data.workflows.retain(|workflow| workflow.id != id));
            };
            let remove = button(mtm, ButtonSpec::text("Remove Workflow", ButtonStyle::Standard, Rc::new(remove)));
            remove.setHasDestructiveAction(true);
            vec![
                name_section(&binding),
                Section::dynamic(
                    "After capture",
                    // The rows differ between screenshots and recordings.
                    {
                        let is_recording = is_recording.clone();
                        move || vec![is_recording().to_string()]
                    },
                    move |mtm| capture_tasks_rows(mtm, tasks.clone(), is_recording(), &form),
                ),
                Section::new("", vec![Row::custom(&remove)]),
            ]
        });

        let delegate = EditorDelegate::new(mtm, page);
        let popover = NSPopover::new(mtm);
        popover.setBehavior(NSPopoverBehavior::Transient);
        popover.setContentViewController(Some(&controller(mtm, &form.form.view(), EDITOR_SIZE)));
        popover.setContentSize(EDITOR_SIZE);
        popover.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        WorkflowEditor { id, popover, _form: form, _delegate: delegate }
    }
}

fn name_section(workflow: &Binding<Workflow>) -> Section {
    let (for_keys, workflow) = (workflow.clone(), workflow.clone());
    Section::dynamic(
        "",
        // The prompt of the name field is the title of the action.
        move || vec![for_keys.get().action.title().to_owned()],
        move |_| {
            let (source, target) = (workflow.clone(), workflow.clone());
            let name = Binding::new(
                move || source.get().name.unwrap_or_default(),
                move |name| target.set(Workflow { name: Some(name), ..target.get() }),
            );
            let actions = || {
                let actions = HotkeyAction::ALL.into_iter().filter(|action| action.has_tasks());
                actions.map(|action| (action, action.title().to_owned())).collect()
            };
            vec![
                Row::text("Name", workflow.get().action.title(), name),
                Row::popup("Action", actions, lens(&workflow, |workflow| &mut workflow.action)),
            ]
        },
    )
}

struct EditorDelegateIvars {
    page: Weak<ShortcutsPage>,
}

define_class!(
    /// Tells the page when the popover of a workflow has closed.
    // SAFETY: NSObject has no subclassing requirements; EditorDelegate does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = EditorDelegateIvars]
    struct EditorDelegate;

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for EditorDelegate {}

    // SAFETY: the method has the signature the protocol declares.
    unsafe impl NSPopoverDelegate for EditorDelegate {
        #[unsafe(method(popoverDidClose:))]
        fn popover_did_close(&self, notification: &NSNotification) {
            let Some(Ok(popover)) = notification.object().map(|object| object.downcast::<NSPopover>()) else { return };
            if let Some(page) = self.ivars().page.upgrade() {
                page.editor_closed(&popover);
            }
        }
    }
);

impl EditorDelegate {
    fn new(mtm: MainThreadMarker, page: Weak<ShortcutsPage>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(EditorDelegateIvars { page });
        // SAFETY: `init` is NSObject's initializer.
        unsafe { msg_send![super(this), init] }
    }
}

struct RecorderFieldIvars {
    /// The workflow whose shortcut this is.
    workflow: Uuid,
    /// Shows the shortcut; a click starts and stops recording.
    keys: OnceCell<Retained<NSButton>>,
    clear: OnceCell<Retained<NSButton>>,
    recording: Cell<bool>,
    monitor: RefCell<Option<Retained<AnyObject>>>,
}

define_class!(
    /// Click-to-record global shortcut field.
    // SAFETY: NSView has no subclassing requirements beyond those met here; RecorderField does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = RecorderFieldIvars]
    struct RecorderField;

    impl RecorderField {
        #[unsafe(method(viewDidMoveToWindow))]
        fn view_did_move_to_window(&self) {
            // SAFETY: calls the overridden method with its own signature.
            let _: () = unsafe { msg_send![super(self), viewDidMoveToWindow] };
            // The row went away, or another tab is shown.
            if self.window().is_none() {
                self.stop();
            }
        }

        #[unsafe(method(recordingWindowWillClose:))]
        fn recording_window_will_close(&self, _notification: &NSNotification) {
            self.stop();
        }
    }
);

thread_local! {
    /// The field that recorded last. Only one records at a time.
    static LAST_RECORDER: RefCell<Option<ObjcWeak<RecorderField>>> = const { RefCell::new(None) };
}

impl RecorderField {
    fn new(mtm: MainThreadMarker, workflow: Uuid) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(RecorderFieldIvars {
            workflow,
            keys: OnceCell::new(),
            clear: OnceCell::new(),
            recording: Cell::new(false),
            monitor: RefCell::new(None),
        });
        // SAFETY: `init` is NSView's initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.setTranslatesAutoresizingMaskIntoConstraints(false);

        let field = ObjcWeak::from_retained(&this);
        let toggle = move || {
            let Some(field) = field.load() else { return };
            if field.ivars().recording.get() { field.stop() } else { field.start() }
        };
        let keys = button(
            mtm,
            ButtonSpec {
                font: Font::system(12.0, Weight::Medium).design(Design::Rounded),
                label_size: Some((96.0, 15.0)),
                ..ButtonSpec::text("", ButtonStyle::Glass, Rc::new(toggle))
            },
        );
        let field = ObjcWeak::from_retained(&this);
        let clear = move || {
            if let Some(field) = field.load() {
                field.set_shortcut(None);
                field.update_look();
            }
        };
        let clear = button(
            mtm,
            ButtonSpec {
                small: true,
                ..ButtonSpec::icon("xmark", "Clear shortcut", ButtonStyle::Glass, Rc::new(clear))
            },
        );
        fill(&this, &hstack(mtm, 6.0, &[&keys, &clear]), Insets::default());
        let ivars = this.ivars();
        let _ = ivars.keys.set(keys);
        let _ = ivars.clear.set(clear);
        this.update_look();
        this
    }

    fn set_shortcut(&self, shortcut: Option<Shortcut>) {
        Preferences::shared().set_shortcut(shortcut, self.ivars().workflow);
    }

    fn update_look(&self) {
        let ivars = self.ivars();
        let (Some(keys), Some(clear)) = (ivars.keys.get(), ivars.clear.get()) else { return };
        let recording = ivars.recording.get();
        let shortcut = workflow(ivars.workflow).and_then(|workflow| workflow.shortcut);
        clear.setHidden(shortcut.is_none() || recording);
        if !recording {
            let title = shortcut.map_or_else(|| "Not Set".to_owned(), |shortcut| shortcut.display());
            keys.setTitle(&NSString::from_str(&title));
            return;
        }
        keys.setTitle(&NSString::from_str("Press keys…"));
        let title = NSMutableAttributedString::from_attributed_nsstring(&keys.attributedTitle());
        // SAFETY: the attribute takes a color, and the range is the whole string.
        unsafe {
            title.addAttribute_value_range(
                NSForegroundColorAttributeName,
                &Ink::Tint.color(),
                NSRange::new(0, title.length()),
            );
        }
        keys.setAttributedTitle(&title);
    }

    fn start(&self) {
        let previous = LAST_RECORDER.replace(Some(ObjcWeak::new(self)));
        if let Some(previous) = previous.and_then(|field| field.load()) {
            previous.stop();
        }
        let ivars = self.ivars();
        ivars.recording.set(true);
        hotkeys::set_suspended(true);

        let field = ObjcWeak::new(self);
        let handler = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
            let Some(field) = field.load() else { return event.as_ptr() };
            // SAFETY: AppKit passes an event that is valid during the call.
            field.record(unsafe { event.as_ref() });
            ptr::null_mut()
        });
        // SAFETY: the handler returns the event it was given, or null to swallow it.
        let monitor = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler) };
        ivars.monitor.replace(monitor);
        // The settings window stays around after it is closed, so the view does not leave it then.
        // SAFETY: the selector takes a notification; `stop` removes the observer before the field goes away.
        unsafe {
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                self,
                sel!(recordingWindowWillClose:),
                Some(NSWindowWillCloseNotification),
                self.window().as_deref().map(|window| window as &AnyObject),
            );
        }
        self.update_look();
    }

    /// Handles a key press while recording.
    fn record(&self, event: &NSEvent) {
        let code = u32::from(event.keyCode());
        let modifiers = event.modifierFlags().intersection(Shortcut::RELEVANT);
        let is_bare = modifiers.is_empty();
        if is_bare && code == kVK_Escape {
            self.stop();
        } else if is_bare && (code == kVK_Delete || code == kVK_ForwardDelete) {
            self.set_shortcut(None);
            self.stop();
        } else if is_bare && !Shortcut::is_function_key(code) {
            NSBeep();
        } else {
            self.set_shortcut(Some(Shortcut::new(code, modifiers)));
            self.stop();
        }
    }

    fn stop(&self) {
        let ivars = self.ivars();
        if !ivars.recording.replace(false) {
            return;
        }
        let monitor = ivars.monitor.take();
        // SAFETY: the monitor comes from `addLocalMonitorForEventsMatchingMask:handler:` and is removed once; `self` is
        // the observer added in `start`.
        unsafe {
            if let Some(monitor) = &monitor {
                NSEvent::removeMonitor(monitor);
            }
            NSNotificationCenter::defaultCenter().removeObserver(self);
        }
        hotkeys::set_suspended(false);
        self.update_look();
    }
}
