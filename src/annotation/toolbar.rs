//! The glass toolbar shown next to the selection while annotating.

use std::cell::{Cell, OnceCell};
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, Bool};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSBezierPath, NSColor, NSControlSize, NSControlStateValueOn, NSEvent, NSEventType,
    NSFontAttributeName, NSGraphicsContext, NSImage, NSLayoutConstraint, NSMenu, NSMenuItem, NSSlider, NSStringDrawing,
    NSStrokeColorAttributeName, NSStrokeWidthAttributeName, NSTextField, NSView,
};
use objc2_core_graphics::{CGContext, CGLineCap, CGLineJoin};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSPoint, NSRect, NSString, ns_string};

use super::annotation::{AnnotationTool, AnnotatorAction, TextStyle, Typeface};
use super::annotator::{Annotator, PALETTE};
use super::render;
use crate::platform::geometry::{RectExt, rect};
use crate::platform::graphics::Color;
use crate::platform::observe::Subscription;
use crate::platform::{CGPoint, CGSize};
use crate::ui::kit::Action;
use crate::ui::kit::controls::{
    Font, HAlign, IconButton, Ink, Insets, Weight, divider, fix_size, hstack, label, menu_item, padded, round_button,
    round_menu_button, symbol, symbol_image, vstack,
};
use crate::ui::kit::glass::{Corner, container, interactive_glass};

/// Room for the glass shadow.
const MARGIN: f64 = 14.0;
/// The side of an icon button.
const BUTTON: f64 = 30.0;

/// The toolbar for `annotator`, sized by its `fittingSize`. `on_resize` is called when that changes (text options
/// appear or disappear).
pub fn build(mtm: MainThreadMarker, annotator: &Rc<Annotator>, on_resize: Rc<dyn Fn()>) -> Retained<NSView> {
    let tools = AnnotationTool::ALL.map(|tool| ToolButton::new(mtm, annotator, tool));
    let tool_views = tools.each_ref().map(|tool| -> &NSView { &tool.button });
    let tools_group = icon_group(mtm, &tool_views);

    let undo = symbol_button(mtm, annotator, "arrow.uturn.backward", "Undo (⌘Z)", |a| a.undo());
    let redo = symbol_button(mtm, annotator, "arrow.uturn.forward", "Redo (⇧⌘Z)", |a| a.redo());
    let trash = symbol_button(mtm, annotator, "trash", "Delete Selected (⌫)", |a| a.delete_selected());
    let history_group = icon_group(mtm, &[&undo, &redo, &trash]);

    let swatches = PALETTE.map(|color| Swatch::new(mtm, color));
    let slider = SizeSlider::new(mtm, annotator.clone());
    let style_group = style_group(mtm, annotator, &swatches, &slider);

    let (font_button, font_label) = font_button(mtm, annotator);
    let outline = icon_button(mtm, annotator, &outline_icon(), "Text Outline", |a| {
        let style = a.text_style();
        a.set_text_style(TextStyle { outline: !style.outline, ..style });
    });
    let shadow = symbol_button(mtm, annotator, "shadow", "Text Shadow", |a| {
        let style = a.text_style();
        a.set_text_style(TextStyle { shadow: !style.shadow, ..style });
    });
    let text_group = icon_group(mtm, &[&font_button, &outline, &shadow]);
    text_group.setHidden(annotator.fill_target() != AnnotationTool::Text);

    let first_row = hstack(mtm, 8.0, &[&tools_group, &history_group]);
    let second_row =
        hstack(mtm, 8.0, &[&style_group, &text_group, &actions_group(mtm, annotator), &done_button(mtm, annotator)]);
    second_row.setDetachesHiddenViews(true);
    let rows = vstack(mtm, 8.0, HAlign::Center, &[&first_row, &second_row]);

    let toolbar = Toolbar::new(
        mtm,
        &container(mtm, &rows, 10.0),
        ToolbarIvars {
            annotator: annotator.clone(),
            annotator_changes: OnceCell::new(),
            on_resize,
            tools,
            undo,
            redo,
            trash,
            swatches,
            slider,
            shown_size: Cell::new(None),
            text_group,
            font_button,
            font_label,
            shown_typeface: Cell::new(None),
            outline,
            shadow,
        },
    );
    toolbar.refresh();
    let weak = Weak::from_retained(&toolbar);
    let changes = annotator.changed.subscribe(move || {
        if let Some(toolbar) = weak.load() {
            toolbar.refresh();
        }
    });
    toolbar.ivars().annotator_changes.get_or_init(|| changes);
    toolbar.into_super()
}

