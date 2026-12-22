//! Change notification for the main thread's shared state.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use super::task;

/// A list of observers. Clones share the list.
#[derive(Clone, Default)]
pub struct Observers {
    list: Rc<List>,
}

#[derive(Default)]
struct List {
    /// In the order of their ids, which is the order they subscribed in.
    entries: RefCell<Vec<(u64, Rc<dyn Fn()>)>>,
    next_id: Cell<u64>,
    /// A delivery is on its way.
    pending: Cell<bool>,
}

/// Unsubscribes when dropped.
#[must_use]
pub struct Subscription {
    list: Weak<List>,
    id: u64,
}

impl Observers {
    /// Calls `f` after every change, on the next turn of the main queue.
    pub fn subscribe(&self, f: impl Fn() + 'static) -> Subscription {
        let id = self.list.next_id.get();
        self.list.next_id.set(id + 1);
        let observer: Rc<dyn Fn()> = Rc::new(f);
        self.list.entries.borrow_mut().push((id, observer));
        Subscription { list: Rc::downgrade(&self.list), id }
    }

    /// Tells every observer that something changed. Calls within one turn are combined into one.
    pub fn notify(&self) {
        if self.list.entries.borrow().is_empty() || self.list.pending.replace(true) {
            return;
        }
        let list = Rc::clone(&self.list);
        task::spawn(async move { list.deliver() });
    }
}

impl List {
    fn position(&self, id: u64) -> Option<usize> {
        self.entries.borrow().binary_search_by_key(&id, |(id, _)| *id).ok()
    }

    fn deliver(&self) {
        // Reset first, so that a change made by an observer is delivered too.
        self.pending.set(false);
        let observers = self.entries.borrow().clone();
        for (id, observer) in observers {
            // An observer called earlier may have ended this subscription.
            if self.position(id).is_some() {
                observer();
            }
        }
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let Some(list) = self.list.upgrade() else { return };
        let Some(index) = list.position(self.id) else { return };
        // Dropped after the borrow ended: the closure can own other subscriptions to this list.
        let entry = list.entries.borrow_mut().remove(index);
        drop(entry);
    }
}
