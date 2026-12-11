// Copyright 2026 PRAGMA
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! Bounded MPSC channel whose waiter set is a single source of truth, enabling structural
//! deadlock detection.
//!
//! Each mailbox keeps its own FIFO queue of blocked senders. When a dequeue frees a slot, the
//! head waiter is chosen, removed from that queue, dropped from the shared [`WaitsFor`] graph, and
//! woken — all under one lock, before the dequeuing stage runs on. Because the same queue decides
//! both which sender is woken and which graph edge is removed, the two can never disagree, so a
//! woken-but-not-yet-polled sender is never mistaken for a deadlock participant.
//!
//! [`NamedSendFut`] registers its wait edge in [`WaitsFor`] when it first suspends and resolves it
//! on completion, grant, or drop; if registering closes a cycle it returns [`Err`] with the cycle
//! so the caller can report the deadlock and abort. Plain sends (Call paths, external-effect
//! replies) use [`SendFut`], which never touches the graph.

use std::{
    collections::VecDeque,
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Waker},
};

use parking_lot::Mutex;

use super::{WaitsFor, waits_for::WaitEdge};
use crate::{Name, SendData};

/// A blocked sender's slot in a mailbox's waiter queue, shared between the queue and the sending
/// future so that a grant made after the future parked is visible on its next poll.
///
/// `tracked` is true for sends that registered an edge in the waits-for graph (plain Call sends do
/// not, so their grant must not resolve anything there).
struct Waiter {
    name: Name,
    tracked: bool,
    granted: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

pub(crate) struct ChannelInner {
    shared: Mutex<Shared>,
    name: Name,
    waits_for: Arc<WaitsFor>,
    capacity: usize,
}

struct Shared {
    messages: VecDeque<Box<dyn SendData>>,
    /// Slots spoken for but not yet holding a message: outstanding permits plus slots granted to
    /// woken waiters that have not pushed yet.
    reserved: usize,
    /// Blocked senders in arrival (FIFO) order — the sole authority for who is woken next.
    waiters: VecDeque<Arc<Waiter>>,
    receiver_waker: Option<Waker>,
    sender_count: usize,
    receiver_alive: bool,
}

impl Shared {
    fn occupied(&self) -> usize {
        self.messages.len() + self.reserved
    }
}

#[derive(Debug)]
pub(crate) enum TrySendError {
    Full(()),
    Closed(()),
}

pub(crate) enum TrySendMsg {
    Full(Box<dyn SendData>),
    Closed(Box<dyn SendData>),
}

impl TrySendMsg {
    pub(crate) fn into_inner(self) -> Box<dyn SendData> {
        match self {
            TrySendMsg::Full(msg) | TrySendMsg::Closed(msg) => msg,
        }
    }
}

pub(crate) struct Sender {
    pub(crate) inner: Arc<ChannelInner>,
}

pub(crate) struct Receiver {
    inner: Arc<ChannelInner>,
}

pub(crate) struct OwnedPermit {
    inner: Arc<ChannelInner>,
    reserved: bool,
}

pub(crate) fn channel(capacity: usize, name: Name, waits_for: Arc<WaitsFor>) -> (Sender, Receiver) {
    let inner = Arc::new(ChannelInner {
        shared: Mutex::new(Shared {
            messages: VecDeque::new(),
            reserved: 0,
            waiters: VecDeque::new(),
            receiver_waker: None,
            sender_count: 1,
            receiver_alive: true,
        }),
        name,
        waits_for,
        capacity: capacity.max(1),
    });
    (Sender { inner: inner.clone() }, Receiver { inner })
}

/// Queue `msg` for the receiver and return its waker to wake after releasing the lock.
fn enqueue(shared: &mut Shared, msg: Box<dyn SendData>) -> Option<Waker> {
    shared.messages.push_back(msg);
    shared.receiver_waker.take()
}

/// Hand a just-freed slot to the longest-waiting sender: pop it from the queue, drop its edge from
/// the waits-for graph (so it is no longer a deadlock participant once the dequeuing stage runs
/// on), reserve the slot for it, and return its waker. Returns `None` if there is no waiter, in
/// which case the freed slot stays available for a future send.
fn grant_head(inner: &ChannelInner, shared: &mut Shared) -> Option<Waker> {
    let waiter = shared.waiters.pop_front()?;
    waiter.granted.store(true, Ordering::Relaxed);
    shared.reserved += 1;
    if waiter.tracked {
        inner.waits_for.resolve(&waiter.name);
    }
    waiter.waker.lock().take()
}

/// Decrement the live-sender count; wake the receiver if this was the last one so a parked `recv`
/// can observe closure and return `None`.
fn release_sender(inner: &ChannelInner) {
    let mut shared = inner.shared.lock();
    shared.sender_count -= 1;
    if shared.sender_count == 0
        && let Some(w) = shared.receiver_waker.take()
    {
        drop(shared);
        w.wake();
    }
}

impl Clone for Sender {
    fn clone(&self) -> Self {
        self.inner.shared.lock().sender_count += 1;
        Sender { inner: self.inner.clone() }
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        release_sender(&self.inner);
    }
}

impl Sender {
    pub(crate) fn max_capacity(&self) -> usize {
        self.inner.capacity
    }