struct ToolbarIvars {
    annotator: Rc<Annotator>,
    annotator_changes: OnceCell<Subscription>,
    on_resize: Rc<dyn Fn()>,
    tools: [ToolButton; AnnotationTool::ALL.len()],
    undo: Retained<IconButton>,
    redo: Retained<IconButton>,
    trash: Retained<IconButton>,
    swatches: [Retained<Swatch>; PALETTE.len()],
    slider: Retained<SizeSlider>,
    /// The size in the slider's tooltip.
    shown_size: Cell<Option<i64>>,
    /// Shown only while the Text tool is active or a text annotation is selected.
    text_group: Retained<NSView>,
    font_button: Retained<NSView>,
    font_label: Retained<NSTextField>,
    shown_typeface: Cell<Option<Typeface>>,
    outline: Retained<IconButton>,
    shadow: Retained<IconButton>,
}

define_class!(
    /// Holds the toolbar's glass and keeps clicks on it from the canvas below. A right-click does go to the canvas,
    /// which starts over with it.
    // SAFETY: NSView has no subclassing requirements beyond those met here; Toolbar does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ToolbarIvars]
    struct Toolbar;

    impl Toolbar {
        // The margin is empty, and the handles of the selection can be under it.
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            // SAFETY: the superview is retained right away.
            let superview = unsafe { self.superview() };
            let p = self.convertPoint_fromView(point, superview.as_deref());
            if self.bounds().inset(MARGIN, MARGIN).contains(p) {
                // SAFETY: calls the overridden method with its own signature.
                unsafe { msg_send![super(self), hitTest: point] }
            } else {
                None
            }
        }

        // A click that no button takes comes up here from the glass; without these it would go on to the canvas.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {}

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, _event: &NSEvent) {}

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {}
    }
);

impl Toolbar {
    fn new(mtm: MainThreadMarker, content: &NSView, ivars: ToolbarIvars) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ivars);
        // SAFETY: `init` is NSView's initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.setTranslatesAutoresizingMaskIntoConstraints(false);
        content.setTranslatesAutoresizingMaskIntoConstraints(false);
        this.addSubview(content);
        let trailing = this.trailingAnchor().constraintEqualToAnchor_constant(&content.trailingAnchor(), MARGIN);
        let bottom = this.bottomAnchor().constraintEqualToAnchor_constant(&content.bottomAnchor(), MARGIN);
        // They give way while the content has outgrown the frame that the owner sets after `on_resize`.
        trailing.setPriority(480.0);
        bottom.setPriority(480.0);
        NSLayoutConstraint::activateConstraints(&NSArray::from_retained_slice(&[
            content.leadingAnchor().constraintEqualToAnchor_constant(&this.leadingAnchor(), MARGIN),
            content.topAnchor().constraintEqualToAnchor_constant(&this.topAnchor(), MARGIN),
            trailing,
            bottom,
        ]));
        this
    }

    /// Shows the state of the annotator.
    fn refresh(&self) {
        let ivars = self.ivars();
        let annotator = &ivars.annotator;
        let current = annotator.tool();
        for tool in &ivars.tools {
            tool.button.set_selected(tool.tool == current);
            if let Some(icons) = &tool.fill_icons {
                let filled = annotator.prefers_fill(tool.tool);
                if icons.shows_filled.replace(filled) != filled {
                    tool.button.set_icon(if filled { &icons.filled } else { &icons.outline });
                }
            }
        }

        set_enabled(&ivars.undo, annotator.can_undo());
        set_enabled(&ivars.redo, annotator.can_redo());
        set_enabled(&ivars.trash, annotator.selected_id().is_some());

        let color = annotator.color();
        for swatch in &ivars.swatches {
            swatch.set_selected(swatch.ivars().color == color);
        }

        let size = annotator.size();
        ivars.slider.show(size);
        let whole_size = size as i64;
        if ivars.shown_size.replace(Some(whole_size)) != Some(whole_size) {
            ivars.slider.setToolTip(Some(&NSString::from_str(&format!("Size: {whole_size}"))));
        }

        let style = annotator.text_style();
        if ivars.shown_typeface.replace(Some(style.typeface)) != Some(style.typeface) {
            ivars.font_label.setFont(Some(&style.typeface.font(14.0)));
            ivars.font_button.setToolTip(Some(&NSString::from_str(&format!("Font: {}", style.typeface.title()))));
        }
        ivars.outline.set_selected(style.outline);
        ivars.shadow.set_selected(style.shadow);

        let hides_text = annotator.fill_target() != AnnotationTool::Text;
        if ivars.text_group.isHidden() != hides_text {
            ivars.text_group.setHidden(hides_text);
            (ivars.on_resize)();
        }
    }
}

