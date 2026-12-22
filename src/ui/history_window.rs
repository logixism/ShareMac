//! The capture history window.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use block2::{DynBlock, RcBlock};
use objc2::rc::{Allocated, Retained, Weak};
use objc2::runtime::{AnyObject, NSObject, ProtocolObject};
use objc2::{ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAnimatablePropertyContainer, NSAnimationContext, NSAutoresizingMaskOptions,
    NSBackingStoreType, NSBox, NSBoxType, NSCollectionView, NSCollectionViewDataSource, NSCollectionViewFlowLayout,
    NSCollectionViewItem, NSColor, NSEvent, NSImage, NSImageView, NSIndexPathNSCollectionViewAdditions,
    NSLayoutConstraint, NSMenu, NSMenuItem, NSModalResponse, NSNibName, NSPasteboardWriting, NSScrollView,
    NSSearchField, NSSearchToolbarItem, NSStackView, NSTextAlignment, NSTextField, NSTitlePosition, NSToolbar,
    NSToolbarDelegate, NSToolbarDisplayMode, NSToolbarFlexibleSpaceItemIdentifier, NSToolbarItem, NSToolbarItemGroup,
    NSToolbarItemGroupSelectionMode, NSToolbarItemIdentifier, NSView, NSWindow, NSWindowStyleMask,
    NSWindowToolbarStyle,
};
use objc2_foundation::{
    NSArray, NSBundle, NSDate, NSDateFormatter, NSEdgeInsets, NSIndexPath, NSInteger, NSObjectProtocol, NSSet,
    NSString, NSValue, ns_string,
};
use objc2_quartz_core::{
    CABasicAnimation, CAMediaTiming, CAMediaTimingFunction, CATransform3D, NSValueCATransform3DAdditions,
    kCACornerCurveContinuous, kCAFillModeForwards, kCAMediaTimingFunctionEaseOut,
};
use uuid::Uuid;

use super::hud::{self, HudOptions};
use super::kit::Action;
use super::kit::controls::{
    ButtonSpec, ButtonStyle, Font, HAlign, Ink, Insets, Weight, button, fill, fix_size, hstack, label, menu_item,
    palette_symbol, path_label, symbol, vstack, wrapping_label,
};
use super::kit::drag::{DragView, file_writer};
use super::kit::glass::{Corner, container, glass};
use super::{pin, thumbnail};
use crate::core::history::{History, HistoryItem, HistoryKind};
use crate::core::prefs::Preferences;
use crate::core::{clipboard, export, services};
use crate::platform::geometry::rect;
use crate::platform::observe::Subscription;
use crate::platform::{CGPoint, CGRect, CGSize, activate_app, files, mtm};
use crate::upload::runner::Uploads;

/// The space around the grid.
const GRID_INSET: f64 = 20.0;
const GRID_SPACING: f64 = 16.0;
const MIN_CARD_WIDTH: f64 = 200.0;
const MAX_CARD_WIDTH: f64 = 280.0;

const CARD_PADDING: f64 = 8.0;
const PICTURE_HEIGHT: f64 = 150.0;
/// The title and two lines of details, with 2 pt between them.
const TEXT_HEIGHT: f64 = 15.0 + 2.0 + 14.0 + 2.0 + 14.0;
/// The space between the picture and the text equals the padding.
const CARD_HEIGHT: f64 = 3.0 * CARD_PADDING + PICTURE_HEIGHT + TEXT_HEIGHT;

const CELL: &str = "HistoryCard";
const AUTOSAVE_NAME: &str = "ShareMacHistory";

const FILTER_ITEM: &str = "filter";
const FOLDER_ITEM: &str = "folder";
const CLEAR_ITEM: &str = "clear";
const SEARCH_ITEM: &str = "search";

/// Above any scroll position, whatever the toolbar covers.
const TOP: CGPoint = CGPoint::new(0.0, -10_000.0);

thread_local! {
    static CONTROLLER: RefCell<Option<Retained<HistoryController>>> = const { RefCell::new(None) };
}

pub fn show() {
    activate_app();
    let existing = CONTROLLER.with(|slot| slot.borrow().clone());
    if let Some(controller) = existing {
        controller.ivars().window.makeKeyAndOrderFront(None);
        return;
    }
    let controller = HistoryController::new(mtm());
    CONTROLLER.with(|slot| slot.replace(Some(controller.clone())));
    controller.ivars().window.makeKeyAndOrderFront(None);
    // Only now does the scroll view know how much of it the toolbar covers.
    controller.scroll_to(TOP);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Images,
    Videos,
    Uploads,
}

impl Filter {
    const ALL: [Filter; 4] = [Filter::All, Filter::Images, Filter::Videos, Filter::Uploads];

    fn title(self) -> &'static NSString {
        match self {
            Filter::All => ns_string!("All"),
            Filter::Images => ns_string!("Images"),
            Filter::Videos => ns_string!("Recordings"),
            Filter::Uploads => ns_string!("Uploads"),
        }
    }

    fn includes(self, item: &HistoryItem) -> bool {
        match self {
            Filter::All => true,
            Filter::Images => item.kind == HistoryKind::Image,
            Filter::Videos => item.kind == HistoryKind::Video,
            Filter::Uploads => item.remote_url.is_some(),
        }
    }
}

/// What the grid shows.
#[derive(Default)]
struct Listing {
    items: Rc<Vec<HistoryItem>>,
    /// Indices into `items`.
    shown: Vec<usize>,
    /// The search the items were found with.
    search: String,
}

impl Listing {
    fn get(&self, position: usize) -> Option<&HistoryItem> {
        self.items.get(*self.shown.get(position)?)
    }