    pub(crate) fn capacity(&self) -> usize {
        let shared = self.inner.shared.lock();
        self.inner.capacity.saturating_sub(shared.occupied())
    }

    pub(crate) fn try_reserve(&self) -> Result<OwnedPermit, TrySendError> {
        let mut shared = self.inner.shared.lock();
        if !shared.receiver_alive {
            return Err(TrySendError::Closed(()));
        }
        if shared.occupied() >= self.inner.capacity {
            return Err(TrySendError::Full(()));
        }
        shared.reserved += 1;
        shared.sender_count += 1;
        drop(shared);
        Ok(OwnedPermit { inner: self.inner.clone(), reserved: true })
    }

    pub(crate) fn try_reserve_owned(self) -> Result<OwnedPermit, TrySendError> {
        let permit = self.try_reserve()?;
        let inner = permit.inner.clone();
        let reserved = permit.reserved;
        std::mem::forget(permit);
        drop(self);
        Ok(OwnedPermit { inner, reserved })
    }

    /// Non-blocking send. On `Full`/`Closed` the message is handed back inside the error.
    pub(crate) fn try_send(&self, msg: Box<dyn SendData>) -> Result<(), TrySendMsg> {
        let waker = {
            let mut shared = self.inner.shared.lock();
            if !shared.receiver_alive {
                return Err(TrySendMsg::Closed(msg));
            }
            if shared.occupied() >= self.inner.capacity {
                return Err(TrySendMsg::Full(msg));
            }
            enqueue(&mut shared, msg)
        };
        if let Some(w) = waker {
            w.wake();
        }
        Ok(())
    }

    /// Async send that does not register in the waits-for graph. Use for Call paths and
    /// external-effect replies, where timeouts bound the wait and permanent deadlocks cannot form.
    pub(crate) fn send(self, msg: Box<dyn SendData>) -> SendFut {
        self.inner.shared.lock().sender_count += 1;
        let inner = self.inner.clone();
        drop(self);
        SendFut { inner, msg: Some(msg), waiter: None }
    }

    /// Async send that registers a wait edge in the waits-for graph while this stage is blocked.
    ///
    /// Returns `Ok(())` on delivery, or `Err(cycle)` with a non-empty cycle if registering the wait
    /// closes a deadlock cycle; the edge is kept in the graph so the report can show it.
    pub(crate) fn send_named(self, from: Name, msg_type: &'static str, msg: Box<dyn SendData>) -> NamedSendFut {
        self.inner.shared.lock().sender_count += 1;
        let inner = self.inner.clone();
        drop(self);
        NamedSendFut { inner, from, msg_type, msg: Some(msg), waiter: None, deadlocked: false }
    }
}

impl OwnedPermit {
    pub(crate) fn send(mut self, value: Box<dyn SendData>) {
        let waker = {
            let mut shared = self.inner.shared.lock();
            self.reserved = false;
            shared.reserved -= 1;
            enqueue(&mut shared, value)
        };
        if let Some(w) = waker {
            w.wake();
        }
    }
}

impl Drop for OwnedPermit {
    fn drop(&mut self) {
        if self.reserved {
            let waker = {
                let mut shared = self.inner.shared.lock();
                shared.reserved -= 1;
                grant_head(&self.inner, &mut shared)
            };
            if let Some(w) = waker {
                w.wake();
            }
        }
        release_sender(&self.inner);
    }
}

pub(crate) struct SendFut {
    inner: Arc<ChannelInner>,
    msg: Option<Box<dyn SendData>>,
    waiter: Option<Arc<Waiter>>,
}

impl Future for SendFut {
    type Output = Result<(), ()>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let mut shared = this.inner.shared.lock();
        if let Some(waiter) = this.waiter.clone() {
            if waiter.granted.load(Ordering::Relaxed) {
                shared.reserved -= 1;
                let w = this.msg.take().and_then(|msg| enqueue(&mut shared, msg));
                drop(shared);
                this.waiter = None;
                if let Some(w) = w {
                    w.wake();
                }
                return Poll::Ready(Ok(()));
            }
            if !shared.receiver_alive {
                remove_waiter(&mut shared, &waiter);
                this.waiter = None;
                return Poll::Ready(Err(()));
            }
            *waiter.waker.lock() = Some(cx.waker().clone());
            return Poll::Pending;
        }
        if !shared.receiver_alive {
            return Poll::Ready(Err(()));
        }
        if shared.occupied() < this.inner.capacity {
            let w = this.msg.take().and_then(|msg| enqueue(&mut shared, msg));
            drop(shared);
            if let Some(w) = w {
                w.wake();
            }
            return Poll::Ready(Ok(()));
        }
        let waiter = Arc::new(Waiter {
            name: this.inner.name.clone(),
            tracked: false,
            granted: AtomicBool::new(false),
            waker: Mutex::new(Some(cx.waker().clone())),
        });
        shared.waiters.push_back(waiter.clone());
        this.waiter = Some(waiter);
        Poll::Pending
    }
}

