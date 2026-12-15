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

#![expect(clippy::panic, clippy::expect_used)]

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    future::Future,
    net::SocketAddr,
    num::NonZeroUsize,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Waker},
    time::Duration,
};

use amaru_consensus::block_validator::LedgerThreadStop;
use amaru_kernel::{HeaderHash, Peer};
use amaru_ouroboros::ConnectionId;
use amaru_protocols::{
    manager::ManagerMessage,
    network_effects::{
        AcceptEffect, AcceptError, ConnectEffect, ConnectError, ReceiveError, RecvEffect, SendEffect, SendError,
    },
    store_effects::{RollForwardChainEffect, SetBestChainTipEffect, SwitchToForkEffect},
};
use amaru_pure_stage::{
    Effect, Instant, Name, SendData, StageRef,
    simulation::{Blocked, Run, SimulationRunning},
    trace_buffer::TraceEntry,
};

use super::{
    GraphWakeReason, HeapLogEntry, InjectorShared, NetworkEvent, WorldConnectionProvider,
    world_connection_provider::WorldHeapItem,
};
use crate::tests::configuration::DummyLedgerDir;

/// How long [`WorldLoop::stop`] waits for each ledger thread to finish closing RocksDB.
const LEDGER_THREAD_STOP_TIMEOUT: Duration = Duration::from_secs(10);

/// World loop: pops the one physical `(time, sequence)` heap.
///
/// The heap lives on [`WorldConnectionProvider`]. Network hops enqueue there;
/// graph wakes are scheduled onto the same structure so `(time, sequence)` is
/// global. [`SimulationRunning`] bodies live in `graphs` by index. That Vec is
/// not a scheduler — a graph runs only when its wake is popped.
/// Completes Network UntilResolved effects only via `complete_external`.
pub struct WorldLoop {
    provider: Arc<WorldConnectionProvider>,
    graphs: Vec<SimulationRunning>,
    heap_log: Vec<HeapLogEntry>,
    /// Sequences of graph wakes superseded by an earlier reschedule.
    cancelled: BTreeSet<u64>,
    /// Current heap token `(time, sequence)` per graph, if scheduled.
    graph_on_heap: Vec<Option<(u64, u64)>>,
    /// Pending connects keyed by destination listener, not a process-wide FIFO.
    pending_connects: BTreeMap<SocketAddr, VecDeque<PendingConnect>>,
    pending_accepts: BTreeMap<SocketAddr, VecDeque<(usize, Name)>>,
    /// Accepts already paired on `ConnectAttempt` and waiting for the matching `Accepted` hop.
    claimed_accepts: BTreeMap<SocketAddr, VecDeque<(usize, Name)>>,
    pending_sends: BTreeMap<ConnectionId, VecDeque<(usize, Name)>>,
    pending_recvs: BTreeMap<ConnectionId, VecDeque<(usize, Name, NonZeroUsize)>>,
    /// Stages observed via [`Blocked::Terminated`] (and aborted children in that graph's trace).
    ///
    /// Keyed by `(graph_idx, Name)` so two `build_node` graphs can share mux/recv names.
    terminated_stages: BTreeSet<(usize, Name)>,
    /// Serve-only injector and the graph index it occupies. Owned here, not on [`SimulationRunning`].
    injector: Option<(usize, Arc<InjectorShared>)>,
    /// Fragment hashes waiting to become [`WorldHeapItem::Reveal`] hops.
    pending_reveals: VecDeque<HeaderHash>,
    /// True while a [`WorldHeapItem::Reveal`] is already on the heap.
    reveal_scheduled: bool,
    /// Set when a graph resumes a store effect that writes the best-chain pointer.
    best_chain_tip_updated: bool,
    /// Per-graph tracing dispatch. Installed only while that graph runs.
    subscribers: Vec<Option<tracing::Dispatch>>,
    /// Set by [`Self::halt`] to leave the current `run_until_horizon*` loop.
    halt: AtomicBool,
}

/// Same-timestamp heap pops before we treat the world as livelocked.
const SAME_TIME_POP_LIMIT: u32 = 50_000;

type Completion = (usize, Name, Box<dyn SendData>);

struct PendingConnect {
    graph_idx: usize,
    stage: Name,
    id: u64,
    attempt_seq: u64,
    timeout_seq: u64,
}

enum Posted {
    Connect { stage: Name, peer: Peer },
    Accept { stage: Name, listener: SocketAddr },
    Send { stage: Name, conn: ConnectionId },
    Recv { stage: Name, conn: ConnectionId, bytes: NonZeroUsize },
}

