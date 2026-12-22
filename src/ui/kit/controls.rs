//! Labels, symbols, stacks, buttons and menu items.
//!
//! Every function returns a view with `translatesAutoresizingMaskIntoConstraints` off, sized by its content.
//!
//! Layout works like this: labels and buttons resist stretching, a stack fits loosely around its views, and a `spacer`
//! or `divider` pulls outward. The pull is weaker than anything with a size of its own but stronger than a stack's fit,
//! so a stack with a spacer takes the width of the column it is in, and `fittingSize` still gives the smallest size.

use std::cell::Cell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, available, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityButtonRole, NSAccessibilityMenuButtonRole, NSAnimatablePropertyContainer,
    NSApplication, NSBezelStyle, NSBezierPath, NSBox, NSBoxType, NSButton, NSButtonType, NSCellImagePosition, NSColor,
    NSControl, NSControlBorderShape, NSControlSize, NSEvent, NSEventType, NSFocusRingType, NSFont,
    NSFontDescriptorSystemDesignMonospaced, NSFontDescriptorSystemDesignRounded, NSFontDescriptorSystemDesignSerif,
    NSFontWeight, NSFontWeightBold, NSFontWeightHeavy, NSFontWeightMedium, NSFontWeightRegular, NSFontWeightSemibold,
    NSImage, NSImageSymbolConfiguration, NSImageView, NSLayoutAttribute, NSLayoutConstraint,
    NSLayoutConstraintOrientation, NSLayoutDimension, NSLayoutPriority, NSLineBreakMode, NSMenuItem, NSStackView,
    NSStackViewDistribution, NSTextField, NSTintProminence, NSTrackingArea, NSTrackingAreaOptions,
    NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{NSArray, NSPoint, NSSize, NSString, ns_string};

use super::Action;
use super::glass::{Corner, FillView, glass};
use super::panel::animate;
use crate::platform::geometry::{PointExt, RectExt};
use crate::platform::{CGPoint, CGRect, CGSize};

/// How strongly buttons and symbols keep their own size.
const HUG: NSLayoutPriority = 600.0;
/// The outward pull of spacers and dividers.
const STRETCH: NSLayoutPriority = 40.0;
/// How strongly a stack fits around its views.
const STACK_FIT: NSLayoutPriority = 30.0;

/// Seconds that hovering and pressing take to show.
const HOVER_FADE: f64 = 0.12;
/// Seconds that a new selection takes to show.
const SELECTION_FADE: f64 = 0.18;
/// The opacity of a pressed button that has no other way to show it.
const PRESSED_ALPHA: f64 = 0.6;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Weight {
    Regular,
    Medium,
    Semibold,
    Bold,
    Heavy,
}

