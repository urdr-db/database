//! Single-threaded async synchronisation primitives for simulated tasks.
//!
//! These are deterministic: waiters are served in FIFO order and nothing
//! depends on real time or real threads. They are `!Send` by design.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::future::Future;
use std::ops::{Deref, DerefMut};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

// ---------------------------------------------------------------- oneshot

/// The sender was dropped without sending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Canceled;

impl fmt::Display for Canceled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("oneshot sender dropped")
    }
}

impl std::error::Error for Canceled {}

struct OneshotState<T> {
    value: Option<T>,
    rx_waker: Option<Waker>,
    tx_alive: bool,
    rx_alive: bool,
}

/// Creates a single-use channel.
#[must_use]
pub fn oneshot<T>() -> (OneshotSender<T>, OneshotReceiver<T>) {
    let state = Rc::new(RefCell::new(OneshotState {
        value: None,
        rx_waker: None,
        tx_alive: true,
        rx_alive: true,
    }));
    (
        OneshotSender {
            state: Rc::clone(&state),
        },
        OneshotReceiver { state },
    )
}

/// Sending half of [`oneshot`].
pub struct OneshotSender<T> {
    state: Rc<RefCell<OneshotState<T>>>,
}

impl<T> fmt::Debug for OneshotSender<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OneshotSender")
    }
}

impl<T> OneshotSender<T> {
    /// Sends `value`.
    ///
    /// # Errors
    /// Returns the value back if the receiver was dropped.
    pub fn send(self, value: T) -> Result<(), T> {
        let waker = {
            let mut s = self.state.borrow_mut();
            if !s.rx_alive {
                return Err(value);
            }
            s.value = Some(value);
            s.rx_waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
        Ok(())
    }
}

impl<T> Drop for OneshotSender<T> {
    fn drop(&mut self) {
        let waker = {
            let mut s = self.state.borrow_mut();
            s.tx_alive = false;
            s.rx_waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    }
}

/// Receiving half of [`oneshot`]. Await it to get the value.
pub struct OneshotReceiver<T> {
    state: Rc<RefCell<OneshotState<T>>>,
}

impl<T> fmt::Debug for OneshotReceiver<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OneshotReceiver")
    }
}

impl<T> Future for OneshotReceiver<T> {
    type Output = Result<T, Canceled>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut s = self.state.borrow_mut();
        if let Some(v) = s.value.take() {
            return Poll::Ready(Ok(v));
        }
        if !s.tx_alive {
            return Poll::Ready(Err(Canceled));
        }
        s.rx_waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

impl<T> Drop for OneshotReceiver<T> {
    fn drop(&mut self) {
        self.state.borrow_mut().rx_alive = false;
    }
}

// ----------------------------------------------------------------- Notify

#[derive(Default)]
struct NotifyState {
    next_id: u64,
    waiting: VecDeque<u64>,
    wakers: BTreeMap<u64, Waker>,
    woken: BTreeSet<u64>,
    permit: bool,
}

/// Wakes waiting tasks. `notify_one` stores a permit when nobody waits, so
/// a notification sent just before a task starts waiting is not lost.
#[derive(Clone, Default)]
pub struct Notify {
    state: Rc<RefCell<NotifyState>>,
}

impl fmt::Debug for Notify {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = self.state.borrow();
        f.debug_struct("Notify")
            .field("waiting", &s.waiting.len())
            .field("permit", &s.permit)
            .finish()
    }
}

impl Notify {
    /// Creates a notifier with no permit.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Wakes the longest-waiting task, or stores a permit if none waits.
    pub fn notify_one(&self) {
        let waker = {
            let mut s = self.state.borrow_mut();
            match s.waiting.pop_front() {
                Some(id) => {
                    s.woken.insert(id);
                    s.wakers.remove(&id)
                }
                None => {
                    s.permit = true;
                    None
                }
            }
        };
        if let Some(w) = waker {
            w.wake();
        }
    }

    /// Wakes every task waiting now. Stores no permit.
    pub fn notify_waiters(&self) {
        let wakers: Vec<Waker> = {
            let mut s = self.state.borrow_mut();
            let ids: Vec<u64> = s.waiting.drain(..).collect();
            let mut out = Vec::new();
            for id in ids {
                s.woken.insert(id);
                if let Some(w) = s.wakers.remove(&id) {
                    out.push(w);
                }
            }
            out
        };
        for w in wakers {
            w.wake();
        }
    }