impl WorldLoop {
    pub fn new(provider: Arc<WorldConnectionProvider>, mut graphs: Vec<SimulationRunning>) -> Self {
        for graph in &mut graphs {
            graph.breakpoint("world_external", |effect| matches!(effect, Effect::External { .. }));
        }
        let graph_count = graphs.len();
        let graph_on_heap = vec![None; graph_count];
        let mut world = Self {
            provider,
            graphs,
            heap_log: Vec::new(),
            cancelled: BTreeSet::new(),
            graph_on_heap,
            pending_connects: BTreeMap::new(),
            pending_accepts: BTreeMap::new(),
            claimed_accepts: BTreeMap::new(),
            pending_sends: BTreeMap::new(),
            pending_recvs: BTreeMap::new(),
            terminated_stages: BTreeSet::new(),
            injector: None,
            pending_reveals: VecDeque::new(),
            reveal_scheduled: false,
            best_chain_tip_updated: false,
            subscribers: vec![None; graph_count],
            halt: AtomicBool::new(false),
        };
        for index in 0..world.graphs.len() {
            world.schedule_graph_if_needed(index);
        }
        world
    }

    pub fn graph(&self, index: usize) -> &SimulationRunning {
        &self.graphs[index]
    }

    /// Borrow the node graphs owned by this world.
    pub fn graphs(&self) -> &[SimulationRunning] {
        &self.graphs
    }

    /// Enqueue a typed message into a graph and schedule that graph if needed.
    ///
    /// World tests use this instead of reaching into a graph's scheduler. Keeping the wake-up
    /// step here preserves the same discrete-event ordering as network-delivered messages.
    pub fn enqueue_msg<Msg: SendData>(&mut self, graph: usize, stage: impl AsRef<StageRef<Msg>>, msg: Msg) {
        self.graphs[graph].enqueue_msg(stage, [msg]);
        self.schedule_graph_if_needed(graph);
    }

    /// Log events emitted while graph `index` runs go to `dispatch`.
    pub fn set_subscriber(&mut self, index: usize, dispatch: tracing::Dispatch) {
        self.subscribers[index] = Some(dispatch);
    }

    /// Trace only `graph_index` with `dispatch`. The injector and other nodes stay on the ambient subscriber.
    pub fn with_graph_tracing(mut self, graph_index: usize, dispatch: tracing::Dispatch) -> Self {
        if let Some(slot) = self.subscribers.get_mut(graph_index) {
            *slot = Some(dispatch);
        }
        self
    }

    /// Attach the serve-only injector handle this loop owns, at `graph_index` in `graphs`.
    pub fn with_injector(mut self, graph_index: usize, injector: Arc<InjectorShared>) -> Self {
        self.injector = Some((graph_index, injector));
        self
    }

    /// Number of inventory blocks the injector scanned at construction.
    pub fn inventory_len(&self) -> usize {
        self.injector.as_ref().map(|(_, injector)| injector.inventory_len()).unwrap_or(0)
    }

    /// Reveal inventory through `hash` and advertise that tip to the injector manager.
    pub fn reveal(&mut self, hash: HeaderHash) -> anyhow::Result<()> {
        let (graph_idx, injector) = self.injector.clone().ok_or_else(|| anyhow::anyhow!("world has no injector"))?;
        let point = injector.reveal_through(hash)?;
        let manager = injector.manager();
        self.graphs[graph_idx].enqueue_msg(&manager, [ManagerMessage::new_tip(point)]);
        self.schedule_graph_if_needed(graph_idx);
        Ok(())
    }

    /// Queue fragment hashes as Reveal hops, paced by the injector mailbox.
    pub fn schedule_reveals(&mut self, hashes: impl IntoIterator<Item = HeaderHash>) {
        self.pending_reveals.extend(hashes);
        self.kick_pending_reveal();
    }

    /// Place at most one Reveal on the heap, and only when the injector mailbox has room.
    fn kick_pending_reveal(&mut self) {
        if self.reveal_scheduled {
            return;
        }
        let Some((graph_idx, injector)) = self.injector.clone() else {
            return;
        };
        if self.pending_reveals.is_empty() {
            return;
        }
        let manager = injector.manager();
        if self.graphs[graph_idx].mailbox_len(&manager) >= self.graphs[graph_idx].mailbox_size() {
            return;
        }
        let hash = self.pending_reveals.pop_front().expect("non-empty");
        let now = self.provider.current_time_nanos();
        self.provider.schedule_item(now, WorldHeapItem::Reveal { hash });
        self.reveal_scheduled = true;
    }

    /// Run until no more heap events or graph wakes at-or-before horizon.
    ///
    /// Synchronous: the loop never waits on wall-clock time. Production graphs may
    /// `Handle::block_on` `DurationDist::Zero` effects, which cannot run inside an
    /// existing Tokio context.
    pub fn run_until_horizon(&mut self, horizon_nanos: u64) {
        self.run_until_horizon_with(horizon_nanos, Duration::MAX, |_| {});
    }

