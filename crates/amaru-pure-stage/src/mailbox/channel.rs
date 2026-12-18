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

//! Bounded MPSC mailbox in the single-queue shape proposed in PR #1528 review 6349257746.
//!
//! Every send — admitted or blocked — lands in one `VecDeque<Entry>`. With `reserved` slots held by
//! outstanding permits, the first `capacity - reserved` entries are within the admitted window.
//!
//! Each entry carries two flags, which is what lets the single queue give both correct ordering and
//! race-free deadlock detection:
//! * `granted` — the slot is secured. Set when the entry crosses into the admitted window (at a
//!   dequeue or permit drop), **under that mailbox's lock**, together with resolving the entry's
//!   wait-graph edge. So a just-granted sender is dropped from the graph before the dequeuing stage
//!   runs on — no false deadlock through it.
//! * `deliverable` — the consumer may now receive it. Set by the **sender's own poll** once it is
//!   granted. So a blocked send's message is not visible to the consumer until the sending stage
//!   resumes and runs its next statement, preserving effect ordering.

use std::{
    collections::VecDeque,
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Waker},
    time::Duration,
};

use parking_lot::Mutex;

use super::{WaitsFor, waits_for::WaitEdge};
use crate::{Name, SendData};

/// Shared between a blocked sender's future and its queue entry.
struct EntryState {
    /// The slot is secured and the wait-graph edge resolved; the sender may complete.
    granted: AtomicBool,
    /// The sender has resumed; the consumer may now receive this message.
    deliverable: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

impl EntryState {
    fn new(granted: bool, deliverable: bool) -> Arc<Self> {
        Arc::new(EntryState {
            granted: AtomicBool::new(granted),
            deliverable: AtomicBool::new(deliverable),
            waker: Mutex::new(None),
        })
    }
}

struct Entry {
    msg: Box<dyn SendData>,
    state: Arc<EntryState>,
    /// `Some` for sends tracked in the wait graph (`send_named`); `None` for plain sends, calls, and
    /// permit-backed sends, whose grant resolves no graph edge.
    sender: Option<Name>,
    /// `Some` marks a call (timeout-bounded); carried per the proposal, informational here.
    #[allow(dead_code)]
    deadline: Option<Duration>,
}

pub(crate) struct ChannelInner {
    shared: Mutex<Shared>,
    name: Name,
    waits_for: Arc<WaitsFor>,
    capacity: usize,
}

struct Shared {
    queue: VecDeque<Entry>,
    /// Slots held by outstanding permits (reserved but not yet carrying a message).
    reserved: usize,
    receiver_waker: Option<Waker>,
    sender_count: usize,
    receiver_alive: bool,
}

impl Shared {
    fn admitted_capacity(&self, capacity: usize) -> usize {
        capacity.saturating_sub(self.reserved)
    }

    fn has_room(&self, capacity: usize) -> bool {
        self.queue.len() + self.reserved < capacity
    }
}

#[derive(Debug)]
pub(crate) enum TrySendError {
    Full(()),
    Closed(()),
}

#[derive(Debug)]
pub(crate) enum SendError {
    Closed,
    /// Registering the wait closed this cycle of blocked sends, starting with the sender's own edge.
    Deadlock(Vec<WaitEdge>),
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
            queue: VecDeque::new(),
            reserved: 0,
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

/// A reserved slot is spent: insert `msg` at the granted boundary (ahead of blocked entries) so the
/// permit keeps its place. The message is immediately granted and deliverable (no sender future).
fn push_from_permit(shared: &mut Shared, msg: Box<dyn SendData>) {
    let at = shared.queue.iter().take_while(|e| e.state.granted.load(Ordering::Relaxed)).count();
    shared.queue.insert(at, Entry { msg, state: EntryState::new(true, true), sender: None, deadline: None });
}

/// After a slot frees, grant every leading entry now within the admitted window — in order,
/// idempotently. Each newly-granted entry has its graph edge resolved under this same lock. Returns
/// the senders' wakers to wake after the lock. Granting does NOT make the message deliverable; the
/// sender does that on its own poll.
fn grant_admitted(inner: &ChannelInner, shared: &mut Shared) -> Vec<Waker> {
    let upto = shared.admitted_capacity(inner.capacity).min(shared.queue.len());
    let mut wakers = Vec::new();
    for entry in shared.queue.iter().take(upto) {
        if !entry.state.granted.load(Ordering::Relaxed) {
            entry.state.granted.store(true, Ordering::Relaxed);
            if let Some(name) = entry.sender.clone() {
                inner.waits_for.resolve(&name);
            }
            if let Some(w) = entry.state.waker.lock().take() {
                wakers.push(w);
            }
        }
    }
    wakers
}

/// Wake the receiver if the front entry is deliverable.
fn wake_receiver_if_deliverable(shared: &mut Shared) -> Option<Waker> {
    if shared.queue.front().is_some_and(|e| e.state.deliverable.load(Ordering::Relaxed)) {
        shared.receiver_waker.take()
    } else {
        None
    }
}

fn remove_entry(shared: &mut Shared, state: &Arc<EntryState>) {
    shared.queue.retain(|e| !Arc::ptr_eq(&e.state, state));
}

/// Decrement the live-sender count; wake the receiver if this was the last one.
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
        self.inner.capacity.saturating_sub(shared.queue.len() + shared.reserved)
    }