impl Drop for SendFut {
    fn drop(&mut self) {
        if let Some(waiter) = self.waiter.take() {
            let waker = {
                let mut shared = self.inner.shared.lock();
                if waiter.granted.load(Ordering::Relaxed) && self.msg.is_some() {
                    shared.reserved -= 1;
                    grant_head(&self.inner, &mut shared)
                } else {
                    remove_waiter(&mut shared, &waiter);
                    None
                }
            };
            if let Some(w) = waker {
                w.wake();
            }
        }
        release_sender(&self.inner);
    }
}

pub(crate) struct NamedSendFut {
    inner: Arc<ChannelInner>,
    from: Name,
    msg_type: &'static str,
    msg: Option<Box<dyn SendData>>,
    waiter: Option<Arc<Waiter>>,
    deadlocked: bool,
}

impl Future for NamedSendFut {
    type Output = Result<(), Vec<WaitEdge>>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let mut shared = this.inner.shared.lock();
        if let Some(waiter) = this.waiter.clone() {
            if waiter.granted.load(Ordering::Relaxed) {
                shared.reserved -= 1;
                let w = this.msg.take().and_then(|msg| enqueue(&mut shared, msg));
                drop(shared);
                this.waiter = None;
                if let Some(w) = w {
                    w.wake();
                }
                return Poll::Ready(Ok(()));
            }
            if !shared.receiver_alive {
                remove_waiter(&mut shared, &waiter);
                this.inner.waits_for.resolve(&this.from);
                this.waiter = None;
                return Poll::Ready(Err(vec![]));
            }
            *waiter.waker.lock() = Some(cx.waker().clone());
            return Poll::Pending;
        }
        if !shared.receiver_alive {
            return Poll::Ready(Err(vec![]));
        }
        if shared.occupied() < this.inner.capacity {
            let w = this.msg.take().and_then(|msg| enqueue(&mut shared, msg));
            drop(shared);
            if let Some(w) = w {
                w.wake();
            }
            return Poll::Ready(Ok(()));
        }
        if let Some(cycle) = this.inner.waits_for.register(&this.from, &this.inner.name, this.msg_type) {
            this.deadlocked = true;
            return Poll::Ready(Err(cycle));
        }
        let waiter = Arc::new(Waiter {
            name: this.from.clone(),
            tracked: true,
            granted: AtomicBool::new(false),
            waker: Mutex::new(Some(cx.waker().clone())),
        });
        shared.waiters.push_back(waiter.clone());
        this.waiter = Some(waiter);
        Poll::Pending
    }
}

impl Drop for NamedSendFut {
    fn drop(&mut self) {
        if let Some(waiter) = self.waiter.take() {
            let waker = {
                let mut shared = self.inner.shared.lock();
                if waiter.granted.load(Ordering::Relaxed) && self.msg.is_some() {
                    shared.reserved -= 1;
                    grant_head(&self.inner, &mut shared)
                } else {
                    remove_waiter(&mut shared, &waiter);
                    self.inner.waits_for.resolve(&self.from);
                    None
                }
            };
            if let Some(w) = waker {
                w.wake();
            }
        } else if self.deadlocked {
            // keep the closing edge in the graph for the deadlock report; abort tears it down
        }
        release_sender(&self.inner);
    }
}

fn remove_waiter(shared: &mut Shared, waiter: &Arc<Waiter>) {
    shared.waiters.retain(|w| !Arc::ptr_eq(w, waiter));
}

impl Receiver {
    pub(crate) fn recv(&self) -> RecvFut<'_> {
        RecvFut { inner: &self.inner }
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        let wakers: Vec<Waker> = {
            let mut shared = self.inner.shared.lock();
            shared.receiver_alive = false;
            shared.waiters.drain(..).filter_map(|w| w.waker.lock().take()).collect()
        };
        for w in wakers {
            w.wake();
        }
    }
}

pub(crate) struct RecvFut<'a> {
    inner: &'a Arc<ChannelInner>,
}

impl Future for RecvFut<'_> {
    type Output = Option<Box<dyn SendData>>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut shared = self.inner.shared.lock();
        if let Some(msg) = shared.messages.pop_front() {
            let waker = grant_head(self.inner, &mut shared);
            drop(shared);
            if let Some(w) = waker {
                w.wake();
            }
            return Poll::Ready(Some(msg));
        }
        shared.receiver_waker = Some(cx.waker().clone());
        if shared.sender_count == 0 {
            return Poll::Ready(None);
        }
        Poll::Pending
    }
}