    /// Like [`Self::run_until_horizon`], calling `progress` at start, then every
    /// `progress_every` of wall time, then once more when the horizon is reached.
    pub fn run_until_horizon_with(
        &mut self,
        horizon_nanos: u64,
        progress_every: Duration,
        mut progress: impl FnMut(&Self),
    ) {
        let mut last_progress = std::time::Instant::now();
        progress(self);
        self.drive_until_horizon(horizon_nanos, |this| {
            let now = std::time::Instant::now();
            if now.saturating_duration_since(last_progress) >= progress_every {
                progress(this);
                last_progress = now;
            }
        });
        progress(self);
    }

    /// Run until horizon, invoking `on_tip` only after a graph resumes a store effect
    /// that writes the best-chain pointer (`RollForwardChain`, `SwitchToFork`, or
    /// `SetBestChainTip`).
    pub fn run_until_horizon_on_best_chain_tip(&mut self, horizon_nanos: u64, mut on_tip: impl FnMut(&Self)) {
        self.drive_until_horizon(horizon_nanos, |this| {
            if this.best_chain_tip_updated {
                this.best_chain_tip_updated = false;
                on_tip(this);
            }
        });
    }

    /// Run until horizon, invoking `on_event` after every heap event.
    pub fn run_until_horizon_observing(&mut self, horizon_nanos: u64, mut on_event: impl FnMut(&mut Self)) {
        self.drive_until_horizon(horizon_nanos, |this| on_event(this));
    }

    /// Whether the event just processed posted a best-chain write. Clears the flag.
    pub fn take_best_chain_tip_updated(&mut self) -> bool {
        std::mem::take(&mut self.best_chain_tip_updated)
    }

    /// Schedule each graph at `time_nanos` unless it already has an earlier wake.
    ///
    /// A later wake is replaced. Used to stop a run at a settle deadline instead of
    /// jumping to the next slot timer.
    pub fn schedule_graphs_at(&mut self, time_nanos: u64) {
        for index in 0..self.graphs.len() {
            self.schedule_graph(index, time_nanos, GraphWakeReason::Sleeping);
        }
    }

    /// Leave the current `run_until_horizon*` loop after the event in progress.
    pub fn halt(&self) {
        self.halt.store(true, Ordering::Relaxed);
    }

    fn drive_until_horizon(&mut self, horizon_nanos: u64, mut after_event: impl FnMut(&mut Self)) {
        let mut last_pop_time = None;
        let mut same_time_pops = 0u32;
        while !self.halt.load(Ordering::Relaxed)
            && let Some(entry) = self.provider.pop_at_or_before(horizon_nanos)
        {
            if self.cancelled.remove(&entry.sequence) {
                continue;
            }

            if last_pop_time == Some(entry.time_nanos) {
                same_time_pops += 1;
                assert!(
                    same_time_pops < SAME_TIME_POP_LIMIT,
                    "world livelock: {same_time_pops} events at t={}ns (graph/network not making progress)",
                    entry.time_nanos
                );
            } else {
                last_pop_time = Some(entry.time_nanos);
                same_time_pops = 0;
            }

            self.provider.set_time(entry.time_nanos);
            self.heap_log.push(HeapLogEntry::from(&entry));

            match entry.item {
                WorldHeapItem::Network(event) => {
                    let completions = self.completions_for_event(&event);
                    for completion in completions {
                        let graph_idx = completion.0;
                        self.resume(completion);
                        self.schedule_graph_if_needed(graph_idx);
                    }
                }
                WorldHeapItem::Graph { index, reason: _ } => {
                    self.graph_on_heap[index] = None;
                    self.wake_and_run_graph(index);
                    self.schedule_graph_if_needed(index);
                }
                WorldHeapItem::Reveal { hash } => {
                    self.reveal_scheduled = false;
                    self.reveal(hash).unwrap_or_else(|e| panic!("scheduled reveal {hash}: {e}"));
                }
            }
            self.kick_pending_reveal();
            after_event(self);
        }
    }

    fn schedule_graph_if_needed(&mut self, index: usize) {
        let graph = &mut self.graphs[index];
        graph.receive_inputs();
        let now = self.provider.current_time_nanos();
        let (time_nanos, reason) = if graph.has_runnable() {
            (now, GraphWakeReason::Runnable)
        } else if let Some(wakeup) = graph.next_wakeup() {
            (instant_nanos(wakeup), GraphWakeReason::Sleeping)
        } else {
            return;
        };
        self.schedule_graph(index, time_nanos, reason);
    }