    fn ids(&self) -> impl Iterator<Item = Uuid> {
        self.shown.iter().map(|&index| self.items[index].id)
    }
}

struct HistoryControllerIvars {
    window: Retained<NSWindow>,
    scroll: Retained<GridScrollView>,
    collection: Retained<NSCollectionView>,
    empty: EmptyState,
    listing: RefCell<Rc<Listing>>,
    filter: Cell<Filter>,
    search: RefCell<String>,
    filter_item: RefCell<Option<Retained<NSToolbarItemGroup>>>,
    clear_item: RefCell<Option<Retained<NSToolbarItem>>>,
    history_changes: RefCell<Option<Subscription>>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; HistoryController does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = HistoryControllerIvars]
    struct HistoryController;

    impl HistoryController {
        #[unsafe(method(filterChanged:))]
        fn filter_changed(&self, _sender: Option<&AnyObject>) {
            let ivars = self.ivars();
            let Some(group) = ivars.filter_item.borrow().clone() else { return };
            let selected = usize::try_from(group.selectedIndex()).ok().and_then(|index| Filter::ALL.get(index));
            if let Some(&filter) = selected
                && ivars.filter.replace(filter) != filter
            {
                self.update();
            }
        }

        #[unsafe(method(searchChanged:))]
        fn search_changed(&self, field: &NSSearchField) {
            let search = field.stringValue().to_string();
            // The field also sends its action when editing ends.
            if *self.ivars().search.borrow() != search {
                self.ivars().search.replace(search);
                self.update();
            }
        }

        #[unsafe(method(openFolder:))]
        fn open_folder(&self, _sender: Option<&AnyObject>) {
            files::open_file(&Preferences::shared().save_folder());
        }

        #[unsafe(method(confirmClear:))]
        fn confirm_clear(&self, _sender: Option<&AnyObject>) {
            let alert = NSAlert::new(self.mtm());
            alert.setMessageText(ns_string!("Clear the capture history?"));
            alert.setInformativeText(ns_string!("Files stay in your capture folder."));
            alert.addButtonWithTitle(ns_string!("Clear History")).setHasDestructiveAction(true);
            alert.addButtonWithTitle(ns_string!("Cancel"));
            let answered = RcBlock::new(|response: NSModalResponse| {
                if response == NSAlertFirstButtonReturn {
                    History::shared().clear();
                }
            });
            alert.beginSheetModalForWindow_completionHandler(&self.ivars().window, Some(&answered));
        }
    }

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for HistoryController {}

    // SAFETY: the methods have the signatures the protocol declares.
    unsafe impl NSToolbarDelegate for HistoryController {
        #[unsafe(method_id(toolbar:itemForItemIdentifier:willBeInsertedIntoToolbar:))]
        fn toolbar_item(
            &self,
            _toolbar: &NSToolbar,
            identifier: &NSToolbarItemIdentifier,
            _inserted: bool,
        ) -> Option<Retained<NSToolbarItem>> {
            self.make_toolbar_item(identifier)
        }

        #[unsafe(method_id(toolbarDefaultItemIdentifiers:))]
        fn default_items(&self, _toolbar: &NSToolbar) -> Retained<NSArray<NSToolbarItemIdentifier>> {
            toolbar_items()
        }

        #[unsafe(method_id(toolbarAllowedItemIdentifiers:))]
        fn allowed_items(&self, _toolbar: &NSToolbar) -> Retained<NSArray<NSToolbarItemIdentifier>> {
            toolbar_items()
        }
    }

    // SAFETY: the methods have the signatures the protocol declares.
    unsafe impl NSCollectionViewDataSource for HistoryController {
        #[unsafe(method(collectionView:numberOfItemsInSection:))]
        fn item_count(&self, _collection: &NSCollectionView, _section: NSInteger) -> NSInteger {
            self.ivars().listing.borrow().shown.len() as NSInteger
        }

        #[unsafe(method_id(collectionView:itemForRepresentedObjectAtIndexPath:))]
        fn cell(&self, collection: &NSCollectionView, path: &NSIndexPath) -> Retained<NSCollectionViewItem> {
            let cell = collection.makeItemWithIdentifier_forIndexPath(ns_string!(CELL), path);
            let listing = self.ivars().listing.borrow().clone();
            let item = usize::try_from(path.item()).ok().and_then(|position| listing.get(position));
            if let (Some(cell), Some(item)) = (cell.downcast_ref::<HistoryCell>(), item) {
                cell.show(item, &listing.search);
            }
            cell
        }
    }
);

impl HistoryController {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let window = make_window(mtm);

        let layout = NSCollectionViewFlowLayout::new(mtm);
        layout.setMinimumInteritemSpacing(GRID_SPACING);
        layout.setMinimumLineSpacing(GRID_SPACING);
        let collection = NSCollectionView::new(mtm);
        collection.setCollectionViewLayout(Some(&layout));
        collection.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        collection.setSelectable(false);
        collection.setBackgroundColors(Some(&NSArray::from_retained_slice(&[NSColor::clearColor()])));
        // SAFETY: HistoryCell is a subclass of NSCollectionViewItem.
        unsafe {
            collection.registerClass_forItemWithIdentifier(Some(HistoryCell::class()), ns_string!(CELL));
        }

        let scroll = GridScrollView::new(mtm, layout);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setDrawsBackground(false);
        scroll.setDocumentView(Some(&collection));