fn set_enabled(button: &IconButton, enabled: bool) {
    if button.isEnabled() != enabled {
        button.setEnabled(enabled);
    }
}

struct ToolButton {
    tool: AnnotationTool,
    button: Retained<IconButton>,
    /// Fill-capable tools show their remembered fill state in the icon.
    fill_icons: Option<FillIcons>,
}

struct FillIcons {
    outline: Retained<NSImage>,
    filled: Retained<NSImage>,
    shows_filled: Cell<bool>,
}

impl ToolButton {
    fn new(mtm: MainThreadMarker, annotator: &Rc<Annotator>, tool: AnnotationTool) -> Self {
        let icons = match tool {
            AnnotationTool::Rectangle => Some((icon("rectangle"), icon("rectangle.fill"))),
            AnnotationTool::Ellipse => Some((icon("circle"), icon("circle.fill"))),
            AnnotationTool::Text => Some((icon("a.square"), icon("a.square.fill"))),
            AnnotationTool::Arrow => Some((arrow_icon(false), arrow_icon(true))),
            _ => None,
        };
        let fill_icons = icons.map(|(outline, filled)| FillIcons { outline, filled, shows_filled: Cell::new(false) });
        let first = fill_icons.as_ref().map_or_else(|| icon(tool.symbol()), |icons| icons.outline.clone());
        let button = icon_button(mtm, annotator, &first, &tool_help(tool), move |annotator| {
            // The second click of a double-click lands here with a count of 2; the first already picked the tool.
            if tool.uses_fill() && is_double_click() {
                annotator.toggle_fill(tool);
            } else {
                annotator.set_tool(tool);
            }
        });
        ToolButton { tool, button, fill_icons }
    }
}