    fn schedule_graph(&mut self, index: usize, time_nanos: u64, reason: GraphWakeReason) {
        if let Some((old_time, old_seq)) = self.graph_on_heap[index] {
            if old_time <= time_nanos {
                return;
            }
            self.cancelled.insert(old_seq);
        }
        let sequence = self.provider.schedule_item(time_nanos, WorldHeapItem::Graph { index, reason });
        self.graph_on_heap[index] = Some((time_nanos, sequence));
    }

    fn wake_and_run_graph(&mut self, index: usize) {
        let dispatch = self.subscribers.get(index).and_then(|dispatch| dispatch.clone());
        if let Some(dispatch) = dispatch {
            tracing::dispatcher::with_default(&dispatch, || self.drive_graph(index));
        } else {
            self.drive_graph(index);
        }
    }

    fn drive_graph(&mut self, index: usize) {
        let time_nanos = self.provider.current_time_nanos();
        let graph = &mut self.graphs[index];
        // Instant Ord uses duration_since_global_epoch. Skip due waits by their own Instant
        // first; reconstructing world time from sim_elapsed can miss a due wakeup and
        // reschedule the same Sleeping wake forever.
        if let Some(wakeup) = graph.next_wakeup()
            && instant_nanos(wakeup) <= time_nanos
        {
            graph.skip_to_next_wakeup(Some(wakeup));
        }
        let graph_now = graph.now();
        if instant_nanos(graph_now) < time_nanos {
            let world_now = graph_now - graph_now.sim_elapsed() + Duration::from_nanos(time_nanos);
            graph.skip_to_next_wakeup(Some(world_now));
        }
        self.run_graph_until_clock(index);
    }

    /// Run until the graph wants to advance the clock.
    ///
    /// A breakpoint is a network effect this loop completes from the heap. An
    /// effect future that is already ready, such as a name lookup, is delivered
    /// at the current time. A pending network future stays pending.
    fn run_graph_until_clock(&mut self, index: usize) {
        let mut delivered = 0u32;
        loop {
            match self.graphs[index].run(Run::default()) {
                Blocked::Breakpoint(_) => {
                    self.on_external(index);
                }
                Blocked::Deadlock(deadlock) => {
                    panic!("graph {index} deadlock:\n{}", self.graphs[index].format_deadlock(&deadlock));
                }
                Blocked::Terminated(name) => {
                    self.drop_pending_for_terminated(index, &name);
                    break;
                }
                Blocked::Idle | Blocked::Sleeping { .. } | Blocked::Busy { .. } => {
                    if !poll_ready_effect(&mut self.graphs[index]) {
                        break;
                    }
                    delivered += 1;
                    assert!(
                        delivered < SAME_TIME_POP_LIMIT,
                        "graph {index} livelock: {delivered} ready effects without reaching the clock"
                    );
                }
            }
        }
    }

    fn on_external(&mut self, graph_idx: usize) {
        let (posted, set_best_chain) = {
            let bp = self.graphs[graph_idx].breakpoint_effect();
            (classify_network(bp.effect()), is_best_chain_write(bp.effect()))
        };
        if let Some(Blocked::Terminated(name)) = self.graphs[graph_idx].interpret_breakpoint() {
            self.drop_pending_for_terminated(graph_idx, &name);
        }
        if set_best_chain {
            self.best_chain_tip_updated = true;
        }
        kick_external(&mut self.graphs[graph_idx]);
        if let Some(posted) = posted {
            self.track_or_complete(graph_idx, posted);
        }
    }

    fn track_or_complete(&mut self, graph_idx: usize, posted: Posted) {
        match posted {
            Posted::Connect { stage, peer } => {
                let target = SocketAddr::from(peer);
                let scheduled = self.provider.take_last_scheduled_connect().expect("connect scheduled a hop");
                self.pending_connects.entry(target).or_default().push_back(PendingConnect {
                    graph_idx,
                    stage,
                    id: scheduled.id,
                    attempt_seq: scheduled.attempt_seq,
                    timeout_seq: scheduled.timeout_seq,
                });
            }
            Posted::Accept { stage, listener } => {
                self.pending_accepts.entry(listener).or_default().push_back((graph_idx, stage));
            }
            Posted::Send { stage, conn } => {
                if self.provider.can_send(conn) {
                    self.pending_sends.entry(conn).or_default().push_back((graph_idx, stage));
                } else {
                    self.resume((
                        graph_idx,
                        stage,
                        Box::new(Err::<(), SendError>(SendError::new(conn, "connection reset"))) as Box<dyn SendData>,
                    ));
                    // Peer is already gone. Tear this half down too so a parked mux reader
                    // is not left on UntilResolved until a delayed Close hop, and the muxer
                    // is not left waiting for Written after the writer dies.
                    self.fail_pending_and_close(conn);
                }
            }
            Posted::Recv { stage, conn, bytes } => {
                self.pending_recvs.entry(conn).or_default().push_back((graph_idx, stage, bytes));
                for completion in self.drain_recvs(conn) {
                    self.resume(completion);
                }
            }
        }
    }

