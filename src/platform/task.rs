//! A main-thread executor for futures, driven by the main dispatch queue.
//!
//! Tasks belong to the main thread: `spawn`, `after_main` and `Task::cancel` are only called there.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::mem::{self, ManuallyDrop};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;

use dispatch2::{DispatchQoS, DispatchQueue, DispatchTime, GlobalQueueIdentifier};
use objc2::rc::autoreleasepool;

type LocalFuture = Pin<Box<dyn Future<Output = ()>>>;

thread_local! {
    /// The unfinished tasks. A task has no future here while it is being polled, and no entry once it is cancelled.
    ///
    /// Never destroyed: `exit` runs the main thread's destructors, and a future dropped then could reach for state that
    /// is already gone.
    static TASKS: RefCell<ManuallyDrop<BTreeMap<u64, Option<LocalFuture>>>> =
        const { RefCell::new(ManuallyDrop::new(BTreeMap::new())) };
}

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

/// A running future. Dropping the handle leaves it running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    id: u64,
}

impl Task {
    /// Drops the future; nothing happens when it already finished.
    pub fn cancel(&self) {
        // The future is dropped after the borrow ended, because its destructor can spawn or cancel other tasks. During
        // its own poll there is none here, and `poll` drops it once it finds the entry gone.
        let removed = TASKS.with_borrow_mut(|tasks| tasks.remove(&self.id));
        drop(removed);
    }
}

/// Runs `f` on the main thread. The first poll happens on the next turn of the main queue.
pub fn spawn(f: impl Future<Output = ()> + 'static) -> Task {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let future: LocalFuture = Box::pin(f);
    TASKS.with_borrow_mut(|tasks| tasks.insert(id, Some(future)));
    Arc::new(TaskWaker { id, queued: AtomicBool::new(false) }).wake();
    Task { id }
}

struct TaskWaker {
    id: u64,
    /// A poll is on its way, so further wakes have nothing to add.
    queued: AtomicBool,
}

impl Wake for TaskWaker {
    fn wake(self: Arc<Self>) {
        if !self.queued.swap(true, Ordering::AcqRel) {
            DispatchQueue::main().exec_async(move || poll(self));
        }
    }
}

fn poll(waker: Arc<TaskWaker>) {
    // Reset before polling, so that a wake during the poll queues another one.
    waker.queued.swap(false, Ordering::AcqRel);
    let id = waker.id;
    let Some(mut future) = TASKS.with_borrow_mut(|tasks| tasks.get_mut(&id).and_then(Option::take)) else { return };
    let finished = future.as_mut().poll(&mut Context::from_waker(&Waker::from(waker))).is_ready();
    // As in `cancel`, the future is dropped outside the borrow.
    let done = TASKS.with_borrow_mut(|tasks| match tasks.get_mut(&id) {
        Some(slot) if !finished => {
            *slot = Some(future);
            None
        }
        _ => {
            tasks.remove(&id);
            Some(future)
        }
    });
    drop(done);
}

/// Runs `f` on the main thread, always on a later turn of the main queue.
pub fn on_main(f: impl FnOnce() + Send + 'static) {
    DispatchQueue::main().exec_async(f);
}

/// Runs `f` on the main thread after `delay`, unless the task is cancelled first.
pub fn after_main(delay: Duration, f: impl FnOnce() + 'static) -> Task {
    // Started here rather than in the task, so that the delay counts from this call.
    let timer = timer(delay);
    spawn(async move {
        timer.await;
        f();
    })
}

pub async fn sleep(duration: Duration) {
    timer(duration).await;
}

/// Resolves on the main queue `duration` from now.
fn timer(duration: Duration) -> Receiver<()> {
    let (sender, receiver) = oneshot();
    let when = DispatchTime::try_from(duration).unwrap_or(DispatchTime::FOREVER);
    let _ = DispatchQueue::main().after(when, move || sender.send(()));
    receiver
}

/// What the two halves of a `oneshot` share.
struct Channel<T> {
    senders: usize,
    state: ChannelState<T>,
}

enum ChannelState<T> {
    /// Nothing sent yet; holds the waker of the task that waits for it.
    Waiting(Option<Waker>),
    Sent(T),
    /// The value was received, or every sender is gone.
    Closed,
}

fn lock<T>(channel: &Mutex<Channel<T>>) -> MutexGuard<'_, Channel<T>> {
    channel.lock().expect("nothing panics while a channel is locked")
}

/// The sending half of `oneshot`. The first `send` of any clone wins.
pub struct Sender<T> {
    channel: Arc<Mutex<Channel<T>>>,
}

impl<T> Sender<T> {
    /// Ends the wait with `outcome`, unless it already ended.
    fn resolve(&self, outcome: ChannelState<T>) {
        let mut channel = lock(&self.channel);
        if let ChannelState::Waiting(waker) = &mut channel.state {
            let waker = waker.take();
            channel.state = outcome;
            drop(channel);
            if let Some(waker) = waker {
                waker.wake();
            }
        }
    }
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        lock(&self.channel).senders += 1;
        Sender { channel: Arc::clone(&self.channel) }
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        let remaining = {
            let mut channel = lock(&self.channel);
            channel.senders -= 1;
            channel.senders
        };
        if remaining == 0 {
            self.resolve(ChannelState::Closed);
        }
    }
}

impl<T: Send + 'static> Sender<T> {
    pub fn send(&self, value: T) {
        self.resolve(ChannelState::Sent(value));
    }
}

/// The receiving half of `oneshot`: resolves to `None` when every sender is dropped without sending.
pub struct Receiver<T> {
    channel: Arc<Mutex<Channel<T>>>,
}

impl<T: Send + 'static> Future for Receiver<T> {
    type Output = Option<T>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T>> {
        let mut channel = lock(&self.channel);
        match mem::replace(&mut channel.state, ChannelState::Closed) {
            ChannelState::Sent(value) => Poll::Ready(Some(value)),
            ChannelState::Closed => Poll::Ready(None),
            ChannelState::Waiting(_) => {
                channel.state = ChannelState::Waiting(Some(cx.waker().clone()));
                Poll::Pending
            }
        }
    }
}

/// A channel for one value, to turn a completion handler into a future.
pub fn oneshot<T: Send + 'static>() -> (Sender<T>, Receiver<T>) {
    let channel = Arc::new(Mutex::new(Channel { senders: 1, state: ChannelState::Waiting(None) }));
    (Sender { channel: Arc::clone(&channel) }, Receiver { channel })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Priority {
    UserInitiated,
    Utility,
}

/// Runs blocking work on a background queue. Starts right away; dropping the future does not stop the work.
pub fn background<T: Send + 'static>(
    priority: Priority,
    f: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = T> {
    let qos = match priority {
        Priority::UserInitiated => DispatchQoS::UserInitiated,
        Priority::Utility => DispatchQoS::Utility,
    };
    let (sender, receiver) = oneshot();
    DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(qos))
        .exec_async(move || sender.send(autoreleasepool(|_| f())));
    async move { receiver.await.expect("background work ends by sending its result") }
}