/// Whether the current event ends a double-click. Only mouse events have a click count; others raise an exception.
fn is_double_click() -> bool {
    NSApplication::sharedApplication(crate::platform::mtm()).currentEvent().is_some_and(|event| {
        matches!(event.r#type(), NSEventType::LeftMouseDown | NSEventType::LeftMouseUp) && event.clickCount() == 2
    })
}

fn tool_help(tool: AnnotationTool) -> String {
    let hint = match tool {
        AnnotationTool::Select => " · drag the handles of a selected shape to resize it",
        AnnotationTool::Rectangle | AnnotationTool::Ellipse => " · double-click or F to fill",
        AnnotationTool::Arrow => " · double-click or F for a solid/open head",
        AnnotationTool::Text => " · double-click or F for a background",
        _ => "",
    };
    format!("{} ({}){hint}", tool.title(), tool.key().to_ascii_uppercase())
}

fn action(annotator: &Rc<Annotator>, f: impl Fn(&Annotator) + 'static) -> Action {
    let annotator = annotator.clone();
    Rc::new(move || f(&annotator))
}

fn icon(name: &str) -> Retained<NSImage> {
    symbol_image(name, 14.0, Weight::Medium).unwrap_or_default()
}

fn icon_button(
    mtm: MainThreadMarker,
    annotator: &Rc<Annotator>,
    icon: &NSImage,
    help: &str,
    f: impl Fn(&Annotator) + 'static,
) -> Retained<IconButton> {
    IconButton::new(mtm, icon, help, action(annotator, f))
}

fn symbol_button(
    mtm: MainThreadMarker,
    annotator: &Rc<Annotator>,
    name: &str,
    help: &str,
    f: impl Fn(&Annotator) + 'static,
) -> Retained<IconButton> {
    icon_button(mtm, annotator, &icon(name), help, f)
}

/// Icon buttons in a glass capsule.
fn icon_group(mtm: MainThreadMarker, buttons: &[&NSView]) -> Retained<NSView> {
    let row = padded(mtm, &hstack(mtm, 2.0, buttons), Insets::all(5.0));
    interactive_glass(mtm, &row, Corner::Capsule, None)
}

fn style_group(
    mtm: MainThreadMarker,
    annotator: &Rc<Annotator>,
    swatches: &[Retained<Swatch>],
    slider: &SizeSlider,
) -> Retained<NSView> {
    let buttons: Vec<Retained<NSView>> = swatches
        .iter()
        .map(|swatch| {
            let color = swatch.ivars().color;
            round_button(mtm, swatch, &color.hex(), action(annotator, move |a| a.set_color(color)))
        })
        .collect();
    let line = divider(mtm, true);
    fix_size(&line, None, Some(18.0));
    let line = padded(mtm, &line, Insets::symmetric(2.0, 0.0));
    let weight = symbol(mtm, "lineweight", 12.0, Weight::Medium, Ink::Secondary);
    let mut views: Vec<&NSView> = buttons.iter().map(|button| &**button).collect();
    views.extend([&*line, &weight as &NSView, slider as &NSView]);
    let row = padded(mtm, &hstack(mtm, 6.0, &views), Insets::symmetric(10.0, 5.0));
    interactive_glass(mtm, &row, Corner::Capsule, None)
}

/// The button that opens the font menu, and its label.
fn font_button(mtm: MainThreadMarker, annotator: &Rc<Annotator>) -> (Retained<NSView>, Retained<NSTextField>) {
    let text = label(mtm, "Aa", Font::system(14.0, Weight::Semibold), Ink::Primary);
    let face = NSView::new(mtm);
    fix_size(&face, Some(BUTTON), Some(BUTTON));
    face.addSubview(&text);
    NSLayoutConstraint::activateConstraints(&NSArray::from_retained_slice(&[
        text.centerXAnchor().constraintEqualToAnchor(&face.centerXAnchor()),
        text.centerYAnchor().constraintEqualToAnchor(&face.centerYAnchor()),
    ]));
    let open_menu: Action = {
        let (annotator, face) = (annotator.clone(), face.clone());
        Rc::new(move || show_font_menu(&annotator, &face))
    };
    (round_menu_button(mtm, &face, "Aa", open_menu), text)
}

/// Opens the menu of typefaces below `anchor`, with a check mark at the current one.
fn show_font_menu(annotator: &Rc<Annotator>, anchor: &NSView) {
    let mtm = anchor.mtm();
    let menu = NSMenu::new(mtm);
    menu.addItem(&NSMenuItem::sectionHeaderWithTitle(ns_string!("Font"), mtm));
    let current = annotator.text_style().typeface;
    for typeface in Typeface::ALL {
        let pick = action(annotator, move |a| a.set_text_style(TextStyle { typeface, ..a.text_style() }));
        let item = menu_item(mtm, typeface.title(), None, pick);
        if typeface == current {
            item.setState(NSControlStateValueOn);
        }
        menu.addItem(&item);
    }
    menu.popUpMenuPositioningItem_atLocation_inView(None, CGPoint { x: 0.0, y: -6.0 }, Some(anchor));
}

fn actions_group(mtm: MainThreadMarker, annotator: &Rc<Annotator>) -> Retained<NSView> {
    let button = |name, help, action| symbol_button(mtm, annotator, name, help, move |a| a.perform(action));
    icon_group(
        mtm,
        &[
            &button("pin", "Pin to Screen", AnnotatorAction::Pin),
            &button("text.viewfinder", "Recognize Text", AnnotatorAction::Ocr),
            &button("doc.on.doc", "Copy (⌘C)", AnnotatorAction::Copy),
            &button("square.and.arrow.down", "Save As… (⌘S)", AnnotatorAction::SaveAs),
            &button("xmark", "Cancel (Esc)", AnnotatorAction::Cancel),
        ],
    )
}

fn done_button(mtm: MainThreadMarker, annotator: &Rc<Annotator>) -> Retained<NSView> {
    let check = symbol(mtm, "checkmark", 15.0, Weight::Bold, Ink::White);
    fix_size(&check, Some(BUTTON), Some(BUTTON));
    let help = "Done – run after-capture tasks (↩)";
    let done = round_button(mtm, &check, help, action(annotator, |a| a.perform(AnnotatorAction::Done)));
    let face = padded(mtm, &done, Insets::all(5.0));
    let circle = interactive_glass(mtm, &face, Corner::Capsule, Some(&NSColor::controlAccentColor()));
    circle.setToolTip(Some(&NSString::from_str(help)));
    circle
}

struct SwatchIvars {
    color: Color,
    selected: Cell<bool>,
}

define_class!(
    /// A color of the palette, with a ring around the current one.
    // SAFETY: NSView has no subclassing requirements beyond those met here; Swatch does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = SwatchIvars]
    struct Swatch;

    impl Swatch {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let ivars = self.ivars();
            let circle = rect(3.0, 3.0, 18.0, 18.0);
            ivars.color.ns().setFill();
            NSBezierPath::bezierPathWithOvalInRect(circle).fill();
            let ink = Ink::Primary.color();
            // Lines are drawn along the inside of each circle.
            let border = NSBezierPath::bezierPathWithOvalInRect(circle.inset(0.25, 0.25));
            border.setLineWidth(0.5);
            ink.colorWithAlphaComponent(0.25).setStroke();
            border.stroke();
            if ivars.selected.get() {
                let ring = NSBezierPath::bezierPathWithOvalInRect(rect(1.0, 1.0, 22.0, 22.0));
                ring.setLineWidth(2.0);
                ink.colorWithAlphaComponent(0.9).setStroke();
                ring.stroke();
            }
        }
    }
);