        let root = NSView::new(mtm);
        // The cards scroll under the toolbar; the scroll view insets its content by the toolbar's height.
        fill(&root, &scroll, Insets::default());
        let empty = EmptyState::new(mtm);
        root.addSubview(&empty.view);
        let visible = root.safeAreaLayoutGuide();
        activate(&[
            empty.view.centerXAnchor().constraintEqualToAnchor(&visible.centerXAnchor()),
            empty.view.centerYAnchor().constraintEqualToAnchor(&visible.centerYAnchor()),
        ]);
        window.setContentView(Some(&root));

        let this = Self::alloc(mtm).set_ivars(HistoryControllerIvars {
            window: window.clone(),
            scroll,
            collection: collection.clone(),
            empty,
            listing: RefCell::default(),
            filter: Cell::new(Filter::All),
            search: RefCell::default(),
            filter_item: RefCell::new(None),
            clear_item: RefCell::new(None),
            history_changes: RefCell::new(None),
        });
        // SAFETY: `init` is NSObject's initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        collection.setDataSource(Some(ProtocolObject::from_ref(&*this)));

        let toolbar = NSToolbar::initWithIdentifier(NSToolbar::alloc(mtm), ns_string!(AUTOSAVE_NAME));
        toolbar.setDisplayMode(NSToolbarDisplayMode::IconOnly);
        toolbar.setAllowsUserCustomization(false);
        toolbar.setAllowsDisplayModeCustomization(false);
        toolbar.setCenteredItemIdentifiers(&NSSet::from_slice(&[ns_string!(FILTER_ITEM)]));
        toolbar.setDelegate(Some(ProtocolObject::from_ref(&*this)));
        window.setToolbar(Some(&toolbar));

        // Brings back the size; the window always opens in the middle of the screen.
        window.setFrameAutosaveName(ns_string!(AUTOSAVE_NAME));
        window.center();

        let weak = Weak::from_retained(&this);
        let changes = History::shared().changed.subscribe(move || {
            if let Some(controller) = weak.load() {
                controller.update();
            }
        });
        this.ivars().history_changes.replace(Some(changes));
        this.update();
        this
    }

    fn make_toolbar_item(&self, identifier: &NSToolbarItemIdentifier) -> Option<Retained<NSToolbarItem>> {
        let mtm = self.mtm();
        match identifier.to_string().as_str() {
            FILTER_ITEM => {
                let titles = NSArray::from_slice(&Filter::ALL.map(Filter::title));
                // SAFETY: a target is not retained, and the controller implements `filterChanged:`.
                let group = unsafe {
                    NSToolbarItemGroup::groupWithItemIdentifier_titles_selectionMode_labels_target_action(
                        identifier,
                        &titles,
                        NSToolbarItemGroupSelectionMode::SelectOne,
                        Some(&titles),
                        Some(self),
                        Some(sel!(filterChanged:)),
                        mtm,
                    )
                };
                group.setLabel(ns_string!("Show"));
                let selected = Filter::ALL.iter().position(|&filter| filter == self.ivars().filter.get());
                group.setSelectedIndex(selected.map_or(-1, |index| index as NSInteger));
                self.ivars().filter_item.replace(Some(group.clone()));
                Some(group.into_super())
            }
            FOLDER_ITEM => {
                let item = icon_item(mtm, identifier, "folder", "Open Folder", "Open the capture folder");
                // SAFETY: a target is not retained, and the controller implements `openFolder:`.
                unsafe {
                    item.setTarget(Some(self));
                    item.setAction(Some(sel!(openFolder:)));
                }
                Some(item)
            }
            CLEAR_ITEM => {
                let item = icon_item(mtm, identifier, "trash", "Clear History", "Clear history (files are kept)");
                // SAFETY: a target is not retained, and the controller implements `confirmClear:`.
                unsafe {
                    item.setTarget(Some(self));
                    item.setAction(Some(sel!(confirmClear:)));
                }
                item.setAutovalidates(false);
                item.setEnabled(!History::shared().items().is_empty());
                self.ivars().clear_item.replace(Some(item.clone()));
                Some(item)
            }
            SEARCH_ITEM => {
                let item = NSSearchToolbarItem::initWithItemIdentifier(NSSearchToolbarItem::alloc(mtm), identifier);
                let field = item.searchField();
                field.setPlaceholderString(Some(ns_string!("Search names, apps, windows and text")));
                field.setSendsWholeSearchString(false);
                field.setSendsSearchStringImmediately(true);
                // SAFETY: a target is not retained, and `searchChanged:` takes the search field that sends it.
                unsafe {
                    field.setTarget(Some(self));
                    field.setAction(Some(sel!(searchChanged:)));
                }
                Some(item.into_super())
            }
            _ => None,
        }
    }

    /// Lists the items that pass the filter and the search.
    fn update(&self) {
        let ivars = self.ivars();
        let items = History::shared().items();
        let search = ivars.search.borrow().clone();
        let filter = ivars.filter.get();
        let shown: Vec<usize> = items
            .iter()
            .enumerate()
            .filter(|(_, item)| filter.includes(item) && (search.is_empty() || item.matches(&search)))
            .map(|(index, _)| index)
            .collect();
        let listing = Rc::new(Listing { items, shown, search });
        let previous = ivars.listing.replace(listing.clone());

        let clear_item = ivars.clear_item.borrow().clone();
        if let Some(clear_item) = clear_item {
            clear_item.setEnabled(!listing.items.is_empty());
        }
        let is_empty = listing.shown.is_empty();
        if is_empty {
            ivars.empty.describe(listing.items.is_empty());
        }
        ivars.empty.view.setHidden(!is_empty);
        ivars.scroll.setHidden(is_empty);

        if previous.ids().eq(listing.ids()) {
            // The same cards with other content: those on screen keep their pictures and buttons.
            for position in 0..listing.shown.len() {
                let Some(cell) = ivars.collection.itemAtIndex(position) else { continue };
                if let (Some(cell), Some(item)) = (cell.downcast_ref::<HistoryCell>(), listing.get(position)) {
                    cell.refresh(item, &listing.search);
                }
            }
            return;
        }
        let position = if previous.shown.is_empty() { TOP } else { ivars.scroll.contentView().bounds().origin };
        ivars.collection.reloadData();
        self.scroll_to(position);
        // Another card may have moved under a pointer that stays where it is, which AppKit doesn't report.
        if !is_pointer_over(&ivars.window) {
            return;
        }
        for cell in ivars.collection.visibleItems() {
            if let Some(card) = cell.downcast_ref::<HistoryCell>().and_then(|cell| cell.ivars().get()) {
                card.set_hovering(card.is_under_pointer());
            }
        }
    }

    /// Scrolls to `position`, or as close to it as the content allows.
    fn scroll_to(&self, position: CGPoint) {
        let ivars = self.ivars();
        // The size of the content follows from the layout.
        ivars.scroll.layoutSubtreeIfNeeded();
        let clip = ivars.scroll.contentView();
        let allowed = clip.constrainBoundsRect(CGRect::new(position, clip.bounds().size));
        clip.scrollToPoint(allowed.origin);
        ivars.scroll.reflectScrolledClipView(&clip);
    }
}

