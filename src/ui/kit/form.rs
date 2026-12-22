//! Settings forms: titled groups of rows, as SwiftUI's grouped `Form` draws them.

use std::cell::{Cell, RefCell};
use std::ops::RangeInclusive;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::{NSObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSBorderType, NSColor, NSControl, NSControlSize, NSControlStateValueOff, NSControlStateValueOn,
    NSControlTextEditingDelegate, NSFocusRingType, NSImageView, NSPopUpButton, NSScrollElasticity, NSScrollView,
    NSSecureTextField, NSSegmentSwitchTracking, NSSegmentedControl, NSSlider, NSStackView, NSSwitch, NSTextAlignment,
    NSTextField, NSTextFieldDelegate, NSTextView, NSView,
};
use objc2_foundation::{NSNotification, NSObjectProtocol, NSString, ns_string};

use super::controls::{
    ActionTarget, Design, Font, HAlign, Ink, Insets, Weight, activate, fill, fix_size, flowing_label, hstack,
    keep_for_event, label, padded, path_label, plain_view, symbol, vstack, with_priority,
};
use super::glass::{Corner, FillView};
use super::{Action, Binding};
use crate::platform::{CGRect, mtm};

/// The space around the sections, and between them.
const MARGIN: f64 = 20.0;
/// The space between the content of a row and the sides of its box.
const ROW_INSET: f64 = 10.0;
const ROW_HEIGHT: f64 = 36.0;

type Check = Box<dyn Fn() -> bool>;

/// A scrolling column of sections. Owners call `refresh` when the state behind it changes.
pub struct Form {
    scroll: Retained<NSScrollView>,
    sections: Vec<MountedSection>,
}

impl Form {
    pub fn new(mtm: MainThreadMarker, sections: Vec<Section>) -> Rc<Form> {
        let sections: Vec<MountedSection> = sections.into_iter().map(|section| section.mount(mtm)).collect();
        let column = vstack(mtm, MARGIN, HAlign::Leading, &[]);
        for section in &sections {
            append_full_width(&column, &section.view);
        }
        let document = Document::new(mtm);
        fill(&document, &column, Insets::all(MARGIN));

        let scroll = NSScrollView::new(mtm);
        scroll.setTranslatesAutoresizingMaskIntoConstraints(false);
        scroll.setDrawsBackground(false);
        scroll.setBorderType(NSBorderType::NoBorder);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setHorizontalScrollElasticity(NSScrollElasticity::None);
        scroll.setDocumentView(Some(&document));
        let clip = scroll.contentView();
        activate(&[
            document.leadingAnchor().constraintEqualToAnchor(&clip.leadingAnchor()),
            document.trailingAnchor().constraintEqualToAnchor(&clip.trailingAnchor()),
            document.topAnchor().constraintEqualToAnchor(&clip.topAnchor()),
        ]);

        let form = Form { scroll, sections };
        form.refresh();
        Rc::new(form)
    }

    /// The scroll view to put into a window.
    pub fn view(&self) -> Retained<NSView> {
        self.scroll.clone().into_super()
    }

    /// Brings values, subtitles, visibility and enabled states up to date. A text field that is being edited keeps
    /// what the user typed. Dynamic sections are rebuilt when their keys changed.
    pub fn refresh(&self) {
        for section in &self.sections {
            section.refresh();
        }
    }
}