    pub(crate) fn try_reserve(&self) -> Result<OwnedPermit, TrySendError> {
        let mut shared = self.inner.shared.lock();
        if !shared.receiver_alive {
            return Err(TrySendError::Closed(()));
        }
        if !shared.has_room(self.inner.capacity) {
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
            if !shared.has_room(self.inner.capacity) {
                return Err(TrySendMsg::Full(msg));
            }
            push_from_permit(&mut shared, msg);
            wake_receiver_if_deliverable(&mut shared)
        };
        if let Some(w) = waker {
            w.wake();
        }
        Ok(())
    }

    /// Async send not tracked in the wait graph (Call paths, external-effect replies).
    pub(crate) fn send(self, msg: Box<dyn SendData>) -> SendFut {
        self.inner.shared.lock().sender_count += 1;
        let inner = self.inner.clone();
        drop(self);
        SendFut { inner, msg: Some(msg), state: None }
    }

    /// Async send tracked in the wait graph. Fails with [`SendError::Deadlock`] when registering the
    /// wait closes a deadlock cycle, and with [`SendError::Closed`] when the mailbox closed.
    pub(crate) fn send_named(self, from: Name, msg_type: &'static str, msg: Box<dyn SendData>) -> NamedSendFut {
        self.inner.shared.lock().sender_count += 1;
        let inner = self.inner.clone();
        drop(self);
        NamedSendFut { inner, from, msg_type, msg: Some(msg), state: None, registered: false, deadlocked: false }
    }
}

impl OwnedPermit {
    pub(crate) fn send(mut self, value: Box<dyn SendData>) {
        let waker = {
            let mut shared = self.inner.shared.lock();
            self.reserved = false;
            shared.reserved -= 1;
            push_from_permit(&mut shared, value);
            wake_receiver_if_deliverable(&mut shared)
        };
        if let Some(w) = waker {
            w.wake();
        }
    }
}

impl Drop for OwnedPermit {
    fn drop(&mut self) {
        if self.reserved {
            let (sender_wakers, recv_waker) = {
                let mut shared = self.inner.shared.lock();
                shared.reserved -= 1;
                let sw = grant_admitted(&self.inner, &mut shared);
                let rw = wake_receiver_if_deliverable(&mut shared);
                (sw, rw)
            };
            for w in sender_wakers {
                w.wake();
            }
            if let Some(w) = recv_waker {
                w.wake();
            }
        }
        release_sender(&self.inner);
    }
}

/// Push a fresh send at the back. Admitted iff there is room (no blocked entries ahead), in which
/// case it is granted and deliverable at once. Returns `(admitted, receiver_waker)`.
fn enqueue_send(
    inner: &ChannelInner,
    shared: &mut Shared,
    msg: Box<dyn SendData>,
    state: &Arc<EntryState>,
    sender: Option<Name>,
) -> (bool, Option<Waker>) {
    let admitted = shared.has_room(inner.capacity);
    if admitted {
        state.granted.store(true, Ordering::Relaxed);
        state.deliverable.store(true, Ordering::Relaxed);
    }
    shared.queue.push_back(Entry { msg, state: state.clone(), sender, deadline: None });
    let waker = if admitted { shared.receiver_waker.take() } else { None };
    (admitted, waker)
}

pub(crate) struct SendFut {
    inner: Arc<ChannelInner>,
    msg: Option<Box<dyn SendData>>,
    state: Option<Arc<EntryState>>,
}

