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

//! The bounded mailbox of one stage, with structural detection of messaging deadlocks.
//!
//! Every pending send sits in one queue. The first `size` entries are queued for the receiver.
//! Each entry behind them belongs to a sender that stays suspended until its entry moves up,
//! which happens only when the receiver takes a message.
//!
//! A stage that has to wait walks back from its own mailbox through the mailboxes of the stages
//! waiting on it. Those stages cannot move before this one receives, so the walk sees a stable
//! picture without any lock shared between mailboxes. Reaching the mailbox it is sending into
//! closes a cycle of stages that all wait for each other, which no scheduling can resolve.

use std::{
    collections::{BTreeSet, VecDeque},
    future::Future,
    mem,
    pin::Pin,
    sync::{Arc, Weak},
    task::{Context, Poll, Waker},
};

use parking_lot::Mutex;

use crate::{Name, SendData};

/// Open the mailbox of the stage `name`, holding up to `size` queued messages.
pub fn mailbox(name: Name, size: usize) -> (Sender, Receiver) {
    assert!(size > 0, "mailbox of stage `{name}` needs a size of at least 1");
    let inner = Arc::new(Inner {
        name,
        size,
        state: Mutex::new(State { queue: VecDeque::new(), next_id: 0, receiver: None, senders: 1, closed: false }),
    });
    (Sender { inner: inner.clone() }, Receiver { inner })
}

pub struct Sender {
    inner: Arc<Inner>,
}

pub struct Receiver {
    inner: Arc<Inner>,
}

struct Inner {
    name: Name,
    size: usize,
    state: Mutex<State>,
}

struct State {
    /// Entries at an index below `size` are queued, all others are waiting.
    queue: VecDeque<Entry>,
    next_id: u64,
    receiver: Option<Waker>,
    senders: usize,
    /// The receiver is gone. Queued messages were dropped, waiting entries remain until
    /// their senders notice.
    closed: bool,
}

struct Entry {
    msg: Box<dyn SendData>,
    waiting: Option<Waiting>,
}

struct Waiting {
    id: u64,
    waker: Waker,
    /// The mailbox of the sending stage. Dangling for a sender that is not checked for
    /// deadlocks.
    from: Weak<Inner>,
}

/// One suspended send on a deadlock cycle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockedSend {
    pub from: Name,
    pub to: Name,
    /// Type name of the message that is not admitted.
    pub msg: &'static str,
}

#[derive(Debug)]
pub enum SendError {
    /// The receiving stage is gone.
    Closed,
    /// The send closed this cycle of stages waiting for each other, starting with itself.
    /// The message was not sent.
    Deadlock(Vec<BlockedSend>),
}

#[derive(Debug)]
pub enum TrySendError {
    Full(Box<dyn SendData>),
    Closed(Box<dyn SendData>),
}

impl TrySendError {
    pub fn into_inner(self) -> Box<dyn SendData> {
        match self {
            TrySendError::Full(msg) | TrySendError::Closed(msg) => msg,
        }
    }
}

impl Sender {
    /// Send `msg`, waiting behind earlier senders while the mailbox is full.
    ///
    /// A stage passes its own mailbox as `from`. Its send then fails with
    /// [`SendError::Deadlock`] instead of waiting forever in a cycle of full mailboxes.
    /// Dropping the future takes back a message that is still waiting.
    pub fn send<'a>(&'a self, msg: Box<dyn SendData>, from: Option<&'a Receiver>) -> SendFut<'a> {
        SendFut { to: &self.inner, from: from.map(|from| &from.inner), progress: Progress::Unsent(msg) }
    }

    /// Queue `msg` if the mailbox has room. A waiting sender owns the next free slot.
    pub fn try_send(&self, msg: Box<dyn SendData>) -> Result<(), TrySendError> {
        let mut state = self.inner.state.lock();
        if state.closed {
            return Err(TrySendError::Closed(msg));
        }
        if state.queue.len() >= self.inner.size {
            return Err(TrySendError::Full(msg));
        }
        state.queue.push_back(Entry { msg, waiting: None });
        let receiver = state.receiver.take();
        drop(state);
        if let Some(receiver) = receiver {
            receiver.wake();
        }
        Ok(())
    }

    pub fn max_capacity(&self) -> usize {
        self.inner.size
    }

    pub fn capacity(&self) -> usize {
        self.inner.size.saturating_sub(self.inner.state.lock().queue.len())
    }
}

