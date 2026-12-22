//! The controls ShareMac's windows are built from.

pub mod controls;
pub mod drag;
pub mod form;
pub mod glass;
pub mod panel;

use std::rc::Rc;

pub type Action = Rc<dyn Fn()>;

/// A value that a control shows and changes.
pub struct Binding<T> {
    pub get: Rc<dyn Fn() -> T>,
    pub set: Rc<dyn Fn(T)>,
}

impl<T> Binding<T> {
    pub fn new(get: impl Fn() -> T + 'static, set: impl Fn(T) + 'static) -> Self {
        Binding { get: Rc::new(get), set: Rc::new(set) }
    }

    pub fn get(&self) -> T {
        (self.get)()
    }

    pub fn set(&self, value: T) {
        (self.set)(value);
    }
}

impl<T> Clone for Binding<T> {
    fn clone(&self) -> Self {
        Binding { get: self.get.clone(), set: self.set.clone() }
    }
}