impl Future for SendFut {
    type Output = Result<(), ()>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let mut shared = this.inner.shared.lock();
        if let Some(state) = this.state.clone() {
            if state.granted.load(Ordering::Relaxed) {
                state.deliverable.store(true, Ordering::Relaxed);
                let rw = wake_receiver_if_deliverable(&mut shared);
                drop(shared);
                this.state = None;
                if let Some(w) = rw {
                    w.wake();
                }
                return Poll::Ready(Ok(()));
            }
            if !shared.receiver_alive {
                remove_entry(&mut shared, &state);
                this.state = None;
                return Poll::Ready(Err(()));
            }
            *state.waker.lock() = Some(cx.waker().clone());
            return Poll::Pending;
        }
        if !shared.receiver_alive {
            return Poll::Ready(Err(()));
        }
        let Some(msg) = this.msg.take() else {
            return Poll::Ready(Err(()));
        };
        let state = EntryState::new(false, false);
        let (admitted, waker) = enqueue_send(&this.inner, &mut shared, msg, &state, None);
        if admitted {
            drop(shared);
            if let Some(w) = waker {
                w.wake();
            }
            return Poll::Ready(Ok(()));
        }
        *state.waker.lock() = Some(cx.waker().clone());
        this.state = Some(state);
        Poll::Pending
    }
}

impl Drop for SendFut {
    fn drop(&mut self) {
        if let Some(state) = self.state.take() {
            let rw = {
                let mut shared = self.inner.shared.lock();
                if state.granted.load(Ordering::Relaxed) {
                    state.deliverable.store(true, Ordering::Relaxed);
                    wake_receiver_if_deliverable(&mut shared)
                } else {
                    remove_entry(&mut shared, &state);
                    None
                }
            };
            if let Some(w) = rw {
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
    state: Option<Arc<EntryState>>,
    registered: bool,
    deadlocked: bool,
}

impl Future for NamedSendFut {
    type Output = Result<(), SendError>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let mut shared = this.inner.shared.lock();
        if let Some(state) = this.state.clone() {
            if state.granted.load(Ordering::Relaxed) {
                state.deliverable.store(true, Ordering::Relaxed);
                let rw = wake_receiver_if_deliverable(&mut shared);
                drop(shared);
                this.registered = false; // edge resolved at grant time
                this.state = None;
                if let Some(w) = rw {
                    w.wake();
                }
                return Poll::Ready(Ok(()));
            }
            if !shared.receiver_alive {
                remove_entry(&mut shared, &state);
                if this.registered {
                    this.inner.waits_for.resolve(&this.from);
                    this.registered = false;
                }
                this.state = None;
                return Poll::Ready(Err(SendError::Closed));
            }
            *state.waker.lock() = Some(cx.waker().clone());
            return Poll::Pending;
        }
        if !shared.receiver_alive {
            return Poll::Ready(Err(SendError::Closed));
        }
        let Some(msg) = this.msg.take() else {
            return Poll::Ready(Err(SendError::Closed));
        };
        let state = EntryState::new(false, false);
        let (admitted, waker) = enqueue_send(&this.inner, &mut shared, msg, &state, Some(this.from.clone()));
        if admitted {
            drop(shared);
            if let Some(w) = waker {
                w.wake();
            }
            return Poll::Ready(Ok(()));
        }
        if let Some(cycle) = this.inner.waits_for.register(&this.from, &this.inner.name, this.msg_type) {
            remove_entry(&mut shared, &state);
            this.deadlocked = true;
            return Poll::Ready(Err(SendError::Deadlock(cycle)));
        }
        this.registered = true;
        *state.waker.lock() = Some(cx.waker().clone());
        this.state = Some(state);
        Poll::Pending
    }
}

impl Drop for NamedSendFut {
    fn drop(&mut self) {
        if let Some(state) = self.state.take() {
            let rw = {
                let mut shared = self.inner.shared.lock();
                if state.granted.load(Ordering::Relaxed) {
                    state.deliverable.store(true, Ordering::Relaxed);
                    wake_receiver_if_deliverable(&mut shared)
                } else {
                    remove_entry(&mut shared, &state);
                    if self.registered {
                        drop(shared);
                        self.inner.waits_for.resolve(&self.from);
                    }
                    None
                }
            };
            if let Some(w) = rw {
                w.wake();
            }
        } else if self.deadlocked {
            // closing edge kept in the graph for the deadlock report; abort tears it down
        }
        release_sender(&self.inner);
    }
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
            shared.queue.drain(..).filter_map(|e| e.state.waker.lock().take()).collect()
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
        let front_deliverable =
            shared.queue.front().map(|e| e.state.deliverable.load(Ordering::Relaxed)).unwrap_or(false);
        if front_deliverable {
            let msg = shared.queue.pop_front().map(|e| e.msg);
            let wakers = grant_admitted(self.inner, &mut shared);
            drop(shared);
            for w in wakers {
                w.wake();
            }
            return Poll::Ready(msg);
        }
        shared.receiver_waker = Some(cx.waker().clone());
        if shared.sender_count == 0 && shared.queue.is_empty() {
            return Poll::Ready(None);
        }
        Poll::Pending
    }
}
