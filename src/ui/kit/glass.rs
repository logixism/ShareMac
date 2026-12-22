//! Liquid Glass on macOS 26, a translucent material before that.

use std::cell::RefCell;
use std::ptr;

use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, available, define_class, msg_send};
use objc2_app_kit::{
    NSColor, NSGlassEffectContainerView, NSGlassEffectView, NSShadow, NSView, NSVisualEffectBlendingMode,
    NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView,
};
use objc2_core_graphics::CGPath;
use objc2_foundation::NSPoint;
use objc2_quartz_core::kCACornerCurveContinuous;

use super::controls::{Insets, fill};
use crate::platform::CGSize;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Corner {
    Capsule,
    Radius(f64),
}

impl Corner {
    /// The radius for a view of `size`, never more than half its shorter side.
    fn radius(self, size: CGSize) -> f64 {
        let half = size.width.min(size.height) / 2.0;
        match self {
            Corner::Capsule => half,
            Corner::Radius(radius) => radius.min(half),
        }
    }
}

/// `content` on a glass background of the same size. The result is laid out with constraints and hugs `content`.
pub fn glass(mtm: MainThreadMarker, content: &NSView, corner: Corner, tint: Option<&NSColor>) -> Retained<NSView> {
    make_glass(mtm, content, corner, tint, false)
}

/// Like `glass`, for a background of controls: it responds to the pointer where macOS can do that.
pub fn interactive_glass(
    mtm: MainThreadMarker,
    content: &NSView,
    corner: Corner,
    tint: Option<&NSColor>,
) -> Retained<NSView> {
    make_glass(mtm, content, corner, tint, true)
}

fn make_glass(
    mtm: MainThreadMarker,
    content: &NSView,
    corner: Corner,
    tint: Option<&NSColor>,
    is_interactive: bool,
) -> Retained<NSView> {
    content.setTranslatesAutoresizingMaskIntoConstraints(false);
    if available!(macos = 26.0) {
        let glass = NSGlassEffectView::new(mtm);
        if is_interactive && available!(macos = 27.0) {
            // SAFETY: the property exists since macOS 27 and is a BOOL.
            let _: () = unsafe { msg_send![&*glass, setEffectIsInteractive: true] };
        }
        glass.setTintColor(tint);
        glass.setContentView(Some(content));
        let host = GlassHost::new(mtm, corner, Surface::Glass(glass.clone()));
        fill(&host, &glass, Insets::default());
        return host.into_super();
    }

    let shadow = NSView::new(mtm);
    shadow.setWantsLayer(true);
    shadow.setShadow(Some(&soft_shadow()));
    let effect = match tint {
        Some(_) => None,
        None => Some(material(mtm)),
    };
    let host = GlassHost::new(mtm, corner, Surface::Material { shadow: shadow.clone(), effect: effect.clone() });
    fill(&host, &shadow, Insets::default());
    if let Some(effect) = &effect {
        fill(&host, effect, Insets::default());
    }
    if let Some(tint) = tint {
        fill(&host, &FillView::new(mtm, tint.retain(), corner), Insets::default());
    }
    let border = FillView::border(mtm, NSColor::labelColor(), 0.5, corner);
    border.setAlphaValue(0.15);
    fill(&host, &border, Insets::default());
    fill(&host, content, Insets::default());
    host.into_super()
}

/// Lets the glass shapes inside `content` blend when they are closer than `spacing`.
pub fn container(mtm: MainThreadMarker, content: &NSView, spacing: f64) -> Retained<NSView> {
    content.setTranslatesAutoresizingMaskIntoConstraints(false);
    if available!(macos = 26.0) {
        let container = NSGlassEffectContainerView::new(mtm);
        container.setTranslatesAutoresizingMaskIntoConstraints(false);
        container.setSpacing(spacing);
        container.setContentView(Some(content));
        return container.into_super();
    }
    content.retain()
}

fn soft_shadow() -> Retained<NSShadow> {
    let shadow = NSShadow::new();
    shadow.setShadowColor(Some(&NSColor::blackColor().colorWithAlphaComponent(0.2)));
    shadow.setShadowBlurRadius(6.0);
    shadow.setShadowOffset(CGSize::new(0.0, -2.0));
    shadow
}