impl Clone for Sender {
    fn clone(&self) -> Self {
        self.inner.state.lock().senders += 1;
        Sender { inner: self.inner.clone() }
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        let mut state = self.inner.state.lock();
        state.senders -= 1;
        let receiver = if state.senders == 0 { state.receiver.take() } else { None };
        drop(state);
        if let Some(receiver) = receiver {
            receiver.wake();
        }
    }
}

impl Receiver {
    /// Take the next message. `None` once every sender is gone and the mailbox is empty.
    pub fn recv(&self) -> RecvFut<'_> {
        RecvFut { inner: &self.inner }
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        let mut state = self.inner.state.lock();
        state.closed = true;
        let queued = self.inner.size.min(state.queue.len());
        let dropped = state.queue.drain(..queued).collect::<Vec<_>>();
        let waiting =
            state.queue.iter().filter_map(|entry| Some(entry.waiting.as_ref()?.waker.clone())).collect::<Vec<_>>();
        drop(state);
        drop(dropped);
        for waker in waiting {
            waker.wake();
        }
    }
}

pub struct SendFut<'a> {
    to: &'a Arc<Inner>,
    from: Option<&'a Arc<Inner>>,
    progress: Progress,
}

enum Progress {
    Unsent(Box<dyn SendData>),
    Waiting(u64),
    Finished,
}

impl Future for SendFut<'_> {
    type Output = Result<(), SendError>;

    #[expect(clippy::panic)]
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let to = self.to;
        match mem::replace(&mut self.progress, Progress::Finished) {
            Progress::Unsent(msg) => {
                let mut state = to.state.lock();
                if state.closed {
                    return Poll::Ready(Err(SendError::Closed));
                }
                if state.queue.len() < to.size {
                    state.queue.push_back(Entry { msg, waiting: None });
                    let receiver = state.receiver.take();
                    drop(state);
                    if let Some(receiver) = receiver {
                        receiver.wake();
                    }
                    return Poll::Ready(Ok(()));
                }
                let id = state.next_id;
                state.next_id += 1;
                let kind = msg.typetag_name();
                let from = self.from.map_or_else(Weak::new, Arc::downgrade);
                state.queue.push_back(Entry { msg, waiting: Some(Waiting { id, waker: cx.waker().clone(), from }) });
                drop(state);
                self.progress = Progress::Waiting(id);

                let Some(cycle) = self.from.and_then(|from| find_cycle(from, to, kind)) else {
                    return Poll::Pending;
                };
                let mut state = to.state.lock();
                let withdrawn = take_waiting(&mut state, id);
                let closed = state.closed;
                drop(state);
                self.progress = Progress::Finished;
                Poll::Ready(match withdrawn {
                    None => Ok(()),
                    Some(_) if closed => Err(SendError::Closed),
                    Some(_) => Err(SendError::Deadlock(cycle)),
                })
            }
            Progress::Waiting(id) => {
                let mut state = to.state.lock();
                if state.closed {
                    let withdrawn = take_waiting(&mut state, id);
                    drop(state);
                    return Poll::Ready(if withdrawn.is_some() { Err(SendError::Closed) } else { Ok(()) });
                }
                let waiting = state.queue.iter_mut().filter_map(|entry| entry.waiting.as_mut()).find(|w| w.id == id);
                let Some(waiting) = waiting else {
                    return Poll::Ready(Ok(()));
                };
                let stale = (!waiting.waker.will_wake(cx.waker()))
                    .then(|| mem::replace(&mut waiting.waker, cx.waker().clone()));
                drop(state);
                drop(stale);
                self.progress = Progress::Waiting(id);
                Poll::Pending
            }
            Progress::Finished => panic!("send to `{}` polled after completion", to.name),
        }
    }
}

impl Drop for SendFut<'_> {
    fn drop(&mut self) {
        if let Progress::Waiting(id) = self.progress {
            let withdrawn = take_waiting(&mut self.to.state.lock(), id);
            drop(withdrawn);
        }
    }
}

pub struct RecvFut<'a> {
    inner: &'a Arc<Inner>,
}

impl Future for RecvFut<'_> {
    type Output = Option<Box<dyn SendData>>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let inner = self.inner;
        let mut state = inner.state.lock();
        let Some(entry) = state.queue.pop_front() else {
            if state.senders == 0 {
                return Poll::Ready(None);
            }
            let stale = match &state.receiver {
                Some(receiver) if receiver.will_wake(cx.waker()) => None,
                _ => state.receiver.replace(cx.waker().clone()),
            };
            drop(state);
            drop(stale);
            return Poll::Pending;
        };
        debug_assert!(entry.waiting.is_none(), "stage `{}` received a message that was still waiting", inner.name);
        let admitted = state.queue.get_mut(inner.size - 1).and_then(|entry| entry.waiting.take());
        drop(state);
        if let Some(admitted) = admitted {
            admitted.waker.wake();
        }
        Poll::Ready(Some(entry.msg))
    }
}