    /// Waits for a notification.
    #[must_use]
    pub fn notified(&self) -> Notified {
        Notified {
            notify: self.clone(),
            id: None,
            done: false,
        }
    }
}

/// Future returned by [`Notify::notified`].
#[derive(Debug)]
pub struct Notified {
    notify: Notify,
    id: Option<u64>,
    done: bool,
}

impl Future for Notified {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut s = self.notify.state.borrow_mut();
        match self.id {
            None => {
                if s.permit {
                    s.permit = false;
                    drop(s);
                    self.done = true;
                    return Poll::Ready(());
                }
                let id = s.next_id;
                s.next_id += 1;
                s.waiting.push_back(id);
                s.wakers.insert(id, cx.waker().clone());
                drop(s);
                self.id = Some(id);
                Poll::Pending
            }
            Some(id) => {
                if s.woken.remove(&id) {
                    drop(s);
                    self.done = true;
                    Poll::Ready(())
                } else {
                    s.wakers.insert(id, cx.waker().clone());
                    Poll::Pending
                }
            }
        }
    }
}

impl Drop for Notified {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let Some(id) = self.id else { return };
        let pass_on = {
            let Ok(mut s) = self.notify.state.try_borrow_mut() else {
                return;
            };
            s.waiting.retain(|w| *w != id);
            s.wakers.remove(&id);
            s.woken.remove(&id)
        };
        // A notification this waiter received but never consumed goes to
        // the next waiter, so it is not lost.
        if pass_on {
            self.notify.notify_one();
        }
    }
}

// ------------------------------------------------------------------ Mutex

struct MutexState<T> {
    value: Option<T>,
    next_id: u64,
    queue: VecDeque<u64>,
    wakers: BTreeMap<u64, Waker>,
}

/// An async mutex. Unlike `std::sync::Mutex`, its guard may be held across
/// `.await`. Waiters acquire it in FIFO order. Clones share the same lock.
pub struct Mutex<T> {
    state: Rc<RefCell<MutexState<T>>>,
}

impl<T> Clone for Mutex<T> {
    fn clone(&self) -> Self {
        Mutex {
            state: Rc::clone(&self.state),
        }
    }
}

impl<T> fmt::Debug for Mutex<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = self.state.borrow();
        f.debug_struct("Mutex")
            .field("locked", &s.value.is_none())
            .field("waiters", &s.queue.len())
            .finish()
    }
}

impl<T> Mutex<T> {
    /// Creates an unlocked mutex holding `value`.
    #[must_use]
    pub fn new(value: T) -> Self {
        Mutex {
            state: Rc::new(RefCell::new(MutexState {
                value: Some(value),
                next_id: 0,
                queue: VecDeque::new(),
                wakers: BTreeMap::new(),
            })),
        }
    }

    /// Waits for the lock.
    #[must_use]
    pub fn lock(&self) -> Lock<T> {
        Lock {
            state: Rc::clone(&self.state),
            id: None,
        }
    }
}

/// Future returned by [`Mutex::lock`].
pub struct Lock<T> {
    state: Rc<RefCell<MutexState<T>>>,
    id: Option<u64>,
}

impl<T> fmt::Debug for Lock<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Lock")
            .field("queued", &self.id.is_some())
            .finish()
    }
}

impl<T> Future for Lock<T> {
    type Output = MutexGuard<T>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<MutexGuard<T>> {
        let state = Rc::clone(&self.state);
        let mut s = state.borrow_mut();
        let first = match self.id {
            Some(id) => s.queue.front() == Some(&id),
            None => s.queue.is_empty(),
        };
        if first {
            if let Some(value) = s.value.take() {
                if let Some(id) = self.id.take() {
                    s.queue.pop_front();
                    s.wakers.remove(&id);
                }
                return Poll::Ready(MutexGuard {
                    state: Rc::clone(&self.state),
                    value: Some(value),
                });
            }
        }
        let id = match self.id {
            Some(id) => id,
            None => {
                let id = s.next_id;
                s.next_id += 1;
                s.queue.push_back(id);
                id
            }
        };
        s.wakers.insert(id, cx.waker().clone());
        drop(s);
        self.id = Some(id);
        Poll::Pending
    }
}