fn material(mtm: MainThreadMarker) -> Retained<NSVisualEffectView> {
    let effect = NSVisualEffectView::new(mtm);
    effect.setMaterial(NSVisualEffectMaterial::Popover);
    effect.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    effect.setState(NSVisualEffectState::Active);
    effect.setWantsLayer(true);
    if let Some(layer) = effect.layer() {
        layer.setMasksToBounds(true);
    }
    effect
}

/// What a `GlassHost` keeps rounded as its size changes.
enum Surface {
    Glass(Retained<NSGlassEffectView>),
    Material { shadow: Retained<NSView>, effect: Option<Retained<NSVisualEffectView>> },
}

struct GlassHostIvars {
    corner: Corner,
    surface: Surface,
}

define_class!(
    // SAFETY: NSView has no subclassing requirements beyond those met here; GlassHost does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = GlassHostIvars]
    struct GlassHost;

    impl GlassHost {
        #[unsafe(method(layout))]
        fn layout_surface(&self) {
            // SAFETY: calls the overridden method with its own signature.
            let _: () = unsafe { msg_send![super(self), layout] };
            let bounds = self.bounds();
            let ivars = self.ivars();
            let radius = ivars.corner.radius(bounds.size);
            match &ivars.surface {
                Surface::Glass(glass) => {
                    if glass.cornerRadius() != radius {
                        glass.setCornerRadius(radius);
                    }
                }
                Surface::Material { shadow, effect } => {
                    if let Some(layer) = shadow.layer() {
                        // SAFETY: a null transform means none.
                        let path = unsafe { CGPath::with_rounded_rect(bounds, radius, radius, ptr::null()) };
                        layer.setShadowPath(Some(&path));
                    }
                    if let Some(layer) = effect.as_ref().and_then(|effect| effect.layer()) {
                        layer.setCornerRadius(radius);
                    }
                }
            }
        }
    }
);

impl GlassHost {
    fn new(mtm: MainThreadMarker, corner: Corner, surface: Surface) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(GlassHostIvars { corner, surface });
        // SAFETY: `init` is NSView's initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.setTranslatesAutoresizingMaskIntoConstraints(false);
        this
    }
}

pub(super) struct FillViewIvars {
    color: RefCell<Retained<NSColor>>,
    /// 0 for a filled shape.
    border_width: f64,
    corner: Corner,
}

define_class!(
    /// A shape in one color, which follows the light and dark appearance. Clicks go through it.
    // SAFETY: NSView has no subclassing requirements beyond those met here; FillView does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = FillViewIvars]
    pub(super) struct FillView;

    impl FillView {
        #[unsafe(method(wantsUpdateLayer))]
        fn wants_update_layer(&self) -> bool {
            true
        }

        // AppKit calls this with the view's appearance in effect, so a system color resolves to the right variant.
        #[unsafe(method(updateLayer))]
        fn update_layer(&self) {
            let Some(layer) = self.layer() else { return };
            let ivars = self.ivars();
            let color = ivars.color.borrow().clone();
            if ivars.border_width > 0.0 {
                layer.setBorderWidth(ivars.border_width);
                layer.setBorderColor(Some(&color.CGColor()));
            } else {
                layer.setBackgroundColor(Some(&color.CGColor()));
            }
            layer.setCornerRadius(ivars.corner.radius(self.bounds().size));
            if ivars.corner != Corner::Capsule {
                // SAFETY: the constant is immutable.
                layer.setCornerCurve(unsafe { kCACornerCurveContinuous });
            }
        }

        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> Option<Retained<NSView>> {
            None
        }
    }
);

impl FillView {
    pub(super) fn new(mtm: MainThreadMarker, color: Retained<NSColor>, corner: Corner) -> Retained<Self> {
        Self::border(mtm, color, 0.0, corner)
    }

    fn border(mtm: MainThreadMarker, color: Retained<NSColor>, width: f64, corner: Corner) -> Retained<Self> {
        let ivars = FillViewIvars { color: RefCell::new(color), border_width: width, corner };
        let this = Self::alloc(mtm).set_ivars(ivars);
        // SAFETY: `init` is NSView's initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.setTranslatesAutoresizingMaskIntoConstraints(false);
        this.setWantsLayer(true);
        this
    }

    pub(super) fn set_color(&self, color: Retained<NSColor>) {
        self.ivars().color.replace(color);
        self.setNeedsDisplay(true);
    }
}
