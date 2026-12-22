//! The settings window.

use std::any::Any;
use std::cell::OnceCell;
use std::rc::{Rc, Weak};

use objc2::rc::{Retained, Weak as ObjcWeak};
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSButton, NSImage, NSMenu, NSTabViewController, NSTabViewControllerTabStyle,
    NSTabViewItem, NSTextField, NSView, NSViewController, NSViewControllerTransitionOptions, NSWindowStyleMask,
    NSWindowToolbarStyle,
};
use objc2_foundation::{NSString, ns_string};

use super::kit::controls::{ButtonSpec, Font, Ink, Insets, button, fill, wrapping_label};
use super::kit::form::{Form, Section};
use super::kit::{Action, Binding};
use super::window::AppWindow;
use crate::platform::observe::{Observers, Subscription};
use crate::platform::{CGPoint, CGRect, CGSize, mtm, task};

/// A binding to one setting, by its field name in `PrefsData`.
macro_rules! pref {
    ($field:ident) => {
        $crate::ui::kit::Binding::new(
            || Clone::clone(&$crate::core::prefs::Preferences::shared().get().$field),
            |value| $crate::core::prefs::Preferences::shared().update(|data| data.$field = value),
        )
    };
}

mod after_capture;
mod basic;
mod shortcuts;
mod upload;

/// The content of the window, the same for every tab.
const SIZE: CGSize = CGSize::new(580.0, 560.0);
/// The width of running text in a row: what a page leaves for it, less the room a visible scroller takes.
const NOTE_WIDTH: f64 = 500.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SettingsTab {
    General,
    Capture,
    Recording,
    AfterCapture,
    Upload,
    Shortcuts,
}

/// Title, symbol and content of the tabs, in the order of `SettingsTab`.
const TABS: [(&str, &str, fn(MainThreadMarker) -> Page); 6] = [
    ("General", "gearshape", basic::general),
    ("Capture", "camera.viewfinder", basic::capture),
    ("Recording", "record.circle", basic::recording),
    ("After Capture", "checklist", after_capture::page),
    ("Upload", "arrow.up.circle", upload::page),
    ("Shortcuts", "keyboard", shortcuts::page),
];

/// Opens the settings; on `tab` when one is given, else where the user left them.
pub fn show(tab: Option<SettingsTab>) {
    thread_local! {
        static SETTINGS: OnceCell<SettingsWindow> = const { OnceCell::new() };
    }
    SETTINGS.with(|settings| {
        let settings = settings.get_or_init(|| SettingsWindow::new(mtm()));
        if let Some(tab) = tab {
            settings.tabs.setSelectedTabViewItemIndex(tab as isize);
        }
        settings.window.show();
    });
}

struct SettingsWindow {
    window: Retained<AppWindow>,
    tabs: Retained<NSTabViewController>,
    _pages: Vec<Box<dyn Any>>,
}

impl SettingsWindow {
    fn new(mtm: MainThreadMarker) -> Self {
        let tabs = NSTabViewController::new(mtm);
        tabs.setTabStyle(NSTabViewControllerTabStyle::Toolbar);
        tabs.setTransitionOptions(NSViewControllerTransitionOptions::None);
        tabs.setCanPropagateSelectedChildViewControllerTitle(false);
        let mut pages = Vec::with_capacity(TABS.len());
        for (title, symbol, build) in TABS {
            let page = build(mtm);
            let item = NSTabViewItem::tabViewItemWithViewController(&controller(mtm, &page.view, SIZE));
            item.setLabel(&NSString::from_str(title));
            let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(symbol), None);
            item.setImage(image.as_deref());
            tabs.addTabViewItem(&item);
            pages.push(page.state);
        }

        let window = AppWindow::new(mtm, CGRect::new(CGPoint::ZERO, SIZE), NSWindowStyleMask::empty());
        window.setToolbarStyle(NSWindowToolbarStyle::Preference);
        window.setContentViewController(Some(&tabs));
        window.setTitle(ns_string!("ShareMac Settings"));
        window.setContentSize(SIZE);
        window.center();
        SettingsWindow { window, tabs, _pages: pages }
    }
}