/// Whether the pointer is on `window`, and not on another one in front of it.
fn is_pointer_over(window: &NSWindow) -> bool {
    let front = NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(NSEvent::mouseLocation(), 0, window.mtm());
    window.isVisible() && front == window.windowNumber()
}

fn make_window(mtm: MainThreadMarker) -> Retained<NSWindow> {
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable
        | NSWindowStyleMask::FullSizeContentView;
    // SAFETY: the arguments have the declared types, and the window is not released when it closes.
    let window = unsafe {
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            rect(0.0, 0.0, 860.0, 600.0),
            style,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setReleasedWhenClosed(false);
        window
    };
    window.setTitle(ns_string!("Capture History"));
    window.setToolbarStyle(NSWindowToolbarStyle::Unified);
    window.setMinSize(CGSize::new(520.0, 360.0));
    window
}

fn toolbar_items() -> Retained<NSArray<NSToolbarItemIdentifier>> {
    // SAFETY: the constant is immutable.
    let space = unsafe { NSToolbarFlexibleSpaceItemIdentifier };
    NSArray::from_slice(&[
        space,
        ns_string!(FILTER_ITEM),
        space,
        ns_string!(FOLDER_ITEM),
        ns_string!(CLEAR_ITEM),
        ns_string!(SEARCH_ITEM),
    ])
}

fn icon_item(
    mtm: MainThreadMarker,
    identifier: &NSToolbarItemIdentifier,
    symbol: &str,
    title: &str,
    help: &str,
) -> Retained<NSToolbarItem> {
    let item = NSToolbarItem::initWithItemIdentifier(NSToolbarItem::alloc(mtm), identifier);
    let title = NSString::from_str(title);
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(symbol), Some(&title));
    item.setImage(image.as_deref());
    item.setLabel(&title);
    item.setToolTip(Some(&NSString::from_str(help)));
    item.setBordered(true);
    item
}

fn activate(constraints: &[Retained<NSLayoutConstraint>]) {
    NSLayoutConstraint::activateConstraints(&NSArray::from_retained_slice(constraints));
}

/// Shown instead of the grid when there is nothing to list.
struct EmptyState {
    view: Retained<NSView>,
    title: Retained<NSTextField>,
    description: Retained<NSTextField>,
}

impl EmptyState {
    fn new(mtm: MainThreadMarker) -> Self {
        const WIDTH: f64 = 340.0;
        let icon = symbol(mtm, "photo.on.rectangle.angled", 36.0, Weight::Regular, Ink::Secondary);
        icon.setContentTintColor(Some(&NSColor::tertiaryLabelColor()));
        let title = label(mtm, "", Font::system(15.0, Weight::Bold), Ink::Secondary);
        let description = wrapping_label(mtm, "", Font::system(15.0, Weight::Regular), Ink::Secondary, WIDTH, 0);
        description.setAlignment(NSTextAlignment::Center);

        let view = NSView::new(mtm);
        fix_size(&view, Some(WIDTH), None);
        view.addSubview(&icon);
        view.addSubview(&title);
        view.addSubview(&description);
        let center = view.centerXAnchor();
        // The icon is placed by its center, because a symbol's alignment rectangle is smaller than the drawing.
        activate(&[
            icon.centerXAnchor().constraintEqualToAnchor(&center),
            icon.centerYAnchor().constraintEqualToAnchor_constant(&view.topAnchor(), 22.0),
            title.centerXAnchor().constraintEqualToAnchor(&center),
            title.topAnchor().constraintEqualToAnchor_constant(&icon.centerYAnchor(), 46.0),
            description.centerXAnchor().constraintEqualToAnchor(&center),
            description.topAnchor().constraintEqualToAnchor_constant(&title.bottomAnchor(), 6.0),
            description.bottomAnchor().constraintEqualToAnchor(&view.bottomAnchor()),
        ]);
        EmptyState { view, title, description }
    }

    fn describe(&self, no_history: bool) {
        let (title, description) = if no_history {
            (
                ns_string!("No Captures Yet"),
                ns_string!("Screenshots and recordings you save with ShareMac appear here."),
            )
        } else {
            (ns_string!("No Matches"), ns_string!("Try a different search."))
        };
        self.title.setStringValue(title);
        self.description.setStringValue(description);
    }
}