impl Swatch {
    fn new(mtm: MainThreadMarker, color: Color) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(SwatchIvars { color, selected: Cell::new(false) });
        // SAFETY: `init` is NSView's initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        fix_size(&this, Some(24.0), Some(24.0));
        this
    }

    fn set_selected(&self, selected: bool) {
        if self.ivars().selected.replace(selected) != selected {
            self.setNeedsDisplay(true);
        }
    }
}

struct SizeSliderIvars {
    annotator: Rc<Annotator>,
    is_tracking: Cell<bool>,
}

define_class!(
    /// Sets the size, and tells the annotator while it is being dragged.
    // SAFETY: NSSlider has no subclassing requirements beyond those met here; SizeSlider does not implement Drop.
    #[unsafe(super(NSSlider))]
    #[thread_kind = MainThreadOnly]
    #[ivars = SizeSliderIvars]
    struct SizeSlider;

    impl SizeSlider {
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        // NSSlider follows the mouse in here and returns once the button is up.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let this = self.retain();
            let ivars = this.ivars();
            ivars.is_tracking.set(true);
            ivars.annotator.set_size_editing(true);
            // SAFETY: calls the overridden method with its own signature.
            let _: () = unsafe { msg_send![super(self), mouseDown: event] };
            ivars.is_tracking.set(false);
            ivars.annotator.set_size_editing(false);
        }

        #[unsafe(method(sizeChanged:))]
        fn size_changed(&self, _sender: Option<&AnyObject>) {
            self.ivars().annotator.set_size(self.doubleValue());
        }
    }
);