define_class!(
    /// The scrolled content; flipped, so that it starts at the top.
    // SAFETY: NSView has no subclassing requirements beyond those met here; Document does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    struct Document;

    impl Document {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

impl Document {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: `init` is NSView's initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.setTranslatesAutoresizingMaskIntoConstraints(false);
        this
    }
}

pub struct Section {
    header: String,
    footer: String,
    visible: Option<Check>,
    rows: Rows,
}

enum Rows {
    Fixed(Vec<Row>),
    Dynamic(DynamicRows),
}

struct DynamicRows {
    keys: Box<dyn Fn() -> Vec<String>>,
    build: Box<dyn Fn(MainThreadMarker) -> Vec<Row>>,
}

impl Section {
    /// An untitled section when `header` is empty.
    pub fn new(header: &str, rows: Vec<Row>) -> Self {
        Section { header: header.to_owned(), footer: String::new(), visible: None, rows: Rows::Fixed(rows) }
    }

    /// A section whose rows come and go: `rows` is called again whenever `keys` gives a different list.
    pub fn dynamic(
        header: &str,
        keys: impl Fn() -> Vec<String> + 'static,
        rows: impl Fn(MainThreadMarker) -> Vec<Row> + 'static,
    ) -> Self {
        let rows = Rows::Dynamic(DynamicRows { keys: Box::new(keys), build: Box::new(rows) });
        Section { header: header.to_owned(), footer: String::new(), visible: None, rows }
    }

    /// A caption below the box.
    pub fn footer(self, text: &str) -> Self {
        Section { footer: text.to_owned(), ..self }
    }

    pub fn visible(self, f: impl Fn() -> bool + 'static) -> Self {
        Section { visible: Some(Box::new(f)), ..self }
    }

    fn mount(self, mtm: MainThreadMarker) -> MountedSection {
        let caption_insets = Insets::symmetric(ROW_INSET, 0.0);
        let view = vstack(mtm, 8.0, HAlign::Leading, &[]);
        if !self.header.is_empty() {
            let header = label(mtm, &self.header, Font::system(13.0, Weight::Semibold), Ink::Primary);
            append_full_width(&view, &padded(mtm, &header, caption_insets));
        }

        let card = plain_view(mtm);
        let background = FillView::new(mtm, NSColor::quaternarySystemFillColor(), Corner::Radius(10.0));
        fill(&card, &background, Insets::default());
        let list = vstack(mtm, 0.0, HAlign::Leading, &[]);
        fill(&card, &list, Insets::default());
        append_full_width(&view, &card);

        if !self.footer.is_empty() {
            let footer = flowing_label(mtm, &self.footer, Font::CAPTION, Ink::Secondary);
            append_full_width(&view, &padded(mtm, &footer, caption_insets));
        }

        let (rows, dynamic) = match self.rows {
            Rows::Fixed(rows) => (rows, None),
            Rows::Dynamic(dynamic) => (Vec::new(), Some(dynamic)),
        };
        let section = MountedSection {
            view,
            list,
            rows: RefCell::default(),
            keys: RefCell::default(),
            dynamic,
            visible: self.visible,
        };
        section.set_rows(mtm, rows);
        section
    }
}

/// Adds `child` to a vertical stack at the full width of the stack.
fn append_full_width(stack: &NSStackView, child: &NSView) {
    stack.addArrangedSubview(child);
    activate(&[child.widthAnchor().constraintEqualToAnchor(&stack.widthAnchor())]);
}

/// A section with its views.
struct MountedSection {
    view: Retained<NSStackView>,
    /// The rows inside the box.
    list: Retained<NSStackView>,
    rows: RefCell<Rc<Vec<MountedRow>>>,
    /// What `rows` was built for; `None` before the first time.
    keys: RefCell<Option<Vec<String>>>,
    dynamic: Option<DynamicRows>,
    visible: Option<Check>,
}

impl MountedSection {
    fn set_rows(&self, mtm: MainThreadMarker, rows: Vec<Row>) {
        let rows: Vec<MountedRow> = rows.into_iter().map(|row| row.mount(mtm)).collect();
        for row in &rows {
            append_full_width(&self.list, &row.view);
        }
        let old = self.rows.replace(Rc::new(rows));
        for row in old.iter() {
            row.view.removeFromSuperview();
        }
    }

    fn refresh(&self) {
        if let Some(dynamic) = &self.dynamic {
            let keys = (dynamic.keys)();
            let is_current = self.keys.borrow().as_ref() == Some(&keys);
            if !is_current {
                self.keys.replace(Some(keys));
                let mtm = mtm();
                self.set_rows(mtm, (dynamic.build)(mtm));
            }
        }
        let rows = self.rows.borrow().clone();
        let mut is_empty = true;
        for row in rows.iter() {
            if row.refresh() {
                // A line separates a row from the visible one above it.
                set_hidden(&row.separator, is_empty);
                is_empty = false;
            }
        }
        set_hidden(&self.view, is_empty || self.visible.as_ref().is_some_and(|visible| !visible()));
    }
}

pub struct Row {
    title: String,
    icon: Option<Retained<NSImageView>>,
    subtitle: Option<Box<dyn Fn() -> Option<String>>>,
    single_line_subtitle: bool,
    wraps_title: bool,
    content: Content,
    accessory: Option<Retained<NSView>>,
    /// Shows the bound value in the control.
    show_value: Option<Action>,
    /// The target or delegate of the control, which the control itself doesn't retain.
    _handler: Option<Retained<NSObject>>,
    visible: Option<Check>,
    enabled: Option<Check>,
    help: String,
    on_refresh: Vec<Box<dyn Fn()>>,
}

enum Content {
    /// At the end of the row, at its own size.
    Trailing(Retained<NSView>),
    /// Takes the space the title leaves.
    Field(Retained<NSTextField>),
    /// The whole row.
    Full(Retained<NSView>),
}

impl Row {
    pub fn toggle(title: &str, value: Binding<bool>) -> Self {
        let switch = NSSwitch::new(mtm());
        switch.setControlSize(NSControlSize::Small);
        let show: Action = {
            let (switch, value) = (switch.clone(), value.clone());
            Rc::new(move || {
                switch.setState(if value.get() { NSControlStateValueOn } else { NSControlStateValueOff });
            })
        };
        let changed = {
            let switch = switch.clone();
            move || value.set(switch.state() == NSControlStateValueOn)
        };
        Row::control(title, &switch, show, changed)
    }

    /// A pop-up menu. `options` is called on every refresh; the current value should be one of them.
    pub fn popup<T: PartialEq + Clone + 'static>(
        title: &str,
        options: impl Fn() -> Vec<(T, String)> + 'static,
        value: Binding<T>,
    ) -> Self {
        let mtm = mtm();
        let popup = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), CGRect::ZERO, false);
        popup.setBordered(false);
        // What the menu shows now.
        let shown: Rc<RefCell<Vec<(T, String)>>> = Rc::default();
        let show: Action = {
            let (popup, value, shown) = (popup.clone(), value.clone(), shown.clone());
            Rc::new(move || {
                let options = options();
                let selected = value.get();
                let index = options.iter().position(|(option, _)| *option == selected);
                let is_current = *shown.borrow() == options;
                if !is_current {
                    popup.removeAllItems();
                    for (_, title) in &options {
                        // Adding an item removes the one with the same title, so it gets its title afterwards.
                        popup.addItemWithTitle(ns_string!(""));
                        if let Some(item) = popup.lastItem() {
                            item.setTitle(&NSString::from_str(title));
                        }
                    }
                    shown.replace(options);
                }
                // -1 selects nothing.
                popup.selectItemAtIndex(index.map_or(-1, |index| index as isize));
                if !is_current {
                    popup.invalidateIntrinsicContentSize();
                }
            })
        };
        let changed = {
            let popup = popup.clone();
            move || {
                let index = usize::try_from(popup.indexOfSelectedItem()).ok();
                let chosen = index.and_then(|index| shown.borrow().get(index).map(|(option, _)| option.clone()));
                if let Some(chosen) = chosen {
                    value.set(chosen);
                }
            }
        };
        Row::control(title, &popup, show, changed)
    }

    pub fn segmented<T: PartialEq + Clone + 'static>(
        title: &str,
        options: Vec<(T, String)>,
        value: Binding<T>,
    ) -> Self {
        let control = NSSegmentedControl::new(mtm());
        control.setTrackingMode(NSSegmentSwitchTracking::SelectOne);
        control.setSegmentCount(options.len() as isize);
        let mut choices = Vec::with_capacity(options.len());
        for (index, (choice, title)) in options.into_iter().enumerate() {
            control.setLabel_forSegment(&NSString::from_str(&title), index as isize);
            choices.push(choice);
        }
        let choices: Rc<[T]> = choices.into();
        let show: Action = {
            let (control, value, choices) = (control.clone(), value.clone(), choices.clone());
            Rc::new(move || {
                let selected = value.get();
                let index = choices.iter().position(|choice| *choice == selected);
                control.setSelectedSegment(index.map_or(-1, |index| index as isize));
            })
        };
        let changed = {
            let control = control.clone();
            move || {
                let index = usize::try_from(control.selectedSegment()).ok();
                if let Some(choice) = index.and_then(|index| choices.get(index)) {
                    value.set(choice.clone());
                }
            }
        };
        Row::control(title, &control, show, changed)
    }

    pub fn slider(title: &str, range: RangeInclusive<f64>, value: Binding<f64>) -> Self {
        let slider = NSSlider::new(mtm());
        slider.setMinValue(*range.start());
        slider.setMaxValue(*range.end());
        slider.setContinuous(true);
        fix_size(&slider, Some(200.0), None);
        let show: Action = {
            let (slider, value) = (slider.clone(), value.clone());
            Rc::new(move || slider.setDoubleValue(value.get()))
        };
        let changed = {
            let slider = slider.clone();
            move || value.set(slider.doubleValue())
        };
        Row::control(title, &slider, show, changed)
    }

    /// A text field that reports every keystroke.
    pub fn text(title: &str, prompt: &str, value: Binding<String>) -> Self {
        Row::field(title, NSTextField::new(mtm()), prompt, value)
    }

    pub fn secure_text(title: &str, value: Binding<String>) -> Self {
        Row::field(title, NSSecureTextField::new(mtm()).into_super(), "", value)
    }

    /// A title with any view at the end of the row.
    pub fn info(title: &str, trailing: &NSView) -> Self {
        Row::with_content(title, Content::Trailing(trailing.retain()))
    }

    /// A row that is just `content`, across the whole width.
    pub fn custom(content: &NSView) -> Self {
        Row::with_content("", Content::Full(content.retain()))
    }

    /// Secondary text below the title; none while `f` gives `None`.
    pub fn subtitle(self, f: impl Fn() -> Option<String> + 'static) -> Self {
        Row { subtitle: Some(Box::new(f)), ..self }
    }

    /// Keeps the subtitle on one line, truncated in the middle.
    pub fn subtitle_single_line(self) -> Self {
        Row { single_line_subtitle: true, ..self }
    }

    /// Continues a long title on the next line, for titles the user chooses.
    pub fn wrapping_title(self) -> Self {
        Row { wraps_title: true, ..self }
    }

    /// An SF Symbol before the title.
    pub fn symbol(self, name: &str) -> Self {
        Row { icon: Some(symbol(mtm(), name, 13.0, Weight::Regular, Ink::Primary)), ..self }
    }

    /// Keeps macOS from correcting what is typed into a text row, for commands, codes and addresses.
    pub fn no_autocorrection(self) -> Self {
        let delegate = self._handler.as_ref().and_then(|handler| handler.downcast_ref::<TextDelegate>());
        if let Some(delegate) = delegate {
            delegate.ivars().takes_text_as_typed.set(true);
        }
        self
    }

    /// The prompt of a text row, when it changes.
    pub fn live_prompt(self, prompt: impl Fn() -> &'static str + 'static) -> Self {
        let Content::Field(field) = &self.content else { return self };
        let field = field.clone();
        self.on_refresh(move || field.setPlaceholderString(Some(&NSString::from_str(prompt()))))
    }

    /// Any view after the control of a text row.
    pub fn accessory(self, view: &NSView) -> Self {
        Row { accessory: Some(view.retain()), ..self }
    }

    /// Shows the text of a text row in a monospaced font.
    pub fn monospaced(self) -> Self {
        if let Content::Field(field) = &self.content {
            field.setFont(Some(&Font::BODY.design(Design::Monospaced).ns()));
        }
        self
    }

    pub fn visible(self, f: impl Fn() -> bool + 'static) -> Self {
        Row { visible: Some(Box::new(f)), ..self }
    }

    pub fn enabled(self, f: impl Fn() -> bool + 'static) -> Self {
        Row { enabled: Some(Box::new(f)), ..self }
    }

    pub fn help(self, text: &str) -> Self {
        Row { help: text.to_owned(), ..self }
    }

    /// Called on every refresh, for rows that own custom views.
    pub fn on_refresh(mut self, f: impl Fn() + 'static) -> Self {
        self.on_refresh.push(Box::new(f));
        self
    }

    fn with_content(title: &str, content: Content) -> Self {
        Row {
            title: title.to_owned(),
            icon: None,
            subtitle: None,
            single_line_subtitle: false,
            wraps_title: false,
            content,
            accessory: None,
            show_value: None,
            _handler: None,
            visible: None,
            enabled: None,
            help: String::new(),
            on_refresh: Vec::new(),
        }
    }

    /// A row for a control that calls `changed` when the user changed it, and `show` to display the bound value.
    fn control(title: &str, control: &NSControl, show: Action, changed: impl Fn() + 'static) -> Self {
        let show_again = show.clone();
        let target = ActionTarget::attach(
            control.mtm(),
            control,
            Rc::new(move || {
                changed();
                // The setter may have settled on another value.
                show_again();
            }),
        );
        control.setAccessibilityLabel(Some(&NSString::from_str(title)));
        let view: &NSView = control;
        Row {
            show_value: Some(show),
            _handler: Some(target.into_super()),
            ..Row::with_content(title, Content::Trailing(view.retain()))
        }
    }

    fn field(title: &str, field: Retained<NSTextField>, prompt: &str, value: Binding<String>) -> Self {
        let mtm = mtm();
        field.setBezeled(false);
        field.setBordered(false);
        field.setDrawsBackground(false);
        field.setFocusRingType(NSFocusRingType::None);
        field.setAlignment(NSTextAlignment::Right);
        field.setAutomaticTextCompletionEnabled(false);
        field.setUsesSingleLineMode(true);
        if let Some(cell) = field.cell() {
            cell.setWraps(false);
            cell.setScrollable(true);
        }
        field.setFont(Some(&Font::BODY.ns()));
        field.setPlaceholderString(Some(&NSString::from_str(prompt)));
        field.setAccessibilityLabel(Some(&NSString::from_str(title)));
        activate(&[field.widthAnchor().constraintGreaterThanOrEqualToConstant(220.0)]);

        // The bound value as of the last keystroke or refresh. While it stays the same, the text in a field that is
        // being edited is the user's; when it changes from elsewhere, the field follows.
        let known: Rc<RefCell<String>> = Rc::default();
        let delegate = {
            let (value, known) = (value.clone(), known.clone());
            TextDelegate::new(mtm, move |text| {
                value.set(text);
                known.replace(value.get());
            })
        };
        // SAFETY: the row keeps the delegate for as long as the field; the field doesn't retain it.
        unsafe { field.setDelegate(Some(ProtocolObject::from_ref(&*delegate))) };
        let show: Action = {
            let field = field.clone();
            Rc::new(move || {
                let text = value.get();
                let editor = field.currentEditor();
                let is_known = *known.borrow() == text;
                if editor.is_some() && is_known {
                    return;
                }
                let string = NSString::from_str(&text);
                known.replace(text);
                match editor {
                    Some(editor) if *editor.string() != *string => editor.setString(&string),
                    None if *field.stringValue() != *string => field.setStringValue(&string),
                    _ => {}
                }
            })
        };
        Row {
            show_value: Some(show),
            _handler: Some(delegate.into_super()),
            ..Row::with_content(title, Content::Field(field))
        }
    }

    fn mount(self, mtm: MainThreadMarker) -> MountedRow {
        let view = plain_view(mtm);
        if !self.help.is_empty() {
            view.setToolTip(Some(&NSString::from_str(&self.help)));
        }
        let separator = FillView::new(mtm, NSColor::separatorColor(), Corner::Radius(0.0));
        view.addSubview(&separator);
        activate(&[
            separator.topAnchor().constraintEqualToAnchor(&view.topAnchor()),
            separator.leadingAnchor().constraintEqualToAnchor_constant(&view.leadingAnchor(), ROW_INSET),
            separator.trailingAnchor().constraintEqualToAnchor_constant(&view.trailingAnchor(), -ROW_INSET),
            separator.heightAnchor().constraintEqualToConstant(1.0),
            view.heightAnchor().constraintGreaterThanOrEqualToConstant(ROW_HEIGHT),
            // Keeps the row from growing beyond what it holds.
            with_priority(view.heightAnchor().constraintEqualToConstant(ROW_HEIGHT), 100.0),
        ]);

        let mut title_label = None;
        let mut subtitle_label = None;
        match &self.content {
            Content::Full(content) => {
                place(&view, content, 8.0);
                activate(&[
                    content.leadingAnchor().constraintEqualToAnchor_constant(&view.leadingAnchor(), ROW_INSET),
                    content
                        .trailingAnchor()
                        .constraintLessThanOrEqualToAnchor_constant(&view.trailingAnchor(), -ROW_INSET),
                    // Stretches content without a size of its own, but not a button.
                    with_priority(
                        content.trailingAnchor().constraintEqualToAnchor_constant(&view.trailingAnchor(), -ROW_INSET),
                        35.0,
                    ),
                ]);
            }
            Content::Trailing(control) => {
                let titles = self.mount_titles(mtm, &view, &mut title_label, &mut subtitle_label);
                let end = self.mount_end(mtm, &view, control);
                activate(&[end
                    .leadingAnchor()
                    .constraintGreaterThanOrEqualToAnchor_constant(&titles.trailingAnchor(), 12.0)]);
            }
            Content::Field(field) => {
                let titles = self.mount_titles(mtm, &view, &mut title_label, &mut subtitle_label);
                let end = self.mount_end(mtm, &view, field);
                activate(&[end.leadingAnchor().constraintEqualToAnchor_constant(&titles.trailingAnchor(), 12.0)]);
            }
        }
        MountedRow { row: self, view, separator, title_label, subtitle_label }
    }

    /// The icon, title and subtitle at the start of the row. Returns the column with the texts.
    fn mount_titles(
        &self,
        mtm: MainThreadMarker,
        view: &NSView,
        title_label: &mut Option<Retained<NSTextField>>,
        subtitle_label: &mut Option<Retained<NSTextField>>,
    ) -> Retained<NSStackView> {
        let column = vstack(mtm, 2.0, HAlign::Leading, &[]);
        let make_title = if self.wraps_title { flowing_label } else { label };
        let title = make_title(mtm, &self.title, Font::BODY, Ink::Primary);
        column.addArrangedSubview(&title);
        *title_label = Some(title);
        if self.subtitle.is_some() {
            let subtitle = if self.single_line_subtitle {
                path_label(mtm, "", Font::SUBHEADLINE, Ink::Secondary)
            } else {
                flowing_label(mtm, "", Font::SUBHEADLINE, Ink::Secondary)
            };
            subtitle.setHidden(true);
            column.addArrangedSubview(&subtitle);
            *subtitle_label = Some(subtitle);
        }
        place(view, &column, 7.0);
        let column_leading = column.leadingAnchor();
        match &self.icon {
            Some(icon) => {
                place(view, icon, 4.0);
                // One width for all icons, so that the titles line up.
                fix_size(icon, Some(20.0), None);
                activate(&[
                    icon.leadingAnchor().constraintEqualToAnchor_constant(&view.leadingAnchor(), ROW_INSET),
                    column_leading.constraintEqualToAnchor_constant(&icon.trailingAnchor(), 6.0),
                ]);
            }
            None => {
                activate(&[column_leading.constraintEqualToAnchor_constant(&view.leadingAnchor(), ROW_INSET)]);
            }
        }
        column
    }

    /// The control, with its accessory, at the end of the row.
    fn mount_end(&self, mtm: MainThreadMarker, view: &NSView, control: &NSView) -> Retained<NSView> {
        let end = match &self.accessory {
            Some(accessory) => hstack(mtm, 6.0, &[control, accessory]).into_super(),
            None => control.retain(),
        };
        place(view, &end, 5.0);
        activate(&[end.trailingAnchor().constraintEqualToAnchor_constant(&view.trailingAnchor(), -ROW_INSET)]);
        end
    }
}