struct GridScrollViewIvars {
    layout: Retained<NSCollectionViewFlowLayout>,
    /// The width the grid is laid out for.
    width: Cell<f64>,
}

define_class!(
    /// Fits the columns of the grid to its width.
    // SAFETY: NSScrollView has no subclassing requirements beyond those met here; GridScrollView does not implement
    // Drop.
    #[unsafe(super(NSScrollView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = GridScrollViewIvars]
    struct GridScrollView;

    impl GridScrollView {
        #[unsafe(method(tile))]
        fn tile_grid(&self) {
            // SAFETY: calls the overridden method with its own signature.
            let _: () = unsafe { msg_send![super(self), tile] };
            // AppKit also tiles while it sets the view up.
            if self.documentView().is_none() {
                return;
            }
            let ivars = self.ivars();
            let width = self.contentSize().width;
            if ivars.width.replace(width) == width {
                return;
            }
            let (card_width, side) = grid_metrics(width);
            ivars.layout.setItemSize(CGSize::new(card_width, CARD_HEIGHT));
            ivars.layout.setSectionInset(NSEdgeInsets {
                top: GRID_INSET,
                left: side,
                bottom: GRID_INSET,
                right: side,
            });
            ivars.layout.invalidateLayout();
        }
    }
);

impl GridScrollView {
    fn new(mtm: MainThreadMarker, layout: Retained<NSCollectionViewFlowLayout>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(GridScrollViewIvars { layout, width: Cell::new(-1.0) });
        // SAFETY: `init` is NSScrollView's initializer.
        unsafe { msg_send![super(this), init] }
    }
}

/// The width of a card and the inset at either side, for a grid of `width`: as many columns as fit, centered.
///
/// The cards, the spacing and the insets add up to exactly `width`, so the flow layout has no space to distribute.
fn grid_metrics(width: f64) -> (f64, f64) {
    let columns = ((width - 2.0 * GRID_INSET + GRID_SPACING) / (MIN_CARD_WIDTH + GRID_SPACING)).floor().max(1.0);
    let gaps = GRID_SPACING * (columns - 1.0);
    let card = ((width - 2.0 * GRID_INSET - gaps) / columns).min(MAX_CARD_WIDTH).floor().max(1.0);
    (card, ((width - gaps - columns * card) / 2.0).max(0.0))
}

define_class!(
    /// A reusable card in the grid.
    // SAFETY: the designated initializer and `loadView` are overridden as NSViewController requires; HistoryCell does
    // not implement Drop.
    #[unsafe(super(NSCollectionViewItem))]
    #[thread_kind = MainThreadOnly]
    #[ivars = OnceCell<Rc<Card>>]
    struct HistoryCell;

    impl HistoryCell {
        // The collection view creates its items with `init`, which ends up here.
        #[unsafe(method_id(initWithNibName:bundle:))]
        fn init_with_nib(this: Allocated<Self>, name: Option<&NSNibName>, bundle: Option<&NSBundle>) -> Retained<Self> {
            let this = this.set_ivars(OnceCell::new());
            // SAFETY: calls the overridden initializer with its own signature.
            unsafe { msg_send![super(this), initWithNibName: name, bundle: bundle] }
        }

        #[unsafe(method(loadView))]
        fn load_view(&self) {
            let mtm = self.mtm();
            // The collection view sets the real width; this one leaves room for the content until then.
            let frame = rect(0.0, 0.0, MIN_CARD_WIDTH, CARD_HEIGHT);
            let root = NSView::initWithFrame(NSView::alloc(mtm), frame);
            let card = self.ivars().get_or_init(|| Card::new(mtm));
            fill(&root, &card.drag_view(mtm), Insets::default());
            self.setView(&root);
        }
    }
);

impl HistoryCell {
    /// Shows `item` in a cell that may have shown another one before.
    fn show(&self, item: &HistoryItem, search: &str) {
        self.loadViewIfNeeded();
        if let Some(card) = self.ivars().get() {
            card.remove_buttons();
            card.show(item, search);
        }
    }

    /// Shows the new state of the item that is already in the cell.
    fn refresh(&self, item: &HistoryItem, search: &str) {
        if let Some(card) = self.ivars().get() {
            card.show(item, search);
        }
    }
}

/// The item in a card.
struct Shown {
    item: HistoryItem,
    /// The search the item was found with.
    search: String,
    /// An upload can outlive its local copy; the file actions only make sense while that is there.
    has_file: bool,
}

struct Card {
    body: Retained<NSView>,
    /// The rounded area the thumbnail is in.
    picture: Retained<NSView>,
    thumbnail: RefCell<Option<Retained<NSView>>>,
    placeholder: Retained<NSView>,
    play_symbol: Retained<NSImageView>,
    link_symbol: Retained<NSImageView>,
    title: Retained<NSTextField>,
    details: Retained<NSTextField>,
    snippet_row: Retained<NSStackView>,
    snippet: Retained<NSTextField>,
    source: Retained<NSTextField>,
    /// Exists while the pointer is over the card.
    buttons: RefCell<Option<Retained<NSView>>>,
    shown: RefCell<Option<Rc<Shown>>>,
}