impl Weight {
    fn ns(self) -> NSFontWeight {
        // SAFETY: the constants are immutable.
        unsafe {
            match self {
                Weight::Regular => NSFontWeightRegular,
                Weight::Medium => NSFontWeightMedium,
                Weight::Semibold => NSFontWeightSemibold,
                Weight::Bold => NSFontWeightBold,
                Weight::Heavy => NSFontWeightHeavy,
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Design {
    Default,
    Rounded,
    Serif,
    Monospaced,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Font {
    pub size: f64,
    pub weight: Weight,
    pub design: Design,
    /// Digits of equal width.
    pub fixed_digits: bool,
}

impl Font {
    // The macOS text styles.
    pub const BODY: Font = Font::system(13.0, Weight::Regular);
    pub const HEADLINE: Font = Font::system(13.0, Weight::Bold);
    pub const CALLOUT: Font = Font::system(12.0, Weight::Regular);
    pub const SUBHEADLINE: Font = Font::system(11.0, Weight::Regular);
    pub const CAPTION: Font = Font::system(10.0, Weight::Regular);

    pub const fn system(size: f64, weight: Weight) -> Self {
        Font { size, weight, design: Design::Default, fixed_digits: false }
    }

    pub const fn weight(self, weight: Weight) -> Self {
        Font { weight, ..self }
    }

    pub const fn design(self, design: Design) -> Self {
        Font { design, ..self }
    }

    pub const fn with_fixed_digits(self) -> Self {
        Font { fixed_digits: true, ..self }
    }

    pub fn ns(self) -> Retained<NSFont> {
        let weight = self.weight.ns();
        let base = if self.fixed_digits {
            NSFont::monospacedDigitSystemFontOfSize_weight(self.size, weight)
        } else {
            NSFont::systemFontOfSize_weight(self.size, weight)
        };
        // SAFETY: the constants are immutable.
        let design = unsafe {
            match self.design {
                Design::Default => return base,
                Design::Rounded => NSFontDescriptorSystemDesignRounded,
                Design::Serif => NSFontDescriptorSystemDesignSerif,
                Design::Monospaced => NSFontDescriptorSystemDesignMonospaced,
            }
        };
        base.fontDescriptor()
            .fontDescriptorWithDesign(design)
            .and_then(|descriptor| NSFont::fontWithDescriptor_size(&descriptor, self.size))
            .unwrap_or(base)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ink {
    Primary,
    Secondary,
    Tint,
    Red,
    White,
}

impl Ink {
    pub fn color(self) -> Retained<NSColor> {
        match self {
            Ink::Primary => NSColor::labelColor(),
            Ink::Secondary => NSColor::secondaryLabelColor(),
            Ink::Tint => NSColor::controlAccentColor(),
            Ink::Red => NSColor::systemRedColor(),
            Ink::White => NSColor::whiteColor(),
        }
    }
}

/// One line of text, truncated at the end when it does not fit.
pub fn label(mtm: MainThreadMarker, text: &str, font: Font, ink: Ink) -> Retained<NSTextField> {
    // Gives way before a button does.
    single_line(mtm, text, font, ink, NSLineBreakMode::ByTruncatingTail, 740.0)
}

/// One line of text, truncated in the middle when it does not fit.
pub fn path_label(mtm: MainThreadMarker, text: &str, font: Font, ink: Ink) -> Retained<NSTextField> {
    // Gives way before any other label, and never widens a window.
    single_line(mtm, text, font, ink, NSLineBreakMode::ByTruncatingMiddle, 490.0)
}

fn single_line(
    mtm: MainThreadMarker,
    text: &str,
    font: Font,
    ink: Ink,
    truncation: NSLineBreakMode,
    resistance: NSLayoutPriority,
) -> Retained<NSTextField> {
    let label = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    dress(&label, font, ink);
    label.setLineBreakMode(truncation);
    label.setContentCompressionResistancePriority_forOrientation(resistance, NSLayoutConstraintOrientation::Horizontal);
    label
}

/// Text that wraps at `max_width`, cut off after `max_lines` lines (0 for no limit).
pub fn wrapping_label(
    mtm: MainThreadMarker,
    text: &str,
    font: Font,
    ink: Ink,
    max_width: f64,
    max_lines: isize,
) -> Retained<NSTextField> {
    let label = flowing_label(mtm, text, font, ink);
    // The width limit is what makes it wrap; within it the text keeps its size.
    label.setContentCompressionResistancePriority_forOrientation(750.0, NSLayoutConstraintOrientation::Horizontal);
    label.setPreferredMaxLayoutWidth(max_width);
    label.setMaximumNumberOfLines(max_lines);
    if max_lines > 0
        && let Some(cell) = label.cell()
    {
        cell.setTruncatesLastVisibleLine(true);
    }
    activate(&[label.widthAnchor().constraintLessThanOrEqualToConstant(max_width)]);
    label
}

/// Text that wraps at whatever width the layout leaves for it.
pub fn flowing_label(mtm: MainThreadMarker, text: &str, font: Font, ink: Ink) -> Retained<NSTextField> {
    let label = NSTextField::wrappingLabelWithString(&NSString::from_str(text), mtm);
    dress(&label, font, ink);
    label.setSelectable(false);
    // Below the labels' own hugging, so that wrapping is preferred over squeezing a neighbor.
    label.setContentCompressionResistancePriority_forOrientation(200.0, NSLayoutConstraintOrientation::Horizontal);
    label
}

fn dress(label: &NSTextField, font: Font, ink: Ink) {
    label.setFont(Some(&font.ns()));
    label.setTextColor(Some(&ink.color()));
    label.setTranslatesAutoresizingMaskIntoConstraints(false);
}

/// The SF Symbol `name` as a template image.
pub fn symbol_image(name: &str, size: f64, weight: Weight) -> Option<Retained<NSImage>> {
    configured_symbol(name, &NSImageSymbolConfiguration::configurationWithPointSize_weight(size, weight.ns()))
}

fn configured_symbol(name: &str, configuration: &NSImageSymbolConfiguration) -> Option<Retained<NSImage>> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)?
        .imageWithSymbolConfiguration(configuration)
}

pub fn symbol(mtm: MainThreadMarker, name: &str, size: f64, weight: Weight, ink: Ink) -> Retained<NSImageView> {
    let view = image_view(mtm, symbol_image(name, size, weight).as_deref());
    view.setContentTintColor(Some(&ink.color()));
    view
}

/// A symbol in two layers: `primary` on `secondary`, e.g. a play button.
pub fn palette_symbol(
    mtm: MainThreadMarker,
    name: &str,
    size: f64,
    primary: &NSColor,
    secondary: &NSColor,
) -> Retained<NSImageView> {
    let palette =
        NSImageSymbolConfiguration::configurationWithPaletteColors(&NSArray::from_slice(&[primary, secondary]));
    let configuration = NSImageSymbolConfiguration::configurationWithPointSize_weight(size, Weight::Regular.ns())
        .configurationByApplyingConfiguration(&palette);
    image_view(mtm, configured_symbol(name, &configuration).as_deref())
}

fn image_view(mtm: MainThreadMarker, image: Option<&NSImage>) -> Retained<NSImageView> {
    let view = NSImageView::new(mtm);
    view.setImage(image);
    view.setTranslatesAutoresizingMaskIntoConstraints(false);
    hug(&view);
    view
}

/// A symbol followed by text (SwiftUI's `Label`).
pub fn symbol_label(mtm: MainThreadMarker, name: &str, text: &str, font: Font, ink: Ink) -> Retained<NSStackView> {
    let icon = symbol(mtm, name, font.size, font.weight, ink);
    hstack(mtm, 6.0, &[&icon, &label(mtm, text, font, ink)])
}

/// Views side by side, centered vertically.
pub fn hstack(mtm: MainThreadMarker, spacing: f64, views: &[&NSView]) -> Retained<NSStackView> {
    stack(mtm, NSUserInterfaceLayoutOrientation::Horizontal, NSLayoutAttribute::CenterY, spacing, views)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HAlign {
    Leading,
    Center,
    Trailing,
}

/// Views below each other.
pub fn vstack(mtm: MainThreadMarker, spacing: f64, align: HAlign, views: &[&NSView]) -> Retained<NSStackView> {
    let alignment = match align {
        HAlign::Leading => NSLayoutAttribute::Leading,
        HAlign::Center => NSLayoutAttribute::CenterX,
        HAlign::Trailing => NSLayoutAttribute::Trailing,
    };
    stack(mtm, NSUserInterfaceLayoutOrientation::Vertical, alignment, spacing, views)
}

fn stack(
    mtm: MainThreadMarker,
    orientation: NSUserInterfaceLayoutOrientation,
    alignment: NSLayoutAttribute,
    spacing: f64,
    views: &[&NSView],
) -> Retained<NSStackView> {
    let stack = NSStackView::new(mtm);
    stack.setTranslatesAutoresizingMaskIntoConstraints(false);
    stack.setOrientation(orientation);
    stack.setAlignment(alignment);
    stack.setDistribution(NSStackViewDistribution::Fill);
    stack.setSpacing(spacing);
    for axis in [NSLayoutConstraintOrientation::Horizontal, NSLayoutConstraintOrientation::Vertical] {
        stack.setHuggingPriority_forOrientation(STACK_FIT, axis);
    }
    let mut first_spacer: Option<Retained<NSLayoutDimension>> = None;
    for view in views {
        stack.addArrangedSubview(view);
        if view.downcast_ref::<Spacer>().is_none() {
            continue;
        }
        let length = if orientation == NSUserInterfaceLayoutOrientation::Horizontal {
            view.widthAnchor()
        } else {
            view.heightAnchor()
        };
        // Several spacers share the free space equally.
        match &first_spacer {
            Some(first) => activate(&[length.constraintEqualToAnchor(first)]),
            None => {
                activate(&[stretched(&length)]);
                first_spacer = Some(length);
            }
        }
    }
    stack
}

/// Pulls `length` outward as far as the surroundings allow.
fn stretched(length: &NSLayoutDimension) -> Retained<NSLayoutConstraint> {
    with_priority(length.constraintEqualToConstant(10_000.0), STRETCH)
}

define_class!(
    // SAFETY: NSView has no subclassing requirements beyond those met here; Spacer does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    struct Spacer;
);

/// A view that takes up the free space of an `hstack` or `vstack`.
pub fn spacer(mtm: MainThreadMarker) -> Retained<NSView> {
    let this = Spacer::alloc(mtm).set_ivars(());
    // SAFETY: `init` is NSView's initializer.
    let this: Retained<Spacer> = unsafe { msg_send![super(this), init] };
    this.setTranslatesAutoresizingMaskIntoConstraints(false);
    this.into_super()
}

/// A thin separator line across a `vstack` (horizontal) or `hstack` (vertical).
pub fn divider(mtm: MainThreadMarker, vertical: bool) -> Retained<NSView> {
    let line = NSBox::new(mtm);
    line.setBoxType(NSBoxType::Separator);
    line.setTranslatesAutoresizingMaskIntoConstraints(false);
    let (thickness, length) =
        if vertical { (line.widthAnchor(), line.heightAnchor()) } else { (line.heightAnchor(), line.widthAnchor()) };
    activate(&[thickness.constraintEqualToConstant(1.0), stretched(&length)]);
    line.into_super()
}

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub struct Insets {
    pub top: f64,
    pub leading: f64,
    pub bottom: f64,
    pub trailing: f64,
}

impl Insets {
    pub const fn all(value: f64) -> Self {
        Insets { top: value, leading: value, bottom: value, trailing: value }
    }

    pub const fn symmetric(horizontal: f64, vertical: f64) -> Self {
        Insets { top: vertical, leading: horizontal, bottom: vertical, trailing: horizontal }
    }
}

/// `content` with empty space around it.
pub fn padded(mtm: MainThreadMarker, content: &NSView, insets: Insets) -> Retained<NSView> {
    let view = plain_view(mtm);
    fill(&view, content, insets);
    view
}

/// Pins the size of `view` with constraints.
pub fn fix_size(view: &NSView, width: Option<f64>, height: Option<f64>) {
    view.setTranslatesAutoresizingMaskIntoConstraints(false);
    if let Some(width) = width {
        activate(&[view.widthAnchor().constraintEqualToConstant(width)]);
    }
    if let Some(height) = height {
        activate(&[view.heightAnchor().constraintEqualToConstant(height)]);
    }
}

/// Adds `child` to `parent` and pins all four edges with `insets`.
pub fn fill(parent: &NSView, child: &NSView, insets: Insets) {
    child.setTranslatesAutoresizingMaskIntoConstraints(false);
    parent.addSubview(child);
    activate(&[
        child.leadingAnchor().constraintEqualToAnchor_constant(&parent.leadingAnchor(), insets.leading),
        child.trailingAnchor().constraintEqualToAnchor_constant(&parent.trailingAnchor(), -insets.trailing),
        child.topAnchor().constraintEqualToAnchor_constant(&parent.topAnchor(), insets.top),
        child.bottomAnchor().constraintEqualToAnchor_constant(&parent.bottomAnchor(), -insets.bottom),
    ]);
}

/// An empty view for use with constraints.
pub(super) fn plain_view(mtm: MainThreadMarker) -> Retained<NSView> {
    let view = NSView::new(mtm);
    view.setTranslatesAutoresizingMaskIntoConstraints(false);
    view
}

pub(super) fn activate(constraints: &[Retained<NSLayoutConstraint>]) {
    NSLayoutConstraint::activateConstraints(&NSArray::from_retained_slice(constraints));
}

pub(super) fn with_priority(
    constraint: Retained<NSLayoutConstraint>,
    priority: NSLayoutPriority,
) -> Retained<NSLayoutConstraint> {
    constraint.setPriority(priority);
    constraint
}

fn hug(view: &NSView) {
    for axis in [NSLayoutConstraintOrientation::Horizontal, NSLayoutConstraintOrientation::Vertical] {
        view.setContentHuggingPriority_forOrientation(HUG, axis);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ButtonStyle {
    Glass,
    /// Glass in the tint color, white text.
    Prominent,
    /// An ordinary push button.
    Standard,
    /// No background: an icon or text in the secondary color.
    Borderless,
    /// Text in the accent color.
    Link,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ButtonShape {
    Capsule,
    Circle,
    Rounded(f64),
}

#[derive(Clone)]
pub struct ButtonSpec {
    /// Empty for an icon-only button.
    pub title: String,
    pub symbol: Option<&'static str>,
    pub font: Font,
    pub style: ButtonStyle,
    pub shape: ButtonShape,
    pub small: bool,
    /// The color of a prominent button; the accent color when `None`.
    pub tint: Option<Retained<NSColor>>,
    /// Width and height of the label inside the button, when it is not sized by its content.
    pub label_size: Option<(f64, f64)>,
    /// Tooltip; empty for none.
    pub help: String,
    /// Key equivalent, e.g. "\r" or "\u{1b}"; empty for none.
    pub key: &'static str,
    /// Acts on the press instead of the release, so that one drag can open the menu and pick from it.
    pub opens_menu: bool,
    pub action: Action,
}

impl ButtonSpec {
    pub fn text(title: impl Into<String>, style: ButtonStyle, action: Action) -> Self {
        ButtonSpec {
            title: title.into(),
            symbol: None,
            font: Font::BODY,
            style,
            shape: ButtonShape::Capsule,
            small: false,
            tint: None,
            label_size: None,
            help: String::new(),
            key: "",
            opens_menu: false,
            action,
        }
    }

    /// A round icon button.
    pub fn icon(symbol: &'static str, help: impl Into<String>, style: ButtonStyle, action: Action) -> Self {
        ButtonSpec {
            symbol: Some(symbol),
            shape: ButtonShape::Circle,
            help: help.into(),
            ..ButtonSpec::text("", style, action)
        }
    }
}

/// A button. It accepts the first mouse click in an inactive window.
pub fn button(mtm: MainThreadMarker, spec: ButtonSpec) -> Retained<NSButton> {
    let has_glass = available!(macos = 26.0);
    let is_glass = matches!(spec.style, ButtonStyle::Glass | ButtonStyle::Prominent);
    let has_bezel = is_glass || spec.style == ButtonStyle::Standard;
    let is_circle = is_glass && spec.shape == ButtonShape::Circle;
    // The space a SwiftUI button leaves around its label.
    let padding = match (has_bezel, is_circle, spec.small) {
        (false, ..) => CGSize::ZERO,
        (true, true, false) => CGSize::new(4.0, 4.0),
        (true, true, true) => CGSize::new(3.0, 3.0),
        (true, false, false) => CGSize::new(12.0, 4.0),
        (true, false, true) => CGSize::new(10.0, 3.0),
    };

    let this = ActionButton::alloc(mtm).set_ivars(ActionButtonIvars {
        action: spec.action,
        opens_menu: spec.opens_menu,
        label: spec.label_size.map(|(width, height)| CGSize::new(width, height)),
        is_circle,
        padding,
    });
    // SAFETY: `init` is NSButton's initializer.
    let this: Retained<ActionButton> = unsafe { msg_send![super(this), init] };
    this.setTranslatesAutoresizingMaskIntoConstraints(false);
    this.setButtonType(NSButtonType::MomentaryPushIn);
    if spec.small {
        this.setControlSize(NSControlSize::Small);
    }
    if has_bezel {
        this.setBezelStyle(if is_glass && has_glass {
            NSBezelStyle::Glass
        } else if is_circle {
            NSBezelStyle::Circular
        } else if spec.label_size.is_some() {
            NSBezelStyle::FlexiblePush
        } else {
            NSBezelStyle::Push
        });
    } else {
        this.setBordered(false);
        let ink = if spec.style == ButtonStyle::Link { Ink::Tint } else { Ink::Secondary };
        this.setContentTintColor(Some(&ink.color()));
    }
    if is_glass && has_glass {
        this.setBorderShape(match spec.shape {
            ButtonShape::Capsule => NSControlBorderShape::Capsule,
            ButtonShape::Circle => NSControlBorderShape::Circle,
            ButtonShape::Rounded(_) => NSControlBorderShape::RoundedRectangle,
        });
    }
    if spec.style == ButtonStyle::Prominent {
        this.setBezelColor(Some(&spec.tint.unwrap_or_else(NSColor::controlAccentColor)));
        if has_glass {
            this.setTintProminence(NSTintProminence::Primary);
        }
    }

    // A small control has a smaller label, unless the caller chose its font.
    let font = if spec.small && spec.font == Font::BODY { Font::SUBHEADLINE } else { spec.font };
    this.setFont(Some(&font.ns()));
    this.setTitle(&NSString::from_str(&spec.title));
    if let Some(name) = spec.symbol {
        this.setImage(symbol_image(name, font.size, font.weight).as_deref());
        this.setImageHugsTitle(true);
        this.setImagePosition(if spec.title.is_empty() {
            NSCellImagePosition::ImageOnly
        } else {
            NSCellImagePosition::ImageLeading
        });
    }
    if !spec.help.is_empty() {
        let help = NSString::from_str(&spec.help);
        this.setToolTip(Some(&help));
        if spec.title.is_empty() {
            this.setAccessibilityLabel(Some(&help));
        }
    }
    if !spec.key.is_empty() {
        this.setKeyEquivalent(&NSString::from_str(spec.key));
    }
    connect(&this);
    hug(&this);
    this.into_super()
}

/// Makes a button its own target.
fn connect(button: &NSButton) {
    // SAFETY: a target is not retained, and both button classes implement `runAction:`.
    unsafe {
        button.setTarget(Some(button));
        button.setAction(Some(sel!(runAction:)));
    }
}

struct ActionButtonIvars {
    action: Action,
    opens_menu: bool,
    label: Option<CGSize>,
    is_circle: bool,
    /// The space between the label and the edge, on each side.
    padding: CGSize,
}

define_class!(
    // SAFETY: NSButton has no subclassing requirements beyond those met here; ActionButton does not implement Drop.
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ActionButtonIvars]
    struct ActionButton;

    impl ActionButton {
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(intrinsicContentSize))]
        fn intrinsic_content_size(&self) -> NSSize {
            // SAFETY: calls the overridden method with its own signature.
            let natural: NSSize = unsafe { msg_send![super(self), intrinsicContentSize] };
            let ivars = self.ivars();
            let label = match ivars.label {
                Some(label) => label,
                None if ivars.is_circle => {
                    let icon = self.image().map_or(CGSize::ZERO, |image| image.size());
                    let side = icon.width.max(icon.height);
                    CGSize::new(side, side)
                }
                None => return natural,
            };
            let size = CGSize::new(label.width + 2.0 * ivars.padding.width, label.height + 2.0 * ivars.padding.height);
            if self.imagePosition() == NSCellImagePosition::ImageOnly {
                size
            } else {
                // A title that needs more room gets it.
                CGSize::new(size.width.max(natural.width), size.height)
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if !self.ivars().opens_menu {
                // SAFETY: calls the overridden method with its own signature.
                let _: () = unsafe { msg_send![super(self), mouseDown: event] };
            } else if self.isEnabled() {
                let this = self.retain();
                this.highlight(true);
                // Returns once the menu is closed.
                this.run();
                this.highlight(false);
            }
        }

        #[unsafe(method(runAction:))]
        fn run_action(&self, _sender: Option<&AnyObject>) {
            self.run();
        }
    }
);

impl ActionButton {
    fn run(&self) {
        keep_for_event(self);
        let action = self.ivars().action.clone();
        action();
    }
}

/// Keeps `object` alive until the current event has been handled, because its own action may be what drops it.
pub(super) fn keep_for_event<T: Message>(object: &T) {
    let _ = Retained::autorelease_ptr(object.retain());
}

/// A glass button with any content in it, stretched to the width it is given. VoiceOver reads `name`.
pub fn tile(
    mtm: MainThreadMarker,
    content: &NSView,
    radius: f64,
    name: &str,
    help: &str,
    action: Action,
) -> Retained<NSView> {
    const PADDING: CGSize = CGSize::new(12.0, 4.0);
    /// Pulls the edges in around the content; weaker than the content's own size.
    const FIT: NSLayoutPriority = 150.0;

    let highlight = FillView::new(mtm, Ink::Primary.color(), Corner::Radius(radius));
    highlight.setAlphaValue(0.0);
    let inner = plain_view(mtm);
    fill(&inner, &highlight, Insets::default());
    content.setTranslatesAutoresizingMaskIntoConstraints(false);
    inner.addSubview(content);
    let (leading, top) = (content.leadingAnchor(), content.topAnchor());
    let (inner_leading, inner_top) = (inner.leadingAnchor(), inner.topAnchor());
    activate(&[
        content.centerXAnchor().constraintEqualToAnchor(&inner.centerXAnchor()),
        content.centerYAnchor().constraintEqualToAnchor(&inner.centerYAnchor()),
        leading.constraintGreaterThanOrEqualToAnchor_constant(&inner_leading, PADDING.width),
        top.constraintGreaterThanOrEqualToAnchor_constant(&inner_top, PADDING.height),
        with_priority(leading.constraintEqualToAnchor_constant(&inner_leading, PADDING.width), FIT),
        with_priority(top.constraintEqualToAnchor_constant(&inner_top, PADDING.height), FIT),
    ]);
    let surface = glass(mtm, &inner, Corner::Radius(radius), None);
    let kind = PressKind { takes_focus: true, radius, ..PressKind::default() };
    let tile = PressView::new(mtm, &surface, Some(highlight), kind, action);
    tile.setToolTip(Some(&NSString::from_str(help)));
    tile.setAccessibilityLabel(Some(&NSString::from_str(name)));
    tile.setAccessibilityHelp(Some(&NSString::from_str(help)));
    tile.into_super()
}

/// `content` as a button without decoration. The caller gives it an accessibility label.
pub fn plain_button(mtm: MainThreadMarker, content: &NSView, action: Action) -> Retained<NSView> {
    let kind = PressKind { takes_focus: true, radius: 4.0, ..PressKind::default() };
    PressView::new(mtm, content, None, kind, action).into_super()
}

/// `content` as a button that only takes clicks inside its circle, and never the keyboard focus.
pub fn round_button(mtm: MainThreadMarker, content: &NSView, help: &str, action: Action) -> Retained<NSView> {
    let button = PressView::new(mtm, content, None, PressKind { is_round: true, ..PressKind::default() }, action);
    let help = NSString::from_str(help);
    button.setToolTip(Some(&help));
    button.setAccessibilityLabel(Some(&help));
    button.into_super()
}

/// Like `round_button`, for an action that opens a menu: it runs on the press. VoiceOver reads `name`.
pub fn round_menu_button(mtm: MainThreadMarker, content: &NSView, name: &str, open: Action) -> Retained<NSView> {
    let kind = PressKind { is_round: true, opens_menu: true, ..PressKind::default() };
    let button = PressView::new(mtm, content, None, kind, open);
    button.setAccessibilityLabel(Some(&NSString::from_str(name)));
    // SAFETY: the constant is immutable.
    button.setAccessibilityRole(Some(unsafe { NSAccessibilityMenuButtonRole }));
    button.into_super()
}

#[derive(Clone, Copy, Default)]
struct PressKind {
    /// Only the circle inside the view takes clicks.
    is_round: bool,
    /// Acts on the press instead of the release.
    opens_menu: bool,
    /// Can be reached with Tab when macOS has keyboard navigation turned on.
    takes_focus: bool,
    /// The corners of the focus ring.
    radius: f64,
}

struct PressViewIvars {
    action: Action,
    kind: PressKind,
    content: Retained<NSView>,
    /// Shows hovering and pressing; without one, pressing dims the content.
    highlight: Option<Retained<FillView>>,
    hovering: Cell<bool>,
    pressed: Cell<bool>,
}

define_class!(
    /// Turns the view inside it into a button.
    // SAFETY: NSView has no subclassing requirements beyond those met here; PressView does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = PressViewIvars]
    struct PressView;

    impl PressView {
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            // SAFETY: calls the overridden method with its own signature.
            let hit: Option<Retained<NSView>> = unsafe { msg_send![super(self), hitTest: point] };
            hit.filter(|_| !self.ivars().kind.is_round || circle_takes(self, point))
                .map(|_| self.retain().into_super())
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            false
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            self.set_pressed(true);
            if self.ivars().kind.opens_menu {
                let this = self.retain();
                // Returns once the menu is closed.
                this.run_action();
                this.set_pressed(false);
            }
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            if !self.ivars().kind.opens_menu {
                self.set_pressed(self.is_under(event));
            }
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            if !self.ivars().kind.opens_menu {
                self.set_pressed(false);
                if self.is_under(event) {
                    self.run_action();
                }
            }
        }

        // Clicks don't move the focus; only Tab does.
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            let app = NSApplication::sharedApplication(self.mtm());
            self.ivars().kind.takes_focus
                && app.isFullKeyboardAccessEnabled()
                && app.currentEvent().is_none_or(|event| event.r#type() != NSEventType::LeftMouseDown)
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if event.charactersIgnoringModifiers().is_some_and(|keys| keys.to_string() == " ") {
                self.run_action();
            } else {
                // SAFETY: calls the overridden method with its own signature.
                let _: () = unsafe { msg_send![super(self), keyDown: event] };
            }
        }

        #[unsafe(method(focusRingMaskBounds))]
        fn focus_ring_bounds(&self) -> CGRect {
            self.bounds()
        }

        #[unsafe(method(drawFocusRingMask))]
        fn draw_focus_ring(&self) {
            let radius = self.ivars().kind.radius;
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(self.bounds(), radius, radius).fill();
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.ivars().hovering.set(true);
            self.update_look();
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.ivars().hovering.set(false);
            self.update_look();
        }

        #[unsafe(method(accessibilityPerformPress))]
        fn accessibility_perform_press(&self) -> bool {
            self.run_action();
            true
        }
    }
);

impl PressView {
    fn new(
        mtm: MainThreadMarker,
        content: &NSView,
        highlight: Option<Retained<FillView>>,
        kind: PressKind,
        action: Action,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(PressViewIvars {
            action,
            kind,
            content: content.retain(),
            highlight,
            hovering: Cell::new(false),
            pressed: Cell::new(false),
        });
        // SAFETY: `init` is NSView's initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.setTranslatesAutoresizingMaskIntoConstraints(false);
        fill(&this, content, Insets::default());
        track_hover(&this);
        this.setFocusRingType(NSFocusRingType::Exterior);
        be_button(&this);
        this
    }

    fn is_under(&self, event: &NSEvent) -> bool {
        let point = self.convertPoint_fromView(event.locationInWindow(), None);
        if self.ivars().kind.is_round {
            is_in_circle(self.bounds(), point)
        } else {
            self.mouse_inRect(point, self.bounds())
        }
    }

    fn set_pressed(&self, pressed: bool) {
        if self.ivars().pressed.replace(pressed) != pressed {
            self.update_look();
        }
    }

    fn update_look(&self) {
        let ivars = self.ivars();
        let pressed = ivars.pressed.get();
        match &ivars.highlight {
            Some(highlight) => fade(
                highlight,
                match (pressed, ivars.hovering.get()) {
                    (true, _) => 0.16,
                    (false, true) => 0.07,
                    (false, false) => 0.0,
                },
                HOVER_FADE,
            ),
            None => dim_pressed(&ivars.content, pressed),
        }
    }

    fn run_action(&self) {
        keep_for_event(self);
        let action = self.ivars().action.clone();
        action();
    }
}

fn fade(view: &NSView, alpha: f64, duration: f64) {
    animate(duration, None, || view.animator().setAlphaValue(alpha));
}

/// Shows that the button whose content is `view` is pressed, or no longer is.
pub(super) fn dim_pressed(view: &NSView, pressed: bool) {
    fade(view, if pressed { PRESSED_ALPHA } else { 1.0 }, HOVER_FADE);
}

/// Presents `view` to VoiceOver as a button. The view implements `accessibilityPerformPress`.
pub(super) fn be_button(view: &NSView) {
    view.setAccessibilityElement(true);
    // SAFETY: the constant is immutable.
    view.setAccessibilityRole(Some(unsafe { NSAccessibilityButtonRole }));
}

fn is_in_circle(bounds: CGRect, point: CGPoint) -> bool {
    let center = CGPoint::new(bounds.mid_x(), bounds.mid_y());
    point.distance(center) <= bounds.width().min(bounds.height()) / 2.0
}

/// Whether `point`, as `hitTest:` gets it, is in the circle inside `view`.
fn circle_takes(view: &NSView, point: CGPoint) -> bool {
    // SAFETY: the superview is retained right away.
    let superview = unsafe { view.superview() };
    is_in_circle(view.bounds(), view.convertPoint_fromView(point, superview.as_deref()))
}

/// Sends `mouseEntered:` and `mouseExited:` to `view`, also while the app is in the background.
pub(super) fn track_hover(view: &NSView) {
    track(view, NSTrackingAreaOptions::MouseEnteredAndExited);
}

fn track(view: &NSView, events: NSTrackingAreaOptions) {
    let options = events | NSTrackingAreaOptions::ActiveAlways | NSTrackingAreaOptions::InVisibleRect;
    // SAFETY: the owner is the view that holds the area, and there is no user info.
    let area = unsafe {
        NSTrackingArea::initWithRect_options_owner_userInfo(view.mtm().alloc(), CGRect::ZERO, options, Some(view), None)
    };
    view.addTrackingArea(&area);
}

/// Whether `view` is a button, or part of one, inside `root`.
pub(super) fn is_in_button(view: &NSView, root: &NSView) -> bool {
    let mut current = Some(view.retain());
    while let Some(view) = current {
        if view.downcast_ref::<NSButton>().is_some() || view.downcast_ref::<PressView>().is_some() {
            return true;
        }
        if *view == *root {
            return false;
        }
        // SAFETY: the superview is retained right away, and no view is removed in between.
        current = unsafe { view.superview() };
    }
    false
}

pub struct IconButtonIvars {
    action: Action,
    circle: Retained<FillView>,
    icon: Retained<NSImageView>,
    selected: Cell<bool>,
    hovering: Cell<bool>,
    pressed: Cell<bool>,
}

define_class!(
    /// A round toolbar button: 30×30 pt, highlighted under the pointer, filled with the accent color when selected. It
    /// never takes the keyboard focus.
    // SAFETY: NSButton has no subclassing requirements beyond those met here; IconButton does not implement Drop.
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[ivars = IconButtonIvars]
    pub struct IconButton;

    impl IconButton {
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            // SAFETY: calls the overridden method with its own signature.
            let hit: Option<Retained<NSView>> = unsafe { msg_send![super(self), hitTest: point] };
            hit.filter(|_| circle_takes(self, point)).map(|_| self.retain().into_super().into_super().into_super())
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(setEnabled:))]
        fn change_enabled(&self, enabled: bool) {
            // SAFETY: calls the overridden method with its own signature.
            let _: () = unsafe { msg_send![super(self), setEnabled: enabled] };
            self.update_look(HOVER_FADE);
        }

        // NSButton would follow the mouse in a loop of its own, without a way to show the press.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            self.set_pressed(self.isEnabled());
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            self.set_pressed(self.isEnabled() && self.is_under(event));
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            self.set_pressed(false);
            if self.isEnabled() && self.is_under(event) {
                self.run();
            }
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, event: &NSEvent) {
            self.set_hovering(self.is_under(event));
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            self.set_hovering(self.is_under(event));
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.set_hovering(false);
        }

        #[unsafe(method(runAction:))]
        fn run_action(&self, _sender: Option<&AnyObject>) {
            self.run();
        }
    }
);

impl IconButton {
    /// `icon` is a template image. `setEnabled(false)` dims the button; `setToolTip` changes its help.
    pub fn new(mtm: MainThreadMarker, icon: &NSImage, help: &str, action: Action) -> Retained<Self> {
        let circle = FillView::new(mtm, Ink::Primary.color(), Corner::Capsule);
        circle.setAlphaValue(0.0);
        let this = Self::alloc(mtm).set_ivars(IconButtonIvars {
            action,
            circle: circle.clone(),
            icon: image_view(mtm, Some(icon)),
            selected: Cell::new(false),
            hovering: Cell::new(false),
            pressed: Cell::new(false),
        });
        // SAFETY: `init` is NSButton's initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.setRefusesFirstResponder(true);
        this.setButtonType(NSButtonType::MomentaryPushIn);
        this.setTitle(ns_string!(""));
        this.setBordered(false);
        // The subviews are all there is to see; the button itself only tracks the mouse.
        this.setTransparent(true);
        fix_size(&this, Some(30.0), Some(30.0));
        fill(&this, &circle, Insets::default());
        let icon = &this.ivars().icon;
        this.addSubview(icon);
        activate(&[
            icon.centerXAnchor().constraintEqualToAnchor(&this.centerXAnchor()),
            icon.centerYAnchor().constraintEqualToAnchor(&this.centerYAnchor()),
        ]);
        let help = NSString::from_str(help);
        this.setToolTip(Some(&help));
        this.setAccessibilityLabel(Some(&help));
        connect(&this);
        track(&this, NSTrackingAreaOptions::MouseEnteredAndExited | NSTrackingAreaOptions::MouseMoved);
        this.update_look(0.0);
        this
    }

    fn run(&self) {
        keep_for_event(self);
        let action = self.ivars().action.clone();
        action();
    }

    fn is_under(&self, event: &NSEvent) -> bool {
        is_in_circle(self.bounds(), self.convertPoint_fromView(event.locationInWindow(), None))
    }

    fn set_hovering(&self, hovering: bool) {
        if self.ivars().hovering.replace(hovering) != hovering {
            self.update_look(HOVER_FADE);
        }
    }

    fn set_pressed(&self, pressed: bool) {
        if self.ivars().pressed.replace(pressed) != pressed {
            self.update_look(HOVER_FADE);
        }
    }

    pub fn set_icon(&self, icon: &NSImage) {
        self.ivars().icon.setImage(Some(icon));
    }

    pub fn set_selected(&self, selected: bool) {
        if self.ivars().selected.replace(selected) != selected {
            self.update_look(SELECTION_FADE);
        }
    }

    fn update_look(&self, duration: f64) {
        let ivars = self.ivars();
        let enabled = self.isEnabled();
        let selected = ivars.selected.get();
        ivars.icon.setContentTintColor(Some(&if selected { Ink::White } else { Ink::Primary }.color()));
        self.setAlphaValue(match (enabled, ivars.pressed.get()) {
            (false, _) => 0.35,
            (true, true) => PRESSED_ALPHA,
            (true, false) => 1.0,
        });
        // A circle that fades out keeps the color it had.
        let opacity = if selected {
            ivars.circle.set_color(Ink::Tint.color());
            1.0
        } else if ivars.hovering.get() && enabled {
            ivars.circle.set_color(Ink::Primary.color());
            0.12
        } else {
            0.0
        };
        fade(&ivars.circle, opacity, duration);
    }
}

pub(super) struct ActionTargetIvars {
    action: Action,
}

define_class!(
    /// The target of a control or menu item that runs a closure. Controls don't retain their target, so the owner of
    /// the control keeps this too.
    // SAFETY: NSObject has no subclassing requirements; ActionTarget does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ActionTargetIvars]
    pub(super) struct ActionTarget;

    impl ActionTarget {
        #[unsafe(method(runAction:))]
        fn run_action(&self, sender: Option<&AnyObject>) {
            keep_for_event(self);
            if let Some(sender) = sender {
                keep_for_event(sender);
            }
            let action = self.ivars().action.clone();
            action();
        }
    }
);

impl ActionTarget {
    fn new(mtm: MainThreadMarker, action: Action) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ActionTargetIvars { action });
        // SAFETY: `init` is NSObject's initializer.
        unsafe { msg_send![super(this), init] }
    }

    /// Runs `action` whenever the user changes `control`, for as long as the result lives.
    pub(super) fn attach(mtm: MainThreadMarker, control: &NSControl, action: Action) -> Retained<Self> {
        let this = Self::new(mtm, action);
        // SAFETY: a target is not retained, and ActionTarget implements `runAction:`.
        unsafe {
            control.setTarget(Some(&this));
            control.setAction(Some(sel!(runAction:)));
        }
        this
    }
}

/// A menu item that runs `action`.
pub fn menu_item(mtm: MainThreadMarker, title: &str, symbol: Option<&str>, action: Action) -> Retained<NSMenuItem> {
    let target = ActionTarget::new(mtm, action);
    // SAFETY: ActionTarget implements `runAction:`. The item doesn't retain its target, but it does retain the
    // represented object.
    let item = unsafe {
        let item = NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            Some(sel!(runAction:)),
            ns_string!(""),
        );
        item.setTarget(Some(&target));
        item.setRepresentedObject(Some(&target));
        item
    };
    if let Some(name) = symbol {
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None);
        item.setImage(image.as_deref());
    }
    item
}