/// Adds `child` to a row, centered, with at least `margin` above and below it.
fn place(row: &NSView, child: &NSView, margin: f64) {
    child.setTranslatesAutoresizingMaskIntoConstraints(false);
    row.addSubview(child);
    activate(&[
        child.centerYAnchor().constraintEqualToAnchor(&row.centerYAnchor()),
        child.topAnchor().constraintGreaterThanOrEqualToAnchor_constant(&row.topAnchor(), margin),
    ]);
}

/// A row with its views.
struct MountedRow {
    row: Row,
    view: Retained<NSView>,
    separator: Retained<FillView>,
    title_label: Option<Retained<NSTextField>>,
    subtitle_label: Option<Retained<NSTextField>>,
}

impl MountedRow {
    /// Shows the current state; returns whether the row is visible.
    fn refresh(&self) -> bool {
        let row = &self.row;
        for f in &row.on_refresh {
            f();
        }
        let is_visible = row.visible.as_ref().is_none_or(|visible| visible());
        set_hidden(&self.view, !is_visible);
        if !is_visible {
            return false;
        }
        if let Some(show) = &row.show_value {
            show();
        }
        if let (Some(subtitle), Some(label)) = (&row.subtitle, &self.subtitle_label) {
            let text = subtitle();
            if let Some(text) = &text {
                let text = NSString::from_str(text);
                if *label.stringValue() != *text {
                    label.setStringValue(&text);
                }
            }
            set_hidden(label, text.is_none());
        }
        if let Some(enabled) = &row.enabled {
            self.set_enabled(enabled());
        }
        true
    }