impl Card {
    fn new(mtm: MainThreadMarker) -> Rc<Self> {
        let picture = NSView::new(mtm);
        picture.setWantsLayer(true);
        if let Some(layer) = picture.layer() {
            layer.setCornerRadius(12.0);
            // SAFETY: the constant is immutable.
            layer.setCornerCurve(unsafe { kCACornerCurveContinuous });
            layer.setMasksToBounds(true);
        }
        fix_size(&picture, None, Some(PICTURE_HEIGHT));
        let placeholder = make_placeholder(mtm);
        fill(&picture, &placeholder, Insets::default());
        let play_symbol = palette_symbol(
            mtm,
            "play.circle.fill",
            30.0,
            &NSColor::whiteColor(),
            &NSColor::blackColor().colorWithAlphaComponent(0.4),
        );

        let link_symbol = symbol(mtm, "link", 10.0, Weight::Semibold, Ink::Tint);
        link_symbol.setToolTip(Some(ns_string!("Uploaded")));
        let title = path_label(mtm, "", Font::system(12.0, Weight::Medium), Ink::Primary);
        let title_row = hstack(mtm, 4.0, &[&link_symbol, &title]);
        let details = label(mtm, "", Font::SUBHEADLINE, Ink::Secondary);
        let snippet_symbol = symbol(mtm, "text.magnifyingglass", 11.0, Weight::Regular, Ink::Secondary);
        let snippet = label(mtm, "", Font::SUBHEADLINE, Ink::Secondary);
        let snippet_row = hstack(mtm, 6.0, &[&snippet_symbol, &snippet]);
        let source = path_label(mtm, "", Font::SUBHEADLINE, Ink::Secondary);
        let text = vstack(mtm, 2.0, HAlign::Leading, &[&title_row, &details, &snippet_row, &source]);

        let body = NSView::new(mtm);
        body.setTranslatesAutoresizingMaskIntoConstraints(false);
        body.addSubview(&picture);
        body.addSubview(&play_symbol);
        body.addSubview(&text);
        let (leading, trailing) = (body.leadingAnchor(), body.trailingAnchor());
        let text_inset = CARD_PADDING + 4.0;
        activate(&[
            picture.topAnchor().constraintEqualToAnchor_constant(&body.topAnchor(), CARD_PADDING),
            picture.leadingAnchor().constraintEqualToAnchor_constant(&leading, CARD_PADDING),
            picture.trailingAnchor().constraintEqualToAnchor_constant(&trailing, -CARD_PADDING),
            play_symbol.centerXAnchor().constraintEqualToAnchor(&picture.centerXAnchor()),
            play_symbol.centerYAnchor().constraintEqualToAnchor(&picture.centerYAnchor()),
            text.topAnchor().constraintEqualToAnchor_constant(&picture.bottomAnchor(), CARD_PADDING),
            text.leadingAnchor().constraintEqualToAnchor_constant(&leading, text_inset),
            text.trailingAnchor().constraintEqualToAnchor_constant(&trailing, -text_inset),
        ]);

        Rc::new(Card {
            body,
            picture,
            thumbnail: RefCell::new(None),
            placeholder,
            play_symbol,
            link_symbol,
            title,
            details,
            snippet_row,
            snippet,
            source,
            buttons: RefCell::new(None),
            shown: RefCell::new(None),
        })
    }

    /// The card on its glass background, with the mouse actions of whatever item it shows.
    fn drag_view(self: &Rc<Self>, mtm: MainThreadMarker) -> Retained<DragView> {
        let surface = glass(mtm, &self.body, Corner::Radius(18.0), None);
        let card = Rc::downgrade(self);
        let shown = Rc::new(move || card.upgrade().and_then(|card| card.shown.borrow().clone()));
        let writer = {
            let shown = shown.clone();
            Rc::new(move || shown()?.pasteboard_writer())
        };
        let open: Action = {
            let shown = shown.clone();
            Rc::new(move || {
                if let Some(shown) = shown() {
                    shown.open();
                }
            })
        };
        let menu = Rc::new(move || match shown() {
            Some(shown) => context_menu(mtm, &shown),
            None => NSMenu::new(mtm),
        });
        let view = DragView::new(mtm, &surface, writer, None, Some(open), Some(menu));
        let card = Rc::downgrade(self);
        view.set_on_hover(move |inside| {
            if let Some(card) = card.upgrade() {
                card.set_hovering(inside);
            }
        });
        view
    }

    fn show(&self, item: &HistoryItem, search: &str) {
        let mtm = self.body.mtm();
        let shown = Rc::new(Shown { item: item.clone(), search: search.to_owned(), has_file: item.exists() });
        let previous = self.shown.replace(Some(shown.clone()));
        let has_file = shown.has_file;
        let same_picture = previous.as_ref().is_some_and(|old| old.has_file == has_file && old.item.path == item.path);
        if !same_picture {
            let old = self.thumbnail.take();
            if let Some(old) = old {
                old.removeFromSuperview();
            }
            if has_file {
                let view = thumbnail::view(mtm, &item.file(), CGSize::new(240.0, PICTURE_HEIGHT));
                fill(&self.picture, &view, Insets::default());
                self.thumbnail.replace(Some(view));
            }
            self.placeholder.setHidden(has_file);
        }
        self.play_symbol.setHidden(!(has_file && item.kind == HistoryKind::Video));

        self.link_symbol.setHidden(item.remote_url.is_none());
        self.title.setStringValue(&NSString::from_str(&item.title()));
        self.details.setStringValue(&NSString::from_str(&details(item)));
        let snippet = item.text_snippet(search);
        let source = if snippet.is_none() { item.source() } else { None };
        self.snippet_row.setHidden(snippet.is_none());
        self.source.setHidden(source.is_none());
        if let Some(snippet) = snippet {
            self.snippet.setStringValue(&NSString::from_str(&snippet));
        } else if let Some(source) = source {
            self.source.setStringValue(&NSString::from_str(&source));
        }

        // Buttons under the pointer act on the item as it was when they were made.
        let is_changed = previous.is_none_or(|old| old.has_file != has_file || old.item != *item);
        if is_changed && self.remove_buttons() {
            self.add_buttons(&shown);
        }
    }