impl<T> Drop for Lock<T> {
    fn drop(&mut self) {
        let Some(id) = self.id.take() else { return };
        let waker = {
            let Ok(mut s) = self.state.try_borrow_mut() else {
                return;
            };
            let was_front = s.queue.front() == Some(&id);
            s.queue.retain(|w| *w != id);
            s.wakers.remove(&id);
            if was_front && s.value.is_some() {
                s.queue.front().and_then(|next| s.wakers.get(next).cloned())
            } else {
                None
            }
        };
        if let Some(w) = waker {
            w.wake();
        }
    }
}

/// Holds the lock of a [`Mutex`] until dropped.
pub struct MutexGuard<T> {
    state: Rc<RefCell<MutexState<T>>>,
    value: Option<T>,
}

impl<T: fmt::Debug> fmt::Debug for MutexGuard<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("MutexGuard").field(&self.value).finish()
    }
}

impl<T> Deref for MutexGuard<T> {
    type Target = T;

    fn deref(&self) -> &T {
        match &self.value {
            Some(v) => v,
            // The value is only taken out in `drop`.
            None => unreachable!("mutex guard used after drop"),
        }
    }
}

impl<T> DerefMut for MutexGuard<T> {
    fn deref_mut(&mut self) -> &mut T {
        match &mut self.value {
            Some(v) => v,
            None => unreachable!("mutex guard used after drop"),
        }
    }
}

impl<T> Drop for MutexGuard<T> {
    fn drop(&mut self) {
        let waker = {
            let Ok(mut s) = self.state.try_borrow_mut() else {
                return;
            };
            s.value = self.value.take();
            s.queue.front().and_then(|next| s.wakers.get(next).cloned())
        };
        if let Some(w) = waker {
            w.wake();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap.
mod tests {
    use super::*;
    use crate::executor::SimHandle;
    use crate::rng::SimRng;
    use std::time::Duration;

    #[test]
    fn oneshot_delivers_and_cancels() {
        let h = SimHandle::new(SimRng::new(1));
        let h2 = h.clone();
        let r = h
            .block_on(async move {
                let (tx, rx) = oneshot();
                h2.spawn(async move {
                    let _ = tx.send(5);
                });
                let a = rx.await;
                let (tx, rx) = oneshot::<u8>();
                drop(tx);
                (a, rx.await)
            })
            .unwrap();
        assert_eq!(r, (Ok(5), Err(Canceled)));
    }

    #[test]
    fn notify_permit_is_not_lost() {
        let h = SimHandle::new(SimRng::new(1));
        let n = Notify::new();
        n.notify_one();
        let n2 = n.clone();
        assert_eq!(h.block_on(async move { n2.notified().await }), Ok(()));
    }

    #[test]
    fn notify_waiters_wakes_all() {
        let h = SimHandle::new(SimRng::new(2));
        let n = Notify::new();
        let count = Rc::new(RefCell::new(0));
        for _ in 0..3 {
            let n = n.clone();
            let c = Rc::clone(&count);
            h.spawn(async move {
                n.notified().await;
                *c.borrow_mut() += 1;
            });
        }
        h.run_for(Duration::from_millis(1)).unwrap();
        n.notify_waiters();
        h.run_for(Duration::from_millis(1)).unwrap();
        assert_eq!(*count.borrow(), 3);
    }

    #[test]
    fn mutex_serialises_critical_sections() {
        for seed in 0..20 {
            let h = SimHandle::new(SimRng::new(seed));
            let m = Mutex::new(Vec::new());
            for t in 0..4u32 {
                let m = m.clone();
                let h2 = h.clone();
                h.spawn(async move {
                    for _ in 0..3 {
                        let mut g = m.lock().await;
                        g.push((t, 0));
                        h2.yield_now().await;
                        g.push((t, 1));
                    }
                });
            }
            h.run_for(Duration::from_secs(1)).unwrap();
            let m2 = m.clone();
            let log = h.block_on(async move { m2.lock().await.clone() }).unwrap();
            assert_eq!(log.len(), 24);
            for pair in log.chunks(2) {
                assert_eq!(pair[0].0, pair[1].0, "critical sections interleaved");
                assert_eq!((pair[0].1, pair[1].1), (0, 1));
            }
        }
    }
}