    fn set_enabled(&self, enabled: bool) {
        match &self.row.content {
            Content::Trailing(view) | Content::Full(view) => enable_controls(view, enabled),
            Content::Field(field) => enable_controls(field, enabled),
        }
        if let Some(accessory) = &self.row.accessory {
            enable_controls(accessory, enabled);
        }
        if let Some(title) = &self.title_label {
            let color = if enabled { Ink::Primary.color() } else { NSColor::tertiaryLabelColor() };
            title.setTextColor(Some(&color));
        }
    }
}

/// Enables or disables every control in `view`. Labels are controls too, but have nothing to disable.
fn enable_controls(view: &NSView, enabled: bool) {
    let Some(control) = view.downcast_ref::<NSControl>() else {
        for child in view.subviews().iter() {
            enable_controls(&child, enabled);
        }
        return;
    };
    let is_label = view.downcast_ref::<NSTextField>().is_some_and(|field| !field.isEditable());
    if !is_label && control.isEnabled() != enabled {
        control.setEnabled(enabled);
    }
}

fn set_hidden(view: &NSView, hidden: bool) {
    if view.isHidden() != hidden {
        view.setHidden(hidden);
    }
}

struct TextDelegateIvars {
    changed: Box<dyn Fn(String)>,
    takes_text_as_typed: Cell<bool>,
    /// Whether the window's field editor corrected and replaced text before this field changed that.
    corrections: Cell<Option<(bool, bool)>>,
}