    fn is_under_pointer(&self) -> bool {
        let Some(window) = self.body.window() else { return false };
        let point = self.body.convertPoint_fromView(window.mouseLocationOutsideOfEventStream(), None);
        self.body.mouse_inRect(point, self.body.visibleRect())
    }

    fn set_hovering(&self, hovering: bool) {
        // The file may have been deleted, or put back, outside the app.
        let outdated = self.shown.borrow().clone().filter(|shown| shown.has_file != shown.item.exists());
        if let Some(shown) = outdated {
            self.show(&shown.item, &shown.search);
        }
        if hovering {
            let shown = self.shown.borrow().clone();
            let has_buttons = self.buttons.borrow().is_some();
            if let Some(shown) = shown
                && !has_buttons
            {
                let buttons = self.add_buttons(&shown);
                buttons.setAlphaValue(0.0);
                fade(&buttons, true, None);
            }
            return;
        }
        let buttons = self.buttons.take();
        if let Some(buttons) = buttons {
            let leaving = buttons.clone();
            let done = RcBlock::new(move || leaving.removeFromSuperview());
            fade(&buttons, false, Some(&done));
        }
    }

    fn add_buttons(&self, shown: &Rc<Shown>) -> Retained<NSView> {
        let view = hover_buttons(self.body.mtm(), shown);
        self.body.addSubview(&view);
        activate(&[
            view.centerXAnchor().constraintEqualToAnchor(&self.picture.centerXAnchor()),
            view.bottomAnchor().constraintEqualToAnchor_constant(&self.picture.bottomAnchor(), -8.0),
        ]);
        self.buttons.replace(Some(view.clone()));
        view
    }

    /// Returns whether there were any.
    fn remove_buttons(&self) -> bool {
        let buttons = self.buttons.take();
        if let Some(buttons) = &buttons {
            buttons.removeFromSuperview();
        }
        buttons.is_some()
    }
}

/// Stands in for the thumbnail of an upload without a local file.
fn make_placeholder(mtm: MainThreadMarker) -> Retained<NSView> {
    let background = NSBox::new(mtm);
    background.setBoxType(NSBoxType::Custom);
    background.setTitlePosition(NSTitlePosition::NoTitle);
    background.setBorderWidth(0.0);
    background.setFillColor(&NSColor::quaternaryLabelColor());
    let cloud = symbol(mtm, "icloud", 30.0, Weight::Regular, Ink::Secondary);
    let view = NSView::new(mtm);
    fill(&view, &background, Insets::default());
    view.addSubview(&cloud);
    activate(&[
        cloud.centerXAnchor().constraintEqualToAnchor(&view.centerXAnchor()),
        cloud.centerYAnchor().constraintEqualToAnchor(&view.centerYAnchor()),
    ]);
    view
}

/// Fades the buttons in while they grow to their size, or the other way around.
fn fade(view: &NSView, appears: bool, then: Option<&DynBlock<dyn Fn()>>) {
    const DURATION: f64 = 0.15;
    const SMALL: f64 = 0.95;

    // SAFETY: the constant is immutable.
    let ease_out = CAMediaTimingFunction::functionWithName(unsafe { kCAMediaTimingFunctionEaseOut });
    NSAnimationContext::beginGrouping();
    let context = NSAnimationContext::currentContext();
    context.setDuration(DURATION);
    context.setTimingFunction(Some(&ease_out));
    if then.is_some() {
        context.setCompletionHandler(then);
    }
    view.animator().setAlphaValue(if appears { 1.0 } else { 0.0 });
    NSAnimationContext::endGrouping();

    view.setWantsLayer(true);
    // SAFETY: the superview is retained right away.
    if let Some(card) = unsafe { view.superview() } {
        card.layoutSubtreeIfNeeded();
    }
    let Some(layer) = view.layer() else { return };
    let size = view.bounds().size;
    // The layer of a view scales around its corner; the offset makes that its center.
    let offset = (1.0 - SMALL) / 2.0;
    let small = CATransform3D::new_scale(SMALL, SMALL, 1.0).concat(CATransform3D::new_translation(
        size.width * offset,
        size.height * offset,
        0.0,
    ));
    let full = CATransform3D::new_scale(1.0, 1.0, 1.0);
    let (from, to) = if appears { (small, full) } else { (full, small) };
    let scale = CABasicAnimation::animationWithKeyPath(Some(ns_string!("transform")));
    scale.setDuration(DURATION);
    scale.setTimingFunction(Some(&ease_out));
    // SAFETY: the key path takes transforms, and the constant is immutable.
    unsafe {
        scale.setFromValue(Some(&NSValue::valueWithCATransform3D(from)));
        scale.setToValue(Some(&NSValue::valueWithCATransform3D(to)));
        // Disappearing buttons stay small until they are removed.
        scale.setFillMode(kCAFillModeForwards);
    }
    scale.setRemovedOnCompletion(appears);
    layer.addAnimation_forKey(&scale, Some(ns_string!("scale")));
}

/// "Dec 22, 2025 at 1:40 PM · 800×600"
fn details(item: &HistoryItem) -> String {
    // Not kept, because the region, time zone and 24-hour setting can change while the app runs.
    let formatter = NSDateFormatter::new();
    // The medium date style has no month name in some languages.
    formatter.setLocalizedDateFormatFromTemplate(ns_string!("yMMMdjmm"));
    let date = formatter.stringFromDate(&NSDate::dateWithTimeIntervalSince1970(item.date));
    if item.width > 0 { format!("{date} · {}×{}", item.width, item.height) } else { date.to_string() }
}

