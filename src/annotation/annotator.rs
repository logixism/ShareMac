//! The editing state shared by the annotation canvas and its toolbar.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2_foundation::{NSData, NSNumber, NSString, NSUserDefaults, ns_string};
use uuid::Uuid;

use super::annotation::{Annotation, AnnotationTool, AnnotatorAction, TextStyle};
use crate::platform::CGPoint;
use crate::platform::graphics::Color;
use crate::platform::observe::Observers;
use crate::platform::task::{self, Task};

pub const PALETTE: [Color; 9] = [
    Color::rgb(1.00, 0.23, 0.19),
    Color::rgb(1.00, 0.58, 0.00),
    Color::rgb(1.00, 0.80, 0.00),
    Color::rgb(0.20, 0.78, 0.35),
    Color::rgb(0.00, 0.48, 1.00),
    Color::rgb(0.69, 0.32, 0.87),
    Color::rgb(1.00, 0.18, 0.57),
    Color::WHITE,
    Color::BLACK,
];

/// How many steps can be undone.
const UNDO_DEPTH: usize = 200;
/// Style changes to one annotation that follow each other this closely are one undo step.
const STYLE_EDIT_GAP: Duration = Duration::from_millis(600);
/// How long the size preview stays after the slider is released.
const SIZE_PREVIEW_LINGER: Duration = Duration::from_millis(700);

pub struct Annotator {
    pub changed: Observers,
    /// Receives toolbar actions (copy, save, pin…).
    pub action_handler: RefCell<Option<Rc<dyn Fn(AnnotatorAction)>>>,
    /// Re-renders pixelate/blur content after a change of position or strength.
    pub effect_refresher: RefCell<Option<Rc<dyn Fn(&mut Annotation)>>>,
    tool: Cell<AnnotationTool>,
    color: Cell<Color>,
    size: Cell<f64>,
    filled: Cell<bool>,
    text_style: Cell<TextStyle>,
    selected_id: Cell<Option<Uuid>>,
    annotations: RefCell<Rc<Vec<Annotation>>>,
    undo_stack: RefCell<Vec<Rc<Vec<Annotation>>>>,
    redo_stack: RefCell<Vec<Rc<Vec<Annotation>>>>,
    /// Set while the toolbar takes over the style of a newly selected annotation, which is not an edit.
    suppress_style_updates: Cell<bool>,
    last_style_edit: Cell<Option<(Uuid, Instant)>>,
    previewing_size: Cell<bool>,
    size_preview_hide: RefCell<Option<Task>>,
}

fn fill_key(tool: AnnotationTool) -> Retained<NSString> {
    NSString::from_str(&format!("annotator.filled.{}", tool.raw()))
}

fn stored_number(key: &NSString) -> Option<Retained<NSNumber>> {
    NSUserDefaults::standardUserDefaults().objectForKey(key)?.downcast().ok()
}

/// Arrows default to a solid head; shapes and text default to outline / no background.
fn stored_fill(tool: AnnotationTool) -> bool {
    stored_number(&fill_key(tool)).map_or(tool == AnnotationTool::Arrow, |n| n.boolValue())
}

impl Annotator {
    /// The tool and styles the user worked with last, and no annotations.
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> Rc<Annotator> {
        let defaults = NSUserDefaults::standardUserDefaults();
        let tool = defaults
            .stringForKey(ns_string!("annotator.tool"))
            .map(|raw| raw.to_string())
            .and_then(|raw| AnnotationTool::ALL.into_iter().find(|tool| tool.raw() == raw))
            .unwrap_or(AnnotationTool::Arrow);
        let color_index = stored_number(ns_string!("annotator.color")).map_or(0, |n| n.integerValue());
        let color = PALETTE[color_index.clamp(0, PALETTE.len() as isize - 1) as usize];
        let size = defaults.doubleForKey(ns_string!("annotator.size"));
        let text_style = defaults
            .dataForKey(ns_string!("annotator.textStyle"))
            .and_then(|data| serde_json::from_slice(&data.to_vec()).ok())
            .unwrap_or_default();
        Rc::new(Annotator {
            changed: Observers::default(),
            action_handler: RefCell::new(None),
            effect_refresher: RefCell::new(None),
            tool: Cell::new(tool),
            color: Cell::new(color),
            size: Cell::new(if size > 0.0 { size } else { 4.0 }),
            filled: Cell::new(tool.uses_fill() && stored_fill(tool)),
            text_style: Cell::new(text_style),
            selected_id: Cell::new(None),
            annotations: RefCell::default(),
            undo_stack: RefCell::default(),
            redo_stack: RefCell::default(),
            suppress_style_updates: Cell::new(false),
            last_style_edit: Cell::new(None),
            previewing_size: Cell::new(false),
            size_preview_hide: RefCell::new(None),
        })
    }