    fn take_pending_connect(&mut self, listener: SocketAddr, id: u64) -> Option<PendingConnect> {
        let queue = self.pending_connects.get_mut(&listener)?;
        let idx = queue.iter().position(|pending| pending.id == id)?;
        let item = queue.remove(idx)?;
        if queue.is_empty() {
            self.pending_connects.remove(&listener);
        }
        Some(item)
    }

    fn drain_recvs(&mut self, conn: ConnectionId) -> Vec<Completion> {
        let mut out = Vec::new();
        while let Some((graph_idx, stage, bytes_needed)) =
            self.pending_recvs.get(&conn).and_then(|q| q.front().cloned())
        {
            match self.provider.try_complete_recv(conn, bytes_needed) {
                Some(result) => {
                    if let Some(queue) = self.pending_recvs.get_mut(&conn) {
                        queue.pop_front();
                    }
                    if self.pending_recvs.get(&conn).is_some_and(|q| q.is_empty()) {
                        self.pending_recvs.remove(&conn);
                    }
                    out.push((
                        graph_idx,
                        stage,
                        Box::new(result.map_err(|e| ReceiveError::new(conn, e))) as Box<dyn SendData>,
                    ));
                }
                None => break,
            }
        }
        out
    }

    fn completions_for_event(&mut self, event: &NetworkEvent) -> Vec<Completion> {
        match event {
            NetworkEvent::ConnectAttempt { target, id } => {
                let Some(pending) = self.take_pending_connect(*target, *id) else {
                    return Vec::new();
                };
                self.cancelled.insert(pending.timeout_seq);
                if let Some(initiator_conn) = self.provider.pair_if_listening(*target) {
                    // Pair at most one queued accept per ConnectAttempt. Extra inbound
                    // handshakes stay queued until a later accept() posts.
                    if let Some(waiting) = self.pending_accepts.get_mut(target).and_then(|q| q.pop_front()) {
                        if self.pending_accepts.get(target).is_some_and(|q| q.is_empty()) {
                            self.pending_accepts.remove(target);
                        }
                        let (responder_conn, initiator_addr) =
                            self.provider.take_handshake(*target).expect("pair_connect queues a handshake");
                        self.claimed_accepts.entry(*target).or_default().push_back(waiting);
                        self.provider.schedule_wire(NetworkEvent::Accepted {
                            listener: *target,
                            responder_conn,
                            initiator_addr,
                        });
                    }
                    vec![(
                        pending.graph_idx,
                        pending.stage,
                        Box::new(Ok::<ConnectionId, ConnectError>(initiator_conn)) as Box<dyn SendData>,
                    )]
                } else {
                    vec![(
                        pending.graph_idx,
                        pending.stage,
                        Box::new(Err::<ConnectionId, ConnectError>(ConnectError::new(
                            loopback_peer(*target),
                            "connection refused",
                        ))) as Box<dyn SendData>,
                    )]
                }
            }
            NetworkEvent::ConnectTimeout { target, id } => {
                let Some(pending) = self.take_pending_connect(*target, *id) else {
                    return Vec::new();
                };
                self.cancelled.insert(pending.attempt_seq);
                vec![(
                    pending.graph_idx,
                    pending.stage,
                    Box::new(Err::<ConnectionId, ConnectError>(ConnectError::new(loopback_peer(*target), "timed out")))
                        as Box<dyn SendData>,
                )]
            }
            NetworkEvent::Accepted { listener, responder_conn, initiator_addr } => {
                let waiting = self
                    .claimed_accepts
                    .get_mut(listener)
                    .and_then(|q| q.pop_front())
                    .or_else(|| self.pending_accepts.get_mut(listener).and_then(|q| q.pop_front()));
                if self.claimed_accepts.get(listener).is_some_and(|q| q.is_empty()) {
                    self.claimed_accepts.remove(listener);
                }
                if self.pending_accepts.get(listener).is_some_and(|q| q.is_empty()) {
                    self.pending_accepts.remove(listener);
                }
                if let Some((graph_idx, stage_name)) = waiting {
                    let peer = loopback_peer(*initiator_addr);
                    vec![(
                        graph_idx,
                        stage_name,
                        Box::new(Ok::<_, AcceptError>((peer, *responder_conn))) as Box<dyn SendData>,
                    )]
                } else {
                    Vec::new()
                }
            }
            NetworkEvent::SendAck { conn } => {
                if let Some((graph_idx, stage_name)) = self.pending_sends.get_mut(conn).and_then(|q| q.pop_front()) {
                    if self.pending_sends.get(conn).is_some_and(|q| q.is_empty()) {
                        self.pending_sends.remove(conn);
                    }
                    let result = if self.provider.can_send(*conn) {
                        Ok(())
                    } else {
                        Err(SendError::new(*conn, "connection reset"))
                    };
                    vec![(graph_idx, stage_name, Box::new(result) as Box<dyn SendData>)]
                } else {
                    Vec::new()
                }
            }
            NetworkEvent::Deliver { conn, data } => {
                self.provider.deliver_to_inbox(*conn, data.clone());
                self.drain_recvs(*conn)
            }
            NetworkEvent::Close { conn } => {
                let peer = self.provider.close_endpoint(*conn);
                // RST is visible on both halves at once. Failing only `conn` leaves the
                // survivor's in-flight send to complete via SendAck (false Ok) and the
                // muxer to start another write that never gets Written.
                let mut out = fail_pending_on(&mut self.pending_sends, &mut self.pending_recvs, *conn);
                if let Some(peer) = peer {
                    out.extend(fail_pending_on(&mut self.pending_sends, &mut self.pending_recvs, peer));
                    self.provider.schedule_wire(NetworkEvent::Close { conn: peer });
                }
                out
            }
            NetworkEvent::PeerDisconnect => match self.provider.pick_live_connection_for_fault() {
                Some(conn) => self.completions_for_event(&NetworkEvent::Close { conn }),
                None => Vec::new(),
            },
        }
    }