impl SizeSlider {
    fn new(mtm: MainThreadMarker, annotator: Rc<Annotator>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(SizeSliderIvars { annotator, is_tracking: Cell::new(false) });
        // SAFETY: `init` is NSSlider's initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.setMinValue(1.0);
        this.setMaxValue(20.0);
        this.setContinuous(true);
        this.setControlSize(NSControlSize::Small);
        this.setRefusesFirstResponder(true);
        fix_size(&this, Some(90.0), None);
        // SAFETY: a target is not retained, and SizeSlider implements `sizeChanged:`.
        unsafe {
            this.setTarget(Some(&this));
            this.setAction(Some(sel!(sizeChanged:)));
        }
        this
    }

    /// Moves the knob, unless the user is holding it.
    fn show(&self, size: f64) {
        if !self.ivars().is_tracking.get() && self.doubleValue() != size {
            self.setDoubleValue(size);
        }
    }
}

/// A 16×16 pt template image drawn by `draw`.
fn template_icon(flipped: bool, draw: impl Fn(NSRect) + 'static) -> Retained<NSImage> {
    let handler = RcBlock::new(move |area: NSRect| {
        draw(area);
        Bool::YES
    });
    let image = NSImage::imageWithSize_flipped_drawingHandler(CGSize::new(16.0, 16.0), flipped, &handler);
    image.setTemplate(true);
    image
}

/// The arrow tool's icon, drawn by the annotation renderer itself, so that it matches the arrow on the canvas.
fn arrow_icon(filled: bool) -> Retained<NSImage> {
    template_icon(true, move |_| {
        let Some(context) = NSGraphicsContext::currentContext() else { return };
        let ctx = context.CGContext();
        let c = Some(&*ctx);
        let black = Color::BLACK.cg();
        // Draw at 2.5× so the head proportions match a real arrow, then scale down to icon size.
        CGContext::scale_ctm(c, 0.4, 0.4);
        CGContext::set_stroke_color_with_color(c, Some(&black));
        CGContext::set_fill_color_with_color(c, Some(&black));
        CGContext::set_line_width(c, 4.0);
        CGContext::set_line_cap(c, CGLineCap::Round);
        CGContext::set_line_join(c, CGLineJoin::Round);
        render::draw_arrow(&ctx, CGPoint { x: 6.0, y: 34.0 }, CGPoint { x: 34.0, y: 6.0 }, None, 4.0, filled);
    })
}

/// A hollow "A" for the text outline toggle.
fn outline_icon() -> Retained<NSImage> {
    template_icon(false, |area| {
        let letter = ns_string!("A");
        let font = Font::system(15.0, Weight::Heavy).ns();
        let color = NSColor::blackColor();
        // Positive: stroke only, in percent of the font size.
        let width = NSNumber::new_f64(8.0);
        let values: [&AnyObject; 3] = [&font, &color, &width];
        // SAFETY: AppKit's constants are valid for the life of the process, and each key gets a value of its type.
        unsafe {
            let keys = [NSFontAttributeName, NSStrokeColorAttributeName, NSStrokeWidthAttributeName];
            let attributes = NSDictionary::from_slices(&keys, &values);
            let size = letter.sizeWithAttributes(Some(&attributes));
            let origin = CGPoint { x: (area.width() - size.width) / 2.0, y: (area.height() - size.height) / 2.0 };
            letter.drawAtPoint_withAttributes(origin, Some(&attributes));
        }
    })
}
