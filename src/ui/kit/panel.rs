//! Borderless, transparent floating panels whose content draws its own glass.

use std::cell::{Cell, RefCell};

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send};
use objc2_app_kit::{
    NSAnimatablePropertyContainer, NSAnimationContext, NSBackingStoreType, NSColor, NSFloatingWindowLevel, NSPanel,
    NSView, NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowStyleMask,
};

use super::Action;
use super::controls::{activate, with_priority};
use crate::platform::{CGPoint, CGRect, CGSize};

pub struct GlassPanelIvars {
    allows_key: Cell<bool>,
    on_escape: RefCell<Option<Action>>,
}

define_class!(
    // SAFETY: NSPanel has no subclassing requirements beyond those met here; GlassPanel does not implement Drop.
    #[unsafe(super(NSPanel))]
    #[thread_kind = MainThreadOnly]
    #[ivars = GlassPanelIvars]
    pub struct GlassPanel;

    impl GlassPanel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            self.ivars().allows_key.get()
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main(&self) -> bool {
            false
        }

        #[unsafe(method(cancelOperation:))]
        fn cancel_operation(&self, _sender: Option<&AnyObject>) {
            let action = self.ivars().on_escape.borrow().clone();
            if let Some(action) = action {
                action();
            }
        }
    }
);

impl GlassPanel {
    /// A panel at the size of `content`. It floats above other windows and joins every space.
    pub fn new(mtm: MainThreadMarker, content: &NSView, allows_key: bool) -> Retained<Self> {
        let root = root_view(mtm, content);
        let ivars = GlassPanelIvars { allows_key: Cell::new(allows_key), on_escape: RefCell::new(None) };
        let this = Self::alloc(mtm).set_ivars(ivars);
        let frame = CGRect::new(CGPoint::ZERO, fitting_size(&root));
        let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
        // SAFETY: this is NSPanel's designated initializer, with arguments of the declared types.
        let this: Retained<Self> = unsafe {
            msg_send![
                super(this),
                initWithContentRect: frame,
                styleMask: style,
                backing: NSBackingStoreType::Buffered,
                defer: false
            ]
        };
        this.setOpaque(false);
        this.setBackgroundColor(Some(&NSColor::clearColor()));
        this.setHasShadow(false);
        this.setLevel(NSFloatingWindowLevel);
        // SAFETY: the panel is owned by its `Retained` references, so closing must not release it.
        unsafe { this.setReleasedWhenClosed(false) };
        this.setHidesOnDeactivate(false);
        this.setMovableByWindowBackground(true);
        this.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        this.setAnimationBehavior(NSWindowAnimationBehavior::UtilityWindow);
        this.setContentView(Some(&root));
        this
    }

    pub fn set_on_escape(&self, action: Action) {
        self.ivars().on_escape.replace(Some(action));
    }

    /// Resizes the panel to its content, keeping the top-left corner in place.
    pub fn fit_to_content(&self) {
        let Some(root) = self.contentView() else { return };
        let size = fitting_size(&root);
        let old = self.frame();
        let top = old.origin.y + old.size.height;
        self.setFrame_display(CGRect::new(CGPoint::new(old.origin.x, top - size.height), size), true);
    }

    pub fn fade_in(&self) {
        self.setAlphaValue(0.0);
        self.orderFrontRegardless();
        animate(0.18, None, || self.animator().setAlphaValue(1.0));
    }

    /// Fades out, orders the panel out, then calls `then`.
    pub fn fade_out(&self, then: impl FnOnce() + 'static) {
        // The panel stays alive until it is off the screen, also when its owner lets go of it now.
        let panel = self.retain();
        let then = Cell::new(Some(then));
        let done = RcBlock::new(move || {
            panel.orderOut(None);
            if let Some(then) = then.take() {
                then();
            }
        });
        animate(0.2, Some(&done), || self.animator().setAlphaValue(0.0));
    }
}

/// Runs `changes` on animator proxies over `duration` seconds, and `then` at the end.
pub(super) fn animate(duration: f64, then: Option<&DynBlock<dyn Fn()>>, changes: impl FnOnce()) {
    NSAnimationContext::beginGrouping();
    let context = NSAnimationContext::currentContext();
    context.setDuration(duration);
    if then.is_some() {
        context.setCompletionHandler(then);
    }
    changes();
    NSAnimationContext::endGrouping();
}

/// Wraps the content of a panel. The content sticks to the top-left corner and gives way at the other edges, so it can
/// outgrow the panel until `fit_to_content` catches up.
fn root_view(mtm: MainThreadMarker, content: &NSView) -> Retained<NSView> {
    let root = NSView::new(mtm);
    content.setTranslatesAutoresizingMaskIntoConstraints(false);
    root.addSubview(content);
    // Weaker than any label's resistance to being cut off.
    const LOOSE: f32 = 480.0;
    activate(&[
        content.leadingAnchor().constraintEqualToAnchor(&root.leadingAnchor()),
        content.topAnchor().constraintEqualToAnchor(&root.topAnchor()),
        with_priority(content.trailingAnchor().constraintEqualToAnchor(&root.trailingAnchor()), LOOSE),
        with_priority(content.bottomAnchor().constraintEqualToAnchor(&root.bottomAnchor()), LOOSE),
    ]);
    root
}

fn fitting_size(root: &NSView) -> CGSize {
    let size = root.fittingSize();
    CGSize::new(size.width.ceil(), size.height.ceil())
}