    fn fail_pending_and_close(&mut self, conn: ConnectionId) {
        for completion in fail_pending_on(&mut self.pending_sends, &mut self.pending_recvs, conn) {
            self.resume(completion);
        }
        let _ = self.provider.close_endpoint(conn);
    }

    fn resume(&mut self, completion: Completion) {
        let graph_idx = completion.0;
        let dispatch = self.subscribers.get(graph_idx).and_then(Clone::clone);
        if let Some(dispatch) = dispatch {
            tracing::dispatcher::with_default(&dispatch, || self.resume_inner(completion));
        } else {
            self.resume_inner(completion);
        }
    }

    fn resume_inner(&mut self, (graph_idx, stage_name, result): Completion) {
        if self.terminated_stages.contains(&(graph_idx, stage_name.clone())) {
            return;
        }
        // Supervised children terminate with a tombstone to the parent, not
        // `Blocked::Terminated`. A later hop must not resume a removed stage.
        if !self.graphs[graph_idx].contains_stage(&stage_name) {
            self.terminated_stages.insert((graph_idx, stage_name));
            self.drop_matching_pending();
            return;
        }
        self.graphs[graph_idx].complete_external_box(&stage_name, result);
        kick_external(&mut self.graphs[graph_idx]);
    }

    /// Cancel queued network completions for a stage we have already seen terminate.
    ///
    /// Aborted children are taken from this graph's trace (`push_terminated`), not a
    /// world-global name. Heap events may still pop and log. They must not resume a gone stage.
    fn drop_pending_for_terminated(&mut self, graph_idx: usize, stage: &Name) {
        self.terminated_stages.insert((graph_idx, stage.clone()));
        let from_trace = self.graphs[graph_idx].trace_buffer().lock().hydrate_without_timestamps();
        for entry in from_trace {
            if let TraceEntry::Terminated { stage, .. } = entry {
                self.terminated_stages.insert((graph_idx, stage));
            }
        }
        self.drop_matching_pending();
    }

    fn drop_matching_pending(&mut self) {
        let gone = &self.terminated_stages;
        let mut cancel = Vec::new();
        self.pending_connects.retain(|_, queue| {
            queue.retain(|pending| {
                if gone.contains(&(pending.graph_idx, pending.stage.clone())) {
                    cancel.push(pending.attempt_seq);
                    cancel.push(pending.timeout_seq);
                    false
                } else {
                    true
                }
            });
            !queue.is_empty()
        });
        self.cancelled.extend(cancel);
        drop_stages_from_pending(&mut self.pending_accepts, gone);
        drop_stages_from_pending(&mut self.claimed_accepts, gone);
        drop_stages_from_pending(&mut self.pending_sends, gone);
        self.pending_recvs.retain(|_, queue| {
            queue.retain(|(graph_idx, name, _)| !gone.contains(&(*graph_idx, name.clone())));
            !queue.is_empty()
        });
    }