define_class!(
    /// Reports what the user types into a text field.
    // SAFETY: NSObject has no subclassing requirements; TextDelegate does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = TextDelegateIvars]
    struct TextDelegate;

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for TextDelegate {}

    // SAFETY: the methods have the signatures the protocol declares.
    unsafe impl NSControlTextEditingDelegate for TextDelegate {
        // Comes with the first keystroke, before there is a word to correct.
        #[unsafe(method(controlTextDidBeginEditing:))]
        fn control_text_did_begin_editing(&self, notification: &NSNotification) {
            let ivars = self.ivars();
            if ivars.takes_text_as_typed.get()
                && let Some(editor) = field_editor(notification)
            {
                let previous =
                    (editor.isAutomaticSpellingCorrectionEnabled(), editor.isAutomaticTextReplacementEnabled());
                ivars.corrections.set(Some(previous));
                editor.setAutomaticSpellingCorrectionEnabled(false);
                editor.setAutomaticTextReplacementEnabled(false);
            }
        }

        // The other fields of the window use the same editor.
        #[unsafe(method(controlTextDidEndEditing:))]
        fn control_text_did_end_editing(&self, notification: &NSNotification) {
            if let Some((corrects, replaces)) = self.ivars().corrections.take()
                && let Some(editor) = field_editor(notification)
            {
                editor.setAutomaticSpellingCorrectionEnabled(corrects);
                editor.setAutomaticTextReplacementEnabled(replaces);
            }
        }

        #[unsafe(method(controlTextDidChange:))]
        fn control_text_did_change(&self, notification: &NSNotification) {
            let Some(Ok(field)) = notification.object().map(|object| object.downcast::<NSTextField>()) else { return };
            keep_for_event(self);
            keep_for_event(&*field);
            (self.ivars().changed)(field.stringValue().to_string());
        }
    }

    // SAFETY: every method of the protocol is optional.
    unsafe impl NSTextFieldDelegate for TextDelegate {}
);

/// The text view that edits the field a notification is about.
fn field_editor(notification: &NSNotification) -> Option<Retained<NSTextView>> {
    notification.userInfo()?.objectForKey(ns_string!("NSFieldEditor"))?.downcast().ok()
}

impl TextDelegate {
    fn new(mtm: MainThreadMarker, changed: impl Fn(String) + 'static) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TextDelegateIvars {
            changed: Box::new(changed),
            takes_text_as_typed: Cell::new(false),
            corrections: Cell::new(None),
        });
        // SAFETY: `init` is NSObject's initializer.
        unsafe { msg_send![super(this), init] }
    }
}