    pub fn tool(&self) -> AnnotationTool {
        self.tool.get()
    }

    pub fn set_tool(&self, tool: AnnotationTool) {
        self.tool.set(tool);
        self.changed.notify();
        let raw = NSString::from_str(tool.raw());
        // SAFETY: a string is a property list value.
        unsafe { NSUserDefaults::standardUserDefaults().setObject_forKey(Some(&raw), ns_string!("annotator.tool")) };
        if tool != AnnotationTool::Select {
            self.set_selected(None);
        }
        if tool.uses_fill() {
            self.set_filled(stored_fill(tool));
        }
    }

    pub fn color(&self) -> Color {
        self.color.get()
    }

    pub fn set_color(&self, color: Color) {
        self.color.set(color);
        self.changed.notify();
        let index = PALETTE.iter().position(|&c| c == color).unwrap_or(0);
        NSUserDefaults::standardUserDefaults().setInteger_forKey(index as isize, ns_string!("annotator.color"));
        self.update_selected(|a| {
            if a.tool.uses_palette() {
                a.color = color;
            }
        });
    }

    pub fn size(&self) -> f64 {
        self.size.get()
    }

    pub fn set_size(&self, size: f64) {
        self.size.set(size);
        self.changed.notify();
        NSUserDefaults::standardUserDefaults().setDouble_forKey(size, ns_string!("annotator.size"));
        self.update_selected(|a| a.size = size);
    }

    /// Fill state of the current tool (remembered per tool) or of the selected annotation.
    pub fn filled(&self) -> bool {
        self.filled.get()
    }

    pub fn set_filled(&self, filled: bool) {
        self.filled.set(filled);
        self.changed.notify();
        let tool = self.tool.get();
        if tool.uses_fill() {
            NSUserDefaults::standardUserDefaults().setBool_forKey(filled, &fill_key(tool));
        }
        self.update_selected(|a| {
            if a.tool.uses_fill() {
                a.filled = filled;
            }
        });
    }

    /// Text styling for new text, or of the selected text annotation.
    pub fn text_style(&self) -> TextStyle {
        self.text_style.get()
    }

    pub fn set_text_style(&self, style: TextStyle) {
        self.text_style.set(style);
        self.changed.notify();
        if let Ok(json) = serde_json::to_vec(&style) {
            let data = NSData::with_bytes(&json);
            // SAFETY: data is a property list value.
            unsafe {
                NSUserDefaults::standardUserDefaults().setObject_forKey(Some(&data), ns_string!("annotator.textStyle"));
            }
        }
        self.update_selected(|a| {
            if a.tool == AnnotationTool::Text {
                a.text_style = style;
            }
        });
    }

    pub fn selected_id(&self) -> Option<Uuid> {
        self.selected_id.get()
    }

    pub fn set_selected(&self, id: Option<Uuid>) {
        self.selected_id.set(id);
        self.changed.notify();
        let Some((tool, color, size, filled, text_style)) =
            self.with_selected(|a| (a.tool, a.color, a.size, a.filled, a.text_style))
        else {
            return;
        };
        // Reflect the selected shape's style in the toolbar without recording an undo step.
        self.suppress_style_updates.set(true);
        if tool.uses_palette() && self.color.get() != color {
            self.set_color(color);
        }
        if self.size.get() != size {
            self.set_size(size);
        }
        if self.filled.get() != filled {
            self.set_filled(filled);
        }
        if tool == AnnotationTool::Text && self.text_style.get() != text_style {
            self.set_text_style(text_style);
        }
        self.suppress_style_updates.set(false);
    }

    pub fn selected(&self) -> Option<Annotation> {
        self.with_selected(Annotation::clone)
    }

    /// What `f` reads from the selected annotation; `f` must not call back into the annotator.
    fn with_selected<R>(&self, f: impl FnOnce(&Annotation) -> R) -> Option<R> {
        let id = self.selected_id.get()?;
        self.annotations.borrow().iter().find(|a| a.id == id).map(f)
    }

    /// A snapshot; cheap to take.
    pub fn annotations(&self) -> Rc<Vec<Annotation>> {
        self.annotations.borrow().clone()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.borrow().is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.borrow().is_empty()
    }

    /// True while the size slider is being dragged (and briefly after), so the canvas previews the size.
    pub fn is_previewing_size(&self) -> bool {
        self.previewing_size.get()
    }

    /// The tool the toolbar's style options (fill, text styling) apply to: the selected annotation's, else the active
    /// one.
    pub fn fill_target(&self) -> AnnotationTool {
        self.with_selected(|a| a.tool).unwrap_or(self.tool.get())
    }

    /// Remembered fill state for new shapes of `tool`.
    pub fn prefers_fill(&self, tool: AnnotationTool) -> bool {
        tool.uses_fill() && stored_fill(tool)
    }