    /// Run until no more events and all graphs idle/terminated.
    pub fn run_to_completion(&mut self) {
        self.run_until_horizon(u64::MAX);
        self.assert_graphs_settled();
    }

    /// A serve-only injector stays parked on `accept` (immediate re-PullAccept).
    /// That is Busy, not Idle — the listen loop is the product.
    ///
    /// `ListenEffect` has a sampled duration, so a horizon-0 run is still Sleeping on that
    /// bind. Follow this graph's own wakes until accept is posted.
    pub fn assert_serving_accept(&mut self, graph_idx: usize) {
        for _ in 0..8 {
            match self.graphs[graph_idx].run(Run::default()) {
                Blocked::Busy { stages, .. } if stages.iter().any(|name| format!("{name}").contains("accept")) => {
                    return;
                }
                Blocked::Sleeping { next_wakeup } => {
                    let due = instant_nanos(next_wakeup);
                    let Some(next) = self.peek_next_event_time() else {
                        panic!("graph {graph_idx} sleeping until {due}ns with an empty heap");
                    };
                    assert_eq!(
                        next, due,
                        "graph {graph_idx} sleeping until {due}ns but the next heap event is {next}ns"
                    );
                    self.run_until_horizon(due);
                }
                other @ (Blocked::Idle
                | Blocked::Deadlock(_)
                | Blocked::Breakpoint(..)
                | Blocked::Busy { .. }
                | Blocked::Terminated(_)) => {
                    panic!("graph {graph_idx} expected parked accept, got {other:?}")
                }
            }
        }
        panic!("graph {graph_idx} did not park on accept");
    }

    fn assert_graphs_settled(&mut self) {
        for (graph_idx, graph) in self.graphs.iter_mut().enumerate() {
            match graph.run(Run::default()) {
                Blocked::Idle | Blocked::Terminated(_) => {}
                other @ (Blocked::Sleeping { .. }
                | Blocked::Deadlock(_)
                | Blocked::Breakpoint(..)
                | Blocked::Busy { .. }) => {
                    panic!("graph {graph_idx} expected idle/terminated, got {other:?}")
                }
            }
        }
    }

    /// Simulated time of the last popped heap item (nanoseconds).
    pub fn now_nanos(&self) -> u64 {
        self.provider.current_time_nanos()
    }

    /// Get the event log (network events and graph wakes, in pop order).
    pub fn heap_log(&self) -> Vec<HeapLogEntry> {
        self.heap_log.clone()
    }

    /// Borrow the event log without cloning.
    pub fn heap_log_ref(&self) -> &[HeapLogEntry] {
        &self.heap_log
    }

    /// Number of heap events popped so far (network hops and graph wakes).
    pub fn heap_len(&self) -> usize {
        self.heap_log.len()
    }

    /// Take the event log, leaving it empty.
    pub fn take_heap_log(&mut self) -> Vec<HeapLogEntry> {
        std::mem::take(&mut self.heap_log)
    }

    /// Drop node graphs and wait for each ledger thread to exit.
    ///
    /// The ledger thread owns RocksDB. Joining it here, with a timeout, keeps C++
    /// destructors off the process-exit path, which otherwise aborts with
    /// `pthread lock: Invalid argument`.
    pub fn stop(self) {
        self.stop_with_timeout(LEDGER_THREAD_STOP_TIMEOUT);
    }

    /// [`Self::stop`] with an explicit per-thread join deadline.
    pub fn stop_with_timeout(mut self, timeout: Duration) {
        self.join_background_threads(timeout);
    }

    fn join_background_threads(&mut self, timeout: Duration) {
        if self.graphs.is_empty() {
            return;
        }
        let mut stops = Vec::new();
        let mut dummy_dirs = Vec::new();
        for (index, graph) in self.graphs.iter().enumerate() {
            if let Ok(stop) = graph.resources().take::<LedgerThreadStop>() {
                stops.push((index, stop));
            }
            if let Ok(dir) = graph.resources().take::<DummyLedgerDir>() {
                dummy_dirs.push(dir);
            }
        }
        self.injector = None;
        self.graphs.clear();
        let already_panicking = std::thread::panicking();
        let mut failures = Vec::new();
        for (index, stop) in stops {
            if let Err(err) = stop.join_timeout(timeout) {
                let message = format!(
                    "ledger thread for graph {index} did not stop within {timeout:?}: {err}\n\
                     Drop the node graph so BlockValidator senders close, then join this thread \
                     before the test process exits; otherwise RocksDB's C++ destructor races \
                     process teardown and aborts with \"pthread lock: Invalid argument\"."
                );
                if already_panicking {
                    eprintln!("{message}");
                } else {
                    failures.push(message);
                }
            }
        }
        drop(dummy_dirs);
        if !failures.is_empty() {
            panic!("{}", failures.join("\n"));
        }
    }