/// Remove the entry of the send `id` if it is still waiting.
fn take_waiting(state: &mut State, id: u64) -> Option<Entry> {
    let at = state.queue.iter().position(|entry| entry.waiting.as_ref().is_some_and(|w| w.id == id))?;
    state.queue.remove(at)
}

impl Inner {
    /// The mailboxes of the stages waiting to send here, with the type of each message.
    fn waiting(&self) -> Vec<(Weak<Inner>, &'static str)> {
        let state = self.state.lock();
        if state.closed {
            return Vec::new();
        }
        state
            .queue
            .iter()
            .filter_map(|entry| Some((entry.waiting.as_ref()?.from.clone(), entry.msg.typetag_name())))
            .collect()
    }
}

/// The cycle closed by `own` waiting to send `msg` into `to`, in sending order.
fn find_cycle(own: &Arc<Inner>, to: &Arc<Inner>, msg: &'static str) -> Option<Vec<BlockedSend>> {
    let mut cycle = vec![BlockedSend { from: own.name.clone(), to: to.name.clone(), msg }];
    if !Arc::ptr_eq(own, to) {
        let mut seen = BTreeSet::from([own.name.clone()]);
        if !trace_back(own, to, &mut seen, &mut cycle) {
            return None;
        }
        cycle[1..].reverse();
    }
    Some(cycle)
}

/// Search the stages that wait on `at`, directly or through others, for the stage of `to`.
fn trace_back(at: &Arc<Inner>, to: &Arc<Inner>, seen: &mut BTreeSet<Name>, path: &mut Vec<BlockedSend>) -> bool {
    for (from, msg) in at.waiting() {
        let Some(from) = from.upgrade() else {
            continue;
        };
        path.push(BlockedSend { from: from.name.clone(), to: at.name.clone(), msg });
        if Arc::ptr_eq(&from, to) || (seen.insert(from.name.clone()) && trace_back(&from, to, seen, path)) {
            return true;
        }
        path.pop();
    }
    false
}

#[cfg(test)]
mod tests {
    use std::{any::type_name, pin::pin};

    use super::*;

    fn open(name: &str, size: usize) -> (Sender, Receiver) {
        mailbox(Name::from(name), size)
    }

    fn msg(n: u32) -> Box<dyn SendData> {
        Box::new(n)
    }

    fn poll<F: Future>(fut: Pin<&mut F>) -> Poll<F::Output> {
        fut.poll(&mut Context::from_waker(Waker::noop()))
    }

    fn recv(rx: &Receiver) -> Poll<Option<u32>> {
        poll(pin!(rx.recv())).map(|msg| msg.map(|msg| *msg.cast::<u32>().expect("u32 message")))
    }

    fn blocked(from: &str, to: &str) -> BlockedSend {
        BlockedSend { from: Name::from(from), to: Name::from(to), msg: type_name::<u32>() }
    }

    fn fill(tx: &Sender) {
        while tx.try_send(msg(0)).is_ok() {}
    }

    #[test]
    fn sends_beyond_the_size_wait_and_are_admitted_in_order() {
        let (tx, rx) = open("dest", 1);
        assert!(matches!(poll(pin!(tx.send(msg(1), None))), Poll::Ready(Ok(()))));
        let mut second = pin!(tx.send(msg(2), None));
        let mut third = pin!(tx.send(msg(3), None));
        assert!(poll(second.as_mut()).is_pending());
        assert!(poll(third.as_mut()).is_pending());

        assert_eq!(recv(&rx), Poll::Ready(Some(1)));
        assert!(matches!(poll(second.as_mut()), Poll::Ready(Ok(()))));
        assert!(poll(third.as_mut()).is_pending(), "only one send moves up per received message");

        assert_eq!(recv(&rx), Poll::Ready(Some(2)));
        assert!(matches!(poll(third.as_mut()), Poll::Ready(Ok(()))));
        assert_eq!(recv(&rx), Poll::Ready(Some(3)));
        assert_eq!(recv(&rx), Poll::Pending);
    }