    /// Makes `tool` current and flips its remembered fill (double-click on its toolbar icon).
    pub fn toggle_fill(&self, tool: AnnotationTool) {
        if !tool.uses_fill() {
            return;
        }
        self.set_tool(tool);
        self.set_filled(!self.filled.get());
    }

    /// Called by the size slider when a drag starts or ends; the preview lingers a moment so a single click shows it.
    pub fn set_size_editing(self: &Rc<Self>, editing: bool) {
        if let Some(hide) = self.size_preview_hide.take() {
            hide.cancel();
        }
        if editing {
            self.previewing_size.set(true);
            self.changed.notify();
            return;
        }
        let annotator = Rc::downgrade(self);
        let hide = task::after_main(SIZE_PREVIEW_LINGER, move || {
            if let Some(annotator) = annotator.upgrade() {
                annotator.previewing_size.set(false);
                annotator.changed.notify();
            }
        });
        self.size_preview_hide.replace(Some(hide));
    }

    pub fn next_counter_number(&self) -> i64 {
        let annotations = self.annotations.borrow();
        let numbers = annotations.iter().filter(|a| a.tool == AnnotationTool::Counter).map(|a| a.number);
        numbers.max().unwrap_or(0) + 1
    }

    pub fn add(&self, annotation: Annotation) {
        self.checkpoint();
        self.seed(annotation);
    }

    /// Adds part of the starting state (the captured mouse pointer) without an undo step.
    pub fn seed(&self, annotation: Annotation) {
        Rc::make_mut(&mut self.annotations.borrow_mut()).push(annotation);
        self.changed.notify();
    }

    /// Drops every annotation and the undo history (a new region is being picked).
    pub fn reset(&self) {
        self.set_selected(None);
        self.annotations.take();
        self.undo_stack.take();
        self.redo_stack.take();
        self.changed.notify();
    }

    pub fn delete_selected(&self) {
        let Some(id) = self.selected_id.get() else { return };
        self.checkpoint();
        Rc::make_mut(&mut self.annotations.borrow_mut()).retain(|a| a.id != id);
        self.set_selected(None);
    }

    /// Records the current state for undo; call once before a group of `mutate` calls.
    pub fn checkpoint(&self) {
        let current = self.annotations();
        let mut undo_stack = self.undo_stack.borrow_mut();
        if undo_stack.len() == UNDO_DEPTH {
            undo_stack.remove(0);
        }
        undo_stack.push(current);
        drop(undo_stack);
        self.redo_stack.borrow_mut().clear();
        self.changed.notify();
    }

    /// Mutates an annotation without recording undo (use after `checkpoint`). `change` may read the annotator.
    pub fn mutate(&self, id: Uuid, change: impl FnOnce(&mut Annotation)) {
        let found = self.annotations.borrow().iter().find(|a| a.id == id).cloned();
        let Some(mut annotation) = found else { return };
        change(&mut annotation);
        if let Some(slot) = Rc::make_mut(&mut self.annotations.borrow_mut()).iter_mut().find(|a| a.id == id) {
            *slot = annotation;
        }
        self.changed.notify();
    }

    pub fn hit(&self, p: CGPoint) -> Option<Annotation> {
        self.annotations().iter().rev().find(|a| a.hit_test(p)).cloned()
    }

    pub fn undo(&self) {
        let Some(previous) = self.undo_stack.borrow_mut().pop() else { return };
        let current = self.annotations.replace(previous);
        self.redo_stack.borrow_mut().push(current);
        self.changed.notify();
        if self.with_selected(|_| ()).is_none() {
            self.set_selected(None);
        }
    }

    pub fn redo(&self) {
        let Some(next) = self.redo_stack.borrow_mut().pop() else { return };
        let current = self.annotations.replace(next);
        self.undo_stack.borrow_mut().push(current);
        self.changed.notify();
    }

    pub fn perform(&self, action: AnnotatorAction) {
        let handler = self.action_handler.borrow().clone();
        if let Some(handler) = handler {
            handler(action);
        }
    }

    /// Applies a style change to the selected annotation, as an undo step of its own unless it continues the last one.
    fn update_selected(&self, change: impl FnOnce(&mut Annotation)) {
        if self.suppress_style_updates.get() {
            return;
        }
        let Some(id) = self.selected_id.get() else { return };
        // Dragging the size slider sends many updates; keep them in one undo step.
        let now = Instant::now();
        let continues = self
            .last_style_edit
            .get()
            .is_some_and(|(last_id, at)| last_id == id && now.duration_since(at) <= STYLE_EDIT_GAP);
        if !continues {
            self.checkpoint();
        }
        self.last_style_edit.set(Some((id, now)));
        let refresher = self.effect_refresher.borrow().clone();
        self.mutate(id, |a| {
            change(a);
            if a.tool.is_effect()
                && let Some(refresh) = refresher
            {
                refresh(a);
            }
        });
    }
}