    /// Peek next event time on the one physical heap.
    pub fn peek_next_event_time(&self) -> Option<u64> {
        self.provider.peek_next_event_time()
    }

    /// Live heap contents (not pop order), excluding cancelled graph wakes.
    ///
    /// Sorted by `(time, sequence)` so tests can assert a graph wake and a
    /// `NetworkEvent` share one heap before the loop pops either.
    pub fn heap_contents(&self) -> Vec<HeapLogEntry> {
        let mut entries: Vec<_> = self
            .provider
            .heap_entries()
            .iter()
            .filter(|entry| !self.cancelled.contains(&entry.sequence))
            .map(HeapLogEntry::from)
            .collect();
        entries.sort_by_key(|e| (e.time_nanos, e.sequence));
        entries
    }
}

impl Drop for WorldLoop {
    fn drop(&mut self) {
        self.join_background_threads(LEDGER_THREAD_STOP_TIMEOUT);
    }
}

fn loopback_peer(addr: SocketAddr) -> Peer {
    Peer::try_from(addr).expect("world sim uses unmapped IPv4")
}

fn instant_nanos(instant: Instant) -> u64 {
    u64::try_from(instant.sim_elapsed().as_nanos()).expect("sim time fits u64")
}

fn is_best_chain_write(effect: &Effect) -> bool {
    use std::any::Any;

    let Effect::External { effect: eff, .. } = effect else {
        return false;
    };
    let any = &**eff as &dyn Any;
    any.is::<RollForwardChainEffect>() || any.is::<SwitchToForkEffect>() || any.is::<SetBestChainTipEffect>()
}

fn classify_network(effect: &Effect) -> Option<Posted> {
    use std::any::Any;

    let Effect::External { at_stage, effect: eff } = effect else {
        return None;
    };
    let eff_any = &**eff as &dyn Any;
    if let Some(connect) = eff_any.downcast_ref::<ConnectEffect>() {
        Some(Posted::Connect { stage: at_stage.clone(), peer: connect.peer })
    } else if let Some(accept) = eff_any.downcast_ref::<AcceptEffect>() {
        Some(Posted::Accept { stage: at_stage.clone(), listener: accept.listener_addr })
    } else if let Some(send) = eff_any.downcast_ref::<SendEffect>() {
        Some(Posted::Send { stage: at_stage.clone(), conn: send.conn })
    } else {
        eff_any.downcast_ref::<RecvEffect>().map(|recv| Posted::Recv {
            stage: at_stage.clone(),
            conn: recv.conn,
            bytes: recv.bytes,
        })
    }
}

fn drop_stages_from_pending<K: Ord>(
    pending: &mut BTreeMap<K, VecDeque<(usize, Name)>>,
    gone: &BTreeSet<(usize, Name)>,
) {
    pending.retain(|_, queue| {
        queue.retain(|(graph_idx, name)| !gone.contains(&(*graph_idx, name.clone())));
        !queue.is_empty()
    });
}

fn fail_pending_on(
    pending_sends: &mut BTreeMap<ConnectionId, VecDeque<(usize, Name)>>,
    pending_recvs: &mut BTreeMap<ConnectionId, VecDeque<(usize, Name, NonZeroUsize)>>,
    conn: ConnectionId,
) -> Vec<Completion> {
    let mut out = Vec::new();
    if let Some(queue) = pending_sends.remove(&conn) {
        for (graph_idx, stage_name) in queue {
            out.push((
                graph_idx,
                stage_name,
                Box::new(Err::<(), SendError>(SendError::new(conn, "connection closed"))) as Box<dyn SendData>,
            ));
        }
    }
    if let Some(queue) = pending_recvs.remove(&conn) {
        for (graph_idx, stage_name, _) in queue {
            out.push((
                graph_idx,
                stage_name,
                Box::new(Err::<amaru_kernel::NonEmptyBytes, ReceiveError>(ReceiveError::new(conn, "connection closed")))
                    as Box<dyn SendData>,
            ));
        }
    }
    out
}

/// Poll `await_external_effect` once so provider methods run and Ready
/// futures (Listen, Close) complete. Never waits.
fn kick_external(graph: &mut SimulationRunning) {
    let _ = poll_ready_effect(graph);
}

/// Deliver one effect future that is already ready.
fn poll_ready_effect(graph: &mut SimulationRunning) -> bool {
    let mut fut = std::pin::pin!(graph.await_external_effect());
    matches!(fut.as_mut().poll(&mut Context::from_waker(Waker::noop())), Poll::Ready(Some(_)))
}