    #[test]
    fn try_send_does_not_pass_a_waiting_sender() {
        let (tx, rx) = open("dest", 1);
        assert!(tx.try_send(msg(1)).is_ok());
        let mut waiting = pin!(tx.send(msg(2), None));
        assert!(poll(waiting.as_mut()).is_pending());
        assert!(matches!(tx.try_send(msg(9)), Err(TrySendError::Full(_))));

        assert_eq!(recv(&rx), Poll::Ready(Some(1)));
        assert!(matches!(tx.try_send(msg(9)), Err(TrySendError::Full(_))), "the waiting sender owns the freed slot");
        assert_eq!(recv(&rx), Poll::Ready(Some(2)));
        assert!(tx.try_send(msg(3)).is_ok());
    }

    #[test]
    fn dropping_a_waiting_send_takes_the_message_back() {
        let (tx, rx) = open("dest", 1);
        assert!(tx.try_send(msg(1)).is_ok());
        let mut waiting = Box::pin(tx.send(msg(2), None));
        assert!(poll(waiting.as_mut()).is_pending());
        drop(waiting);

        assert_eq!(recv(&rx), Poll::Ready(Some(1)));
        assert_eq!(recv(&rx), Poll::Pending);
    }

    #[test]
    fn a_send_dropped_after_it_moved_up_is_still_delivered() {
        let (tx, rx) = open("dest", 1);
        assert!(tx.try_send(msg(1)).is_ok());
        let mut waiting = Box::pin(tx.send(msg(2), None));
        assert!(poll(waiting.as_mut()).is_pending());

        assert_eq!(recv(&rx), Poll::Ready(Some(1)));
        drop(waiting);
        assert_eq!(recv(&rx), Poll::Ready(Some(2)));
    }

    #[test]
    fn two_stages_waiting_on_each_other_deadlock() {
        let (a_tx, a_rx) = open("a", 1);
        let (b_tx, b_rx) = open("b", 1);
        fill(&a_tx);
        fill(&b_tx);

        let mut a_to_b = pin!(b_tx.send(msg(1), Some(&a_rx)));
        assert!(poll(a_to_b.as_mut()).is_pending());
        let Poll::Ready(Err(SendError::Deadlock(cycle))) = poll(pin!(a_tx.send(msg(2), Some(&b_rx)))) else {
            panic!("the second send closes the cycle");
        };
        assert_eq!(cycle, vec![blocked("b", "a"), blocked("a", "b")]);
        assert!(poll(a_to_b.as_mut()).is_pending());
        assert_eq!(recv(&a_rx), Poll::Ready(Some(0)));
        assert_eq!(recv(&a_rx), Poll::Pending, "the deadlocked message was taken back");
    }

    #[test]
    fn a_ring_of_three_reports_every_stage() {
        let (a_tx, a_rx) = open("a", 1);
        let (b_tx, b_rx) = open("b", 1);
        let (c_tx, c_rx) = open("c", 1);
        fill(&a_tx);
        fill(&b_tx);
        fill(&c_tx);

        let mut a_to_b = pin!(b_tx.send(msg(1), Some(&a_rx)));
        let mut b_to_c = pin!(c_tx.send(msg(2), Some(&b_rx)));
        assert!(poll(a_to_b.as_mut()).is_pending());
        assert!(poll(b_to_c.as_mut()).is_pending());
        let Poll::Ready(Err(SendError::Deadlock(cycle))) = poll(pin!(a_tx.send(msg(3), Some(&c_rx)))) else {
            panic!("the third send closes the ring");
        };
        assert_eq!(cycle, vec![blocked("c", "a"), blocked("a", "b"), blocked("b", "c")]);
    }

    #[test]
    fn a_chain_without_a_cycle_keeps_waiting() {
        let (_a_tx, a_rx) = open("a", 1);
        let (b_tx, b_rx) = open("b", 1);
        let (c_tx, c_rx) = open("c", 1);
        fill(&b_tx);
        fill(&c_tx);

        let mut a_to_b = pin!(b_tx.send(msg(1), Some(&a_rx)));
        let mut b_to_c = pin!(c_tx.send(msg(2), Some(&b_rx)));
        assert!(poll(a_to_b.as_mut()).is_pending());
        assert!(poll(b_to_c.as_mut()).is_pending());

        assert_eq!(recv(&c_rx), Poll::Ready(Some(0)));
        assert!(matches!(poll(b_to_c.as_mut()), Poll::Ready(Ok(()))));
    }