/// A view controller that shows `content` at `size`.
fn controller(mtm: MainThreadMarker, content: &NSView, size: CGSize) -> Retained<NSViewController> {
    let view = NSView::initWithFrame(NSView::alloc(mtm), CGRect::new(CGPoint::ZERO, size));
    view.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    fill(&view, content, Insets::default());
    let controller = NSViewController::new(mtm);
    controller.setView(&view);
    controller.setPreferredContentSize(size);
    controller
}

/// The content of a tab.
struct Page {
    view: Retained<NSView>,
    /// Keeps the content up to date and working for as long as it lives.
    state: Box<dyn Any>,
}

/// Refreshes a form from inside its own rows, which exist before the form does.
#[derive(Clone, Default)]
struct FormRef(Rc<OnceCell<Weak<Form>>>);

impl FormRef {
    fn refresh(&self) {
        if let Some(form) = self.0.get().and_then(Weak::upgrade) {
            form.refresh();
        }
    }
}

/// A form that follows changes of the state it shows.
struct LiveForm {
    form: Rc<Form>,
    _subscriptions: Vec<Subscription>,
}

impl LiveForm {
    fn new(mtm: MainThreadMarker, sources: &[&Observers], sections: impl FnOnce(&FormRef) -> Vec<Section>) -> LiveForm {
        let form_ref = FormRef::default();
        let form = Form::new(mtm, sections(&form_ref));
        let _ = form_ref.0.set(Rc::downgrade(&form));
        let subscriptions = sources
            .iter()
            .map(|source| {
                let form_ref = form_ref.clone();
                source.subscribe(move || form_ref.refresh())
            })
            .collect();
        LiveForm { form, _subscriptions: subscriptions }
    }

    fn into_page(self) -> Page {
        Page { view: self.form.view(), state: Box::new(self) }
    }
}

/// A binding to one part of what `whole` is bound to.
fn lens<S: 'static, T: Clone + 'static>(whole: &Binding<S>, part: fn(&mut S) -> &mut T) -> Binding<T> {
    let (source, target) = (whole.clone(), whole.clone());
    Binding::new(
        move || part(&mut source.get()).clone(),
        move |value| {
            let mut state = target.get();
            *part(&mut state) = value;
            target.set(state);
        },
    )
}

/// Running text across a row.
fn note(mtm: MainThreadMarker, text: &str, font: Font, ink: Ink) -> Retained<NSTextField> {
    wrapping_label(mtm, text, font, ink, NOTE_WIDTH, 0)
}

/// A button that opens a menu below itself. `spec` gets the action of the button; `menu` is called on every press.
fn menu_button(
    mtm: MainThreadMarker,
    spec: impl FnOnce(Action) -> ButtonSpec,
    menu: impl Fn(MainThreadMarker) -> Retained<NSMenu> + 'static,
) -> Retained<NSButton> {
    let anchor: Rc<OnceCell<ObjcWeak<NSButton>>> = Rc::default();
    let open: Action = {
        let anchor = anchor.clone();
        Rc::new(move || {
            let Some(button) = anchor.get().and_then(ObjcWeak::load) else { return };
            // Buttons are flipped: this is just below the bottom edge.
            let corner = CGPoint::new(0.0, button.bounds().size.height + 4.0);
            menu(button.mtm()).popUpMenuPositioningItem_atLocation_inView(None, corner, Some(&button));
        })
    };
    let button = button(mtm, ButtonSpec { opens_menu: true, ..spec(open) });
    let _ = anchor.set(ObjcWeak::from_retained(&button));
    button
}

/// Keeps `value` alive until the AppKit callback that ends its use has returned.
fn release_later<T: 'static>(value: T) {
    task::spawn(async move { drop(value) });
}