/// Runs `f` on the item as it is now, whatever the card shows when the user gets to it.
fn action(shown: &Rc<Shown>, f: impl Fn(&Shown) + 'static) -> Action {
    let shown = shown.clone();
    Rc::new(move || f(&shown))
}

fn hover_buttons(mtm: MainThreadMarker, shown: &Rc<Shown>) -> Retained<NSView> {
    let make = |symbol: &'static str, help: &str, f: fn(&Shown)| {
        let spec = ButtonSpec {
            font: Font::system(12.0, Weight::Semibold),
            label_size: Some((18.0, 18.0)),
            ..ButtonSpec::icon(symbol, help, ButtonStyle::Glass, action(shown, f))
        };
        button(mtm, spec)
    };
    let mut buttons = Vec::with_capacity(5);
    if shown.has_file {
        if shown.item.kind == HistoryKind::Image {
            buttons.push(make("doc.on.doc", "Copy", Shown::copy_image));
            buttons.push(make("pencil.and.scribble", "Annotate", Shown::annotate));
            buttons.push(make("pin", "Pin to Screen", Shown::pin));
        } else {
            buttons.push(make("play.fill", "Open", Shown::open));
        }
    }
    if shown.item.remote_url.is_some() {
        buttons.push(make("link", "Copy Link", Shown::copy_link));
    } else {
        buttons.push(make("folder", "Show in Finder", Shown::reveal));
    }
    if shown.has_file {
        buttons.push(make("trash", "Move to Trash", Shown::trash));
    } else {
        buttons.push(make("trash", "Remove from History", Shown::remove));
    }
    let views: Vec<&NSView> = buttons
        .iter()
        .map(|button| {
            let view: &NSView = button;
            view
        })
        .collect();
    container(mtm, &hstack(mtm, 6.0, &views), 6.0)
}

fn context_menu(mtm: MainThreadMarker, shown: &Rc<Shown>) -> Retained<NSMenu> {
    let menu = NSMenu::new(mtm);
    let add = |title: &str, f: fn(&Shown)| menu.addItem(&menu_item(mtm, title, None, action(shown, f)));
    let item = &shown.item;

    add("Open", Shown::open);
    if shown.has_file {
        if item.kind == HistoryKind::Image {
            add("Annotate", Shown::annotate);
            add("Copy Image", Shown::copy_image);
            add("Pin to Screen", Shown::pin);
        }
        add("Copy File", Shown::copy_file);
        add("Show in Finder", Shown::reveal);
    }
    if item.text.is_some() {
        add("Copy Recognized Text", Shown::copy_text);
    }

    if item.remote_url.is_some() || shown.has_file {
        menu.addItem(&NSMenuItem::separatorItem(mtm));
    }
    if let Some(link) = &item.remote_url {
        add("Copy Link", Shown::copy_link);
        if files::web_url(link).is_some() {
            add("Open Link", Shown::open_link);
        }
        if item.deletion_url.as_deref().and_then(files::web_url).is_some() {
            add("Open Deletion Link", Shown::open_deletion_link);
        }
    }
    if shown.has_file {
        add(if item.remote_url.is_none() { "Upload" } else { "Upload Again" }, Shown::upload);
    }

    menu.addItem(&NSMenuItem::separatorItem(mtm));
    add("Remove from History", Shown::remove);
    if shown.has_file {
        add("Move to Trash", Shown::trash);
    }
    menu
}

impl Shown {
    /// The file, or the link when there is no local copy.
    fn pasteboard_writer(&self) -> Option<Retained<ProtocolObject<dyn NSPasteboardWriting>>> {
        if self.has_file {
            return Some(file_writer(&self.item.file()));
        }
        self.item.remote_url.as_deref().map(|link| ProtocolObject::from_retained(NSString::from_str(link)))
    }

    /// Opens the file, or the link when there is no local copy.
    fn open(&self) {
        if self.item.exists() {
            files::open_file(&self.item.file());
        } else {
            self.open_link();
        }
    }

    fn open_link(&self) {
        open_web(self.item.remote_url.as_deref());
    }

    fn open_deletion_link(&self) {
        open_web(self.item.deletion_url.as_deref());
    }

    fn copy_link(&self) {
        if let Some(link) = &self.item.remote_url {
            clipboard::copy_text(link);
            hud::show("Link copied", "link", HudOptions::default());
        }
    }

    fn copy_image(&self) {
        if let Some((image, scale)) = export::load(&self.item.file()) {
            clipboard::copy_image(&image, scale);
            hud::show("Copied to clipboard", "doc.on.clipboard", HudOptions::default());
        }
    }

    fn copy_file(&self) {
        clipboard::copy_file(&self.item.file());
    }

    fn copy_text(&self) {
        if let Some(text) = &self.item.text {
            clipboard::copy_text(text);
        }
    }

    fn annotate(&self) {
        services::open_in_editor(&self.item.file());
    }

    fn pin(&self) {
        if let Some((image, scale)) = export::load(&self.item.file()) {
            pin::show(image, scale, None);
        }
    }

    fn reveal(&self) {
        files::reveal(&self.item.file());
    }

    fn upload(&self) {
        Uploads::shared().upload_files(vec![self.item.file()], true, None);
    }

    fn remove(&self) {
        History::shared().remove(self.item.id, false);
    }

    fn trash(&self) {
        History::shared().remove(self.item.id, true);
    }
}

fn open_web(link: Option<&str>) {
    if let Some(url) = link.and_then(files::web_url) {
        files::open_url(&url);
    }
}