    #[test]
    fn sending_to_itself_when_full_is_a_deadlock() {
        let (tx, rx) = open("a", 1);
        fill(&tx);
        let Poll::Ready(Err(SendError::Deadlock(cycle))) = poll(pin!(tx.send(msg(1), Some(&rx)))) else {
            panic!("a stage waiting on its own mailbox can never receive");
        };
        assert_eq!(cycle, vec![blocked("a", "a")]);
        assert_eq!(recv(&rx), Poll::Ready(Some(0)));
        assert_eq!(recv(&rx), Poll::Pending, "the deadlocked message was taken back");
    }

    #[test]
    fn a_sender_without_a_mailbox_is_not_part_of_a_cycle() {
        let (a_tx, a_rx) = open("a", 1);
        let (b_tx, _b_rx) = open("b", 1);
        fill(&a_tx);
        fill(&b_tx);

        let mut b_to_a = pin!(a_tx.send(msg(1), None));
        let mut a_to_b = pin!(b_tx.send(msg(2), Some(&a_rx)));
        assert!(poll(b_to_a.as_mut()).is_pending());
        assert!(poll(a_to_b.as_mut()).is_pending());
    }

    #[test]
    fn the_walk_follows_every_stage_waiting_on_a_mailbox() {
        let (a_tx, a_rx) = open("a", 1);
        let (b_tx, b_rx) = open("b", 1);
        let (c_tx, c_rx) = open("c", 1);
        let (_d_tx, d_rx) = open("d", 1);
        fill(&a_tx);
        fill(&b_tx);
        fill(&c_tx);

        let mut d_to_a = pin!(a_tx.send(msg(1), Some(&d_rx)));
        let mut c_to_a = pin!(a_tx.send(msg(2), Some(&c_rx)));
        let mut b_to_c = pin!(c_tx.send(msg(3), Some(&b_rx)));
        assert!(poll(d_to_a.as_mut()).is_pending());
        assert!(poll(c_to_a.as_mut()).is_pending());
        assert!(poll(b_to_c.as_mut()).is_pending());
        let Poll::Ready(Err(SendError::Deadlock(cycle))) = poll(pin!(b_tx.send(msg(4), Some(&a_rx)))) else {
            panic!("the cycle runs through the second stage waiting on `a`");
        };
        assert_eq!(cycle, vec![blocked("a", "b"), blocked("b", "c"), blocked("c", "a")]);
    }

    #[test]
    fn closing_fails_every_waiting_send() {
        let (tx, rx) = open("dest", 1);
        fill(&tx);
        let mut first = pin!(tx.send(msg(1), None));
        let mut second = pin!(tx.send(msg(2), None));
        assert!(poll(first.as_mut()).is_pending());
        assert!(poll(second.as_mut()).is_pending());
        drop(rx);

        assert!(matches!(poll(first.as_mut()), Poll::Ready(Err(SendError::Closed))));
        assert!(matches!(poll(second.as_mut()), Poll::Ready(Err(SendError::Closed))));
    }

    #[test]
    fn closing_fails_a_waiting_send() {
        let (tx, rx) = open("dest", 1);
        assert!(tx.try_send(msg(1)).is_ok());
        let mut waiting = pin!(tx.send(msg(2), None));
        assert!(poll(waiting.as_mut()).is_pending());
        drop(rx);

        assert!(matches!(poll(waiting.as_mut()), Poll::Ready(Err(SendError::Closed))));
        assert!(matches!(poll(pin!(tx.send(msg(3), None))), Poll::Ready(Err(SendError::Closed))));
        assert!(matches!(tx.try_send(msg(4)), Err(TrySendError::Closed(_))));
    }

    #[test]
    fn closing_does_not_fail_a_send_that_already_moved_up() {
        let (tx, rx) = open("dest", 1);
        assert!(tx.try_send(msg(1)).is_ok());
        let mut waiting = pin!(tx.send(msg(2), None));
        assert!(poll(waiting.as_mut()).is_pending());
        assert_eq!(recv(&rx), Poll::Ready(Some(1)));
        drop(rx);

        assert!(matches!(poll(waiting.as_mut()), Poll::Ready(Ok(()))));
    }

    #[test]
    fn recv_ends_once_every_sender_is_gone() {
        let (tx, rx) = open("dest", 1);
        assert!(tx.try_send(msg(1)).is_ok());
        drop(tx.clone());
        assert_eq!(recv(&rx), Poll::Ready(Some(1)));
        assert_eq!(recv(&rx), Poll::Pending);
        drop(tx);
        assert_eq!(recv(&rx), Poll::Ready(None));
    }
}
