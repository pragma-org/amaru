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

use std::{
    collections::{BTreeMap, BTreeSet},
    mem::take,
    time::Duration,
};

use amaru_kernel::{
    BlockHeight, Epoch, EraHistory, EraName, Header, HeaderHash, IsHeader, ORIGIN_HASH, Peer, PeerCandidate, Point,
    Slot, from_cbor_no_leftovers, num::CheckedSub,
};
use amaru_observability::{
    CarriedHeader, ChainChoice, ChainSyncProcess, Instrument, TraceContext,
    amaru::{
        consensus::{roll_backward::PROCESS as ROLL_BACKWARD_PROCESS, roll_forward::PROCESS as ROLL_FORWARD_PROCESS},
        network::perf::header::FORWARD,
    },
    debug, debug_record, debug_span, error, info, trace, warn,
};
use amaru_ouroboros::ConnectionId;
use amaru_ouroboros_traits::Nonces;
use amaru_protocols::{
    chainsync::{self, ChainSyncInitiatorMsg, HeaderContent},
    peer_tracking_effects::PeerTrack,
    store_effects::{GetBestChainTipEffect, Store},
};
use amaru_pure_stage::{Effects, Instant, OrTerminateWith, ScheduleId, StageRef};

use super::peer_selection::PeerSelectionMsg;
use crate::{
    consensus_mode::{ChainLag, ChainLagMonitor, ConsensusMode, LIVE_TIP_LAG, classify, tip_lateness},
    effects::{Ledger, LedgerOps, MaxStakeEpochEffect, VolatileTipEffect},
    errors::{ConsensusError, HeaderSlotTooFarInFuture, InvalidHeaderParentData, InvalidHeaderPoint},
    performance::{HeaderLifecycleOutcome, Performance},
};

/// Poll interval for [`TrackPeersMsg::RecheckLedger`] while headers wait on ledger height or stake.
pub const LEDGER_RECHECK_INTERVAL: Duration = Duration::from_millis(200);

/// Permissible header clock skew: slots whose onset is at most this far in the future are deferred.
/// Further ahead is treated as adversarial.
pub const MAX_HEADER_CLOCK_SKEW: Duration = Duration::from_secs(2);

/// Stage that tracks chainsync sessions from whom we receive headers.
///
/// Sessions are keyed by [`ConnectionId`]. On `Initialize` a session is recorded as connecting;
/// after `IntersectFound` tips are tracked. `Terminated` (from the connection stage when chainsync
/// ends or the connection dies) purges all per-connection state, including deferred headers.
///
/// For each established session it keeps the current and highest advertised tip, validates
/// incoming headers for protocol conformance and Praos rules, stores new headers, and notifies
/// `downstream` of new tips. Misbehaving peers are reported to `peer_selection` as adversarial.
/// An intersection miss stops that chainsync session and leaves the peer uninteresting. A
/// rollback discards deferred headers after the rollback point and keeps a still-deferred
/// rollback point and its ancestors. A rollback to a point that is neither in the store nor
/// still deferred on that connection is adversarial: the store holds every validated header
/// back to the snapshot it was seeded from, which is older than the longest honest rollback.
/// Neither path sends a new tip or a fetch.
///
/// # Construction
///
/// [`TrackPeers::new`] takes an [`EraHistory`], stage refs for peer selection and downstream,
/// and `max_peer_lead` (how many block heights a header may lead the applied ledger tip before
/// RequestNext is withheld). The latest published stake epoch is read from [`MaxStakeEpochEffect`]
/// when a header is missing stake data and on each recheck that still has stake work.
///
/// # Messages
///
/// - **`FromUpstream`**: ChainSync initiator results (`Initialize`, intersect, roll forward/backward).
/// - **`RecheckLedger`**: self-scheduled wake for deferred ledger-height, clock-skew, and
///   stake-distribution work. Reads the applied ledger height and, when a header is waiting on
///   stake, the latest published stake epoch, then rechecks deferred headers.
///
/// # Roll-forward path
///
/// 1. Decode the header (Conway only; failure → adversarial).
/// 2. If this peer already has deferred work, queue the header as `DeferReason::FollowUp`
///    (pipelined trailers) and return without validating yet.
/// 3. Compare `header.block_height() - max_peer_lead` to a cached applied ledger height
///    ([`VolatileTipEffect`], refreshed at most every 500 ms). If the header is too far ahead,
///    queue `DeferReason::LedgerHeight` **without** sending `RequestNext` and return.
/// 4. Otherwise send `RequestNext` early (pipelining), then `TrackPeers::try_roll_forward`.
///
/// `TrackPeers::try_roll_forward` runs protocol checks (parent, consecutive height, monotonic
/// slot, clock skew) and Praos validation via ledger `validate_header`. On success it advances
/// the peer tip, stores the header if new, and notifies `downstream` with [`NewTip`]. If
/// `RequestNext` was not already sent (e.g. after a height defer is released), it is sent after
/// success.
///
/// # Roll-backward path
///
/// A rollback resolves its point from the store, or from a header still deferred on that
/// connection. Deferred headers after the rollback point are dropped; a still-deferred rollback
/// point and its ancestors stay queued. The validated tip moves to the rollback point unless
/// that point is still deferred on this connection. The recheck timer is then updated for
/// whatever deferred work remains, and `RequestNext` is sent.
///
/// # Deferral
///
/// Headers that cannot be finished yet are kept in `deferred` with a reason:
///
/// - **LedgerHeight** — header height exceeds applied ledger by more than `max_peer_lead`.
///   `RequestNext` is not sent until the ledger catches up. Arms a single coalesced
///   `RecheckLedger` timer (poll interval [`LEDGER_RECHECK_INTERVAL`]).
/// - **StakeDistribution** — pool stake for the header's epoch is not yet known (at most one
///   epoch ahead of the latest published stake epoch). `RequestNext` may already have been
///   pipelined before validation failed. Shares the [`TrackPeersMsg::RecheckLedger`] timer
///   ([`LEDGER_RECHECK_INTERVAL`]). Each wake reads the published stake epoch and retries once
///   that epoch covers the header. The ledger publishes the snapshot from its own thread and
///   does not send into this stage.
/// - **ClockSkew** — header slot onset is at most [`MAX_HEADER_CLOCK_SKEW`] in the future.
///   Contributes the header onset as the next recheck deadline; `RequestNext` may already have been sent.
/// - **FollowUp** — further headers arrived while the peer was already deferred. Held until
///   earlier deferred items for that peer clear; no `RequestNext` from this path.
///
/// Far-ahead stake (more than one epoch beyond the latest published stake epoch) and far-future
/// slots (onset more than [`MAX_HEADER_CLOCK_SKEW`] ahead of local time, or a slot so far ahead
/// that onset cannot be computed) are adversarial, as are other validation failures. The peer is
/// removed and `peer_selection` is notified. Empty slots between consecutive headers are allowed
/// as long as the header is not in the future.
///
/// # Recheck
///
/// Deferred work that cannot proceed yet (ledger height, clock skew, stake distribution) shares
/// **one** outstanding `RecheckLedger` schedule (`recheck_timer`). The earliest deadline
/// among deferred items wins; a later arm does not replace an earlier timer; an earlier arm
/// cancels and replaces a later one. Height and stake poll at [`LEDGER_RECHECK_INTERVAL`]; clock
/// skew waits until the header's onset. After each recheck, the timer is re-armed only if such
/// work remains.
///
/// `TrackPeers::recheck_deferred` walks `deferred` in order. A peer stays blocked while any
/// earlier deferred item for that peer is still blocked (so FollowUps wait on prior
/// LedgerHeight / stake / clock items). When an item is ready, it is re-run through
/// `TrackPeers::try_roll_forward`. If re-running an item fails validation (adversarial), the
/// connection is purged and its remaining deferred items are dropped.
///
/// # Effects and sends
///
/// - **Effects**: `VolatileTipEffect`, [`MaxStakeEpochEffect`]
///   (published stake epoch; not a ledger-thread call), ledger `validate_header`, store load / has /
///   store, `clock`, `schedule_at` / `cancel_schedule` (coalesced deferred recheck). Trace context is
///   attached via [`TraceContext`] on ledger and store operations.
/// - **Sends**: per-peer `RequestNext` / `Done`; `Adversarial(peer, TraceContext)` to peer selection;
///   [`NewTip`] to downstream when a new header is stored.
///
/// Logging: INFO (init / intersect / rollback), DEBUG (store / defer), TRACE (roll-forward entry),
/// ERROR (failures), WARN (unknown intersect).
///
/// Exercised via the simulation harness in `test_setup.rs` and tests in `tests.rs`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TrackPeers {
    era_history: EraHistory,
    upstream: BTreeMap<ConnectionId, PerPeer>,
    peer_selection: StageRef<PeerSelectionMsg>,
    downstream: StageRef<NewTip>,
    max_peer_lead: u64,
    ledger_applied_block_height: BlockHeight,
    ledger_last_checked_at: Instant,
    deferred: Vec<DeferredHeader>,
    /// Single outstanding self-schedule for deferred rechecks.
    recheck_timer: Option<ScheduleId>,
    /// Compares near-now headers with the adopted tip.
    chain_lag: ChainLagMonitor,
}

/// Per-connection tip tracking for a chainsync session.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
enum PerPeer {
    /// Session started (`Initialize`); intersection not yet established.
    Connecting { peer: Peer },
    /// Intersection established; tips are tracked.
    Established { peer: Peer, current: Point, highest: Point },
}

impl PerPeer {
    fn established(&self) -> Option<(&Point, &Point)> {
        match self {
            PerPeer::Established { current, highest, .. } => Some((current, highest)),
            PerPeer::Connecting { .. } => None,
        }
    }

    fn established_mut(&mut self) -> Option<(&mut Point, &mut Point)> {
        match self {
            PerPeer::Established { current, highest, .. } => Some((current, highest)),
            PerPeer::Connecting { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
enum DeferReason {
    /// Wait until the ledger has reached at least this applied block height before asking the peer for more.
    LedgerHeight { min_height: BlockHeight, header: Header, tip: Point, variant: EraName },
    /// The header's validation requires a stake distribution that is not yet available; hold the
    /// data needed to re-validate and store once a published stake epoch covers it.
    StakeDistribution { epoch: Epoch, header: Header, tip: Point, variant: EraName, rn_sent: bool },
    /// Slot onset is in the near future (≤ [`MAX_HEADER_CLOCK_SKEW`]); defer validation until
    /// local time reaches it. Carries data to re-process later.
    ClockSkew { min_time: Instant, header: Header, tip: Point, variant: EraName, rn_sent: bool },
    /// A follow-up header that was received after a previous header was deferred.
    FollowUp { header: Header, tip: Point, variant: EraName },
}

impl DeferReason {
    fn as_str(&self) -> &'static str {
        match self {
            DeferReason::LedgerHeight { .. } => "ledger_height",
            DeferReason::StakeDistribution { .. } => "stake_distribution",
            DeferReason::ClockSkew { .. } => "clock_skew",
            DeferReason::FollowUp { .. } => "follow_up",
        }
    }

    fn header(&self) -> &Header {
        match self {
            DeferReason::LedgerHeight { header, .. }
            | DeferReason::StakeDistribution { header, .. }
            | DeferReason::ClockSkew { header, .. }
            | DeferReason::FollowUp { header, .. } => header,
        }
    }
}

/// A header (or request) that was deferred. The reason indicates what is blocking and what data
/// (if any) must be retained to resume.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct DeferredHeader {
    peer: Peer,
    conn_id: ConnectionId,
    handler: StageRef<chainsync::InitiatorMessage>,
    reason: DeferReason,
    trace_context: TraceContext<ROLL_FORWARD_PROCESS>,
    /// When the header was first received from upstream, retained across deferrals so the forward
    /// duration downstream is measured from the original ingress time.
    received_at: Instant,
}

impl PartialEq for DeferredHeader {
    fn eq(&self, other: &Self) -> bool {
        // `received_at` is a performance timestamp used only to measure durations downstream; it does
        // not define the identity of the deferred header, so it is excluded from equality.
        self.peer == other.peer
            && self.conn_id == other.conn_id
            && self.handler == other.handler
            && self.reason == other.reason
            && self.trace_context == other.trace_context
    }
}

struct RollForwardArgs {
    peer: Peer,
    conn_id: ConnectionId,
    sent_request_next: bool,
    handler: StageRef<chainsync::InitiatorMessage>,
    variant: EraName,
    header: Header,
    tip: Point,
    trace_context: TraceContext<ROLL_FORWARD_PROCESS>,
    /// When the header was first received from upstream.
    received_at: Instant,
}

impl From<DeferredHeader> for RollForwardArgs {
    fn from(dh: DeferredHeader) -> RollForwardArgs {
        let DeferredHeader { peer, conn_id, handler, reason, trace_context, received_at } = dh;
        match reason {
            DeferReason::LedgerHeight { header, tip, variant, .. } => RollForwardArgs {
                peer,
                conn_id,
                sent_request_next: false,
                handler,
                variant,
                header,
                tip,
                trace_context,
                received_at,
            },
            DeferReason::StakeDistribution { header, tip, variant, rn_sent, .. } => RollForwardArgs {
                peer,
                conn_id,
                sent_request_next: rn_sent,
                handler,
                variant,
                header,
                tip,
                trace_context,
                received_at,
            },
            DeferReason::ClockSkew { header, tip, variant, rn_sent, .. } => RollForwardArgs {
                peer,
                conn_id,
                sent_request_next: rn_sent,
                handler,
                variant,
                header,
                tip,
                trace_context,
                received_at,
            },
            DeferReason::FollowUp { header, tip, variant } => RollForwardArgs {
                peer,
                conn_id,
                sent_request_next: false,
                handler,
                variant,
                header,
                tip,
                trace_context,
                received_at,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum TrackPeersMsg {
    FromUpstream(ChainSyncInitiatorMsg),
    /// Self-scheduled wake for headers deferred on ledger height, clock skew, or stake distribution.
    RecheckLedger,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct NewTip {
    pub tip: Point,
    pub parent: Point,
    pub trace_context: TraceContext<ChainSyncProcess>,
    /// Forward span opened when this header was accepted. Chain selection still parents on
    /// [`trace_context`](Self::trace_context).
    pub forward_context: TraceContext<FORWARD>,
}

impl NewTip {
    pub fn new(tip: Point, parent: Point) -> Self {
        NewTip { tip, parent, trace_context: TraceContext::detached(), forward_context: TraceContext::detached() }
    }
}

fn ban_context(context: impl Into<TraceContext<ChainSyncProcess>>) -> TraceContext<CarriedHeader> {
    let chain_sync: TraceContext<ChainSyncProcess> = context.into();
    let choice: TraceContext<ChainChoice> = chain_sync.into();
    choice.into()
}

pub async fn stage(mut state: TrackPeers, msg: TrackPeersMsg, eff: Effects<TrackPeersMsg>) -> TrackPeers {
    match msg {
        TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg { peer, conn_id, handler, msg }) => {
            state.handle_from_upstream(peer, conn_id, handler, msg, eff).await;
        }
        TrackPeersMsg::RecheckLedger => {
            state.recheck_timer = None;
            state.recheck_deferred(&eff).await;
        }
    }
    state
}

impl TrackPeers {
    pub fn new(
        era_history: EraHistory,
        peer_selection: StageRef<PeerSelectionMsg>,
        downstream: StageRef<NewTip>,
        max_peer_lead: u64,
    ) -> Self {
        Self {
            era_history,
            upstream: BTreeMap::new(),
            peer_selection,
            downstream,
            max_peer_lead,
            deferred: Vec::new(),
            ledger_applied_block_height: BlockHeight::from(0),
            ledger_last_checked_at: Instant::at_offset(Duration::ZERO, Duration::ZERO),
            recheck_timer: None,
            chain_lag: ChainLagMonitor::default(),
        }
    }

    /// Insert or replace an established session's tips. For use in tests.
    #[cfg(test)]
    pub fn insert_peer(&mut self, peer: Peer, conn_id: ConnectionId, current: Point, highest: Point) {
        self.upstream.insert(conn_id, PerPeer::Established { peer, current, highest });
    }

    /// Record a connecting session. For use in tests.
    #[cfg(test)]
    pub fn record_connecting(&mut self, peer: Peer, conn_id: ConnectionId) {
        self.upstream.insert(conn_id, PerPeer::Connecting { peer });
    }

    /// Push a deferred FollowUp for tests (so purge can be exercised without full roll-forward setup).
    #[cfg(test)]
    pub fn push_deferred_for_tests(
        &mut self,
        peer: Peer,
        conn_id: ConnectionId,
        handler: StageRef<chainsync::InitiatorMessage>,
        header: Header,
        tip: Point,
    ) {
        self.deferred.push(DeferredHeader {
            peer,
            conn_id,
            handler,
            reason: DeferReason::FollowUp { header, tip, variant: EraName::Conway },
            trace_context: TraceContext::detached(),
            received_at: Instant::at_offset(Duration::ZERO, Duration::ZERO),
        });
    }

    /// A header near the wall clock is compared with the adopted tip at most once a minute.
    ///
    /// The effects and the log line live here; [`ChainLagMonitor`] keeps the state and decides.
    /// The first check while the tip is behind logs nothing. Finishing sync sees that header
    /// before the adoption that makes the tip live. A later check logs when the tip did not get
    /// closer, has not reached the height of the validated header behind the previous check, and
    /// sync adoptions are no longer arriving faster than 10 per second. A node at the tip sees
    /// each header before adopting it, so two long gaps between blocks log nothing.
    async fn note_chain_lag(&mut self, eff: &Effects<TrackPeersMsg>, peer: Peer, header: &Header, now: Instant) {
        if !self.chain_lag.is_due(now) {
            return;
        }
        if classify(header.slot(), now, &self.era_history) != ConsensusMode::Live {
            return;
        }
        self.chain_lag.record_check(now);
        let tip = eff.external(GetBestChainTipEffect).await;
        let Some(lateness) = tip_lateness(tip.slot(), now, &self.era_history) else {
            return;
        };
        if lateness < LIVE_TIP_LAG {
            self.chain_lag.caught_up();
            return;
        }
        let catching_up_fast = eff.external(Performance::sync_adoption_is_fast(now)).await;
        if self.chain_lag.judge(lateness, header.hash(), tip.block_height(), catching_up_fast) == ChainLag::Lagging {
            let live_slot = header.slot();
            let our_slot = tip.slot();
            let lag = live_slot - our_slot;
            error!(consensus::chainsync::CHAIN_LAGGING, peer, live_slot, our_slot, lag);
        }
    }

    /// Microseconds from the virtual start of `slot` to `received_at`, for header lifecycle metrics.
    ///
    /// Computed here (with [`EraHistory`]) so the performance resource stays free of calendar knowledge.
    fn slot_onset(&self, slot: Slot) -> Duration {
        self.era_history.slot_to_relative_time_unchecked_horizon(slot).unwrap_or_default()
    }

    fn slot_start_to_header_micros(&self, slot: Slot, received_at: Instant) -> u64 {
        let slot_start = self.slot_onset(slot);
        received_at.duration_since_global_epoch().saturating_sub(slot_start).as_micros() as u64
    }

    /// Validate an incoming header for protocol conformance.
    ///
    /// The received `tip` is the highest advertised tip for the peer as part of the RollForward message.
    ///
    /// If the store already holds evolved nonces for this header, it went through full validation
    /// before (nonces are only stored together with a validated header), so the header is skipped
    /// and `None` is returned. Otherwise the header is validated and the point of its parent is
    /// returned, together with the nonces to store alongside it.
    ///
    /// Note: a header can already sit in the chain store without carrying any nonces (legacy
    /// imports or incomplete migrations). Those still need to be validated so descendants can
    /// evolve nonces. Proper bootstrap stores nonces with every packaged header.
    #[expect(clippy::too_many_arguments)]
    async fn validate_header(
        &mut self,
        peer: &Peer,
        conn_id: ConnectionId,
        variant: EraName,
        header: &Header,
        tip: Point,
        ledger: &Ledger<ROLL_FORWARD_PROCESS>,
        store: &Store<ROLL_FORWARD_PROCESS>,
        current_time: Instant,
    ) -> Result<Option<(Point, Nonces)>, ConsensusError> {
        let era_name = self.era_history.slot_to_era_tag(header.slot())?;
        if era_name != variant {
            return Err(ConsensusError::EraNameMismatch { from_raw_header: variant, from_slot: era_name });
        }

        let Some((current, _highest)) = self.upstream.get(&conn_id).and_then(PerPeer::established) else {
            return Err(ConsensusError::UnknownPeer(*peer));
        };
        if header.parent_hash().unwrap_or(ORIGIN_HASH) != current.hash() {
            return Err(ConsensusError::InvalidHeaderParent(Box::new(InvalidHeaderParentData {
                peer: *peer,
                forwarded: header.point(),
                actual: header.parent_hash(),
                expected: *current,
            })));
        }
        if header.block_height() != current.block_height() + 1 {
            return Err(ConsensusError::InvalidHeaderHeight {
                actual: header.block_height(),
                expected: current.block_height() + 1,
            });
        }

        // this is the point up to which the upstream peer has validated its best chain, which
        // can be less advanced than the currently transmitted header
        let highest = tip;

        // Successive headers must have increasing slots; empty slots between them are allowed.
        if header.slot() <= current.slot() {
            return Err(ConsensusError::InvalidHeaderPoint(Box::new(InvalidHeaderPoint {
                actual: header.point(),
                parent: *current,
                highest,
            })));
        }

        // Compare the header's slot onset to local time (a duration bound, not a slot count).
        // Horizon-checked conversion: a peer-chosen slot beyond the foreseeable future is
        // `PastTimeHorizon` / `SlotTooFar` and adversarial. Do not use the unchecked variant,
        // which is only valid for slots already known to be in the past.
        let elapsed = current_time.duration_since_global_epoch();
        let onset = self.era_history.slot_to_relative_time(header.slot(), current.slot())?;
        if onset > elapsed {
            let delta = onset - elapsed;
            if delta > MAX_HEADER_CLOCK_SKEW {
                return Err(ConsensusError::HeaderSlotTooFarInFuture(Box::new(HeaderSlotTooFarInFuture {
                    actual: header.point(),
                    parent: *current,
                    highest,
                    onset_millis: onset.as_millis() as u64,
                    elapsed_millis: elapsed.as_millis() as u64,
                    delta_millis: delta.as_millis() as u64,
                    max_skew_millis: MAX_HEADER_CLOCK_SKEW.as_millis() as u64,
                })));
            }
            return Err(ConsensusError::HeaderSlotInNearFuture(header.slot()));
        }

        // Stored nonces are the durable proof that a header was fully validated: they are only
        // written together with the header they belong to, once it passed all the Praos checks.
        if store.get_nonces(&header.hash()).await.is_some() {
            return Ok(None);
        }
        let nonces = ledger
            .validate_header(header)
            .await
            .map_err(|e| ConsensusError::InvalidHeader(header.point(), Box::new(e)))?;
        Ok(Some((*current, nonces)))
    }

    async fn roll_forward(&mut self, conn_id: ConnectionId, header: &Header, tip: Point) {
        let Some((current, highest)) = self.upstream.get_mut(&conn_id).and_then(PerPeer::established_mut) else {
            return;
        };
        *current = header.point();
        *highest = tip;
    }

    /// Apply a peer rollback, keeping deferred headers at or before the rollback point.
    ///
    /// The rollback point may still be deferred on this connection, in which case it is not yet
    /// in the store. `current` stays at the last validated header until those kept headers are
    /// applied. Deferred headers after the rollback point are dropped.
    async fn roll_backward(
        &mut self,
        peer: &Peer,
        conn_id: ConnectionId,
        current: Point,
        tip: Point,
        store: &Store<ROLL_BACKWARD_PROCESS>,
    ) -> Result<Point, ConsensusError> {
        let (current_tip, is_deferred) = match store.load_point(&current.hash()).await {
            Some(point) => (point, false),
            None => self
                .deferred
                .iter()
                .find(|d| d.conn_id == conn_id && d.reason.header().hash() == current.hash())
                .map(|d| (d.reason.header().point(), true))
                .ok_or(ConsensusError::UnknownPoint(current.hash()))?,
        };
        let Some((current_ref, highest_ref)) = self.upstream.get_mut(&conn_id).and_then(PerPeer::established_mut)
        else {
            return Err(ConsensusError::UnknownPeer(*peer));
        };
        if !is_deferred {
            *current_ref = current_tip;
        }
        *highest_ref = tip;
        self.deferred.retain(|d| d.conn_id != conn_id || deferred_survives_rollback(d.reason.header(), current_tip));
        Ok(current_tip)
    }

    /// Parent of a rollback point, from the store when the header is stored, otherwise from a
    /// deferred header still held for this connection.
    async fn rollback_parent(
        &self,
        conn_id: ConnectionId,
        current_tip: Point,
        store: &Store<ROLL_BACKWARD_PROCESS>,
    ) -> Option<HeaderHash> {
        if let Some(h) = store.load_header(&current_tip.hash()).await {
            return h.parent_hash();
        }
        self.deferred
            .iter()
            .find(|d| d.conn_id == conn_id && d.reason.header().hash() == current_tip.hash())
            .and_then(|d| d.reason.header().parent_hash())
    }

    /// Remove all per-connection state for a chainsync session. Idempotent.
    fn purge_connection(&mut self, conn_id: ConnectionId) {
        self.upstream.remove(&conn_id);
        self.deferred.retain(|d| d.conn_id != conn_id);
    }

    /// True if this peer still has an upstream session or deferred work.
    fn peer_still_tracked(&self, peer: &Peer) -> bool {
        self.upstream.values().any(|pp| match pp {
            PerPeer::Connecting { peer: p } | PerPeer::Established { peer: p, .. } => p == peer,
        }) || self.deferred.iter().any(|d| &d.peer == peer)
    }

    /// Drop availability claims when the peer has no remaining sessions (scores kept).
    async fn clear_availability_if_gone(&self, peer: &Peer, eff: &Effects<TrackPeersMsg>) {
        if !self.peer_still_tracked(peer) {
            eff.external(Performance::clear_peer_availability(PeerCandidate::from(*peer))).await;
        }
    }

    /// Try to defer this header validation due to missing stake distribution.
    ///
    /// Returns the deferred header when the missing epoch is at most one ahead of the latest
    /// published stake epoch. Further ahead is adversarial (`None`).
    async fn try_defer_for_stake(
        args: &RollForwardArgs,
        error: &ConsensusError,
        eff: &Effects<TrackPeersMsg>,
    ) -> Option<DeferredHeader> {
        let validate_error = error.as_invalid_header()?;
        let target = validate_error.missing_stake_distribution()?;
        let known = eff.external(MaxStakeEpochEffect).await;

        // target more than one epoch ahead of known stake dists → adversarial; otherwise defer.
        // Use checked_sub so target < known does not panic (treat as defer / retry).
        if target.checked_sub(&known).is_some_and(|d| d > *Epoch::ONE) {
            return None;
        }
        Some(DeferredHeader {
            peer: args.peer,
            conn_id: args.conn_id,
            handler: args.handler.clone(),
            reason: DeferReason::StakeDistribution {
                epoch: target,
                header: args.header.clone(),
                tip: args.tip,
                variant: args.variant,
                rn_sent: args.sent_request_next,
            },
            trace_context: args.trace_context.clone(),
            received_at: args.received_at,
        })
    }

    /// Try to defer this header validation due to the slot being slightly in the future (clock skew).
    /// Returns true if deferred. The caller must arm the coalesced recheck timer after enqueueing.
    async fn try_defer_for_clock_skew(
        &mut self,
        args: &RollForwardArgs,
        error: &ConsensusError,
        eff: &Effects<TrackPeersMsg>,
    ) -> Option<DeferredHeader> {
        if !matches!(error, ConsensusError::HeaderSlotInNearFuture(_)) {
            return None;
        }
        let (current, _) = self.upstream.get(&args.conn_id).and_then(PerPeer::established)?;
        // Same horizon-checked conversion as `validate_header`; failure → no deferral (adversarial).
        let now = eff.clock().await;
        let elapsed = now.duration_since_global_epoch();
        let onset = self.era_history.slot_to_relative_time(args.header.slot(), current.slot()).ok()?;
        let wait = onset.saturating_sub(elapsed);
        Some(DeferredHeader {
            peer: args.peer,
            conn_id: args.conn_id,
            handler: args.handler.clone(),
            reason: DeferReason::ClockSkew {
                min_time: now + wait,
                header: args.header.clone(),
                tip: args.tip,
                variant: args.variant,
                rn_sent: args.sent_request_next,
            },
            trace_context: args.trace_context.clone(),
            received_at: args.received_at,
        })
    }

    /// Earliest instant at which deferred work should be rechecked.
    fn next_recheck_at(&self, now: Instant) -> Option<Instant> {
        self.deferred
            .iter()
            .filter_map(|d| match &d.reason {
                DeferReason::LedgerHeight { .. } | DeferReason::StakeDistribution { .. } => {
                    Some(now + LEDGER_RECHECK_INTERVAL)
                }
                DeferReason::ClockSkew { min_time, .. } => Some(*min_time),
                DeferReason::FollowUp { .. } => None,
            })
            .min()
    }

    /// Ensure at most one outstanding `RecheckLedger` while deferred work still needs a wake.
    async fn ensure_recheck_armed(&mut self, eff: &Effects<TrackPeersMsg>) {
        let needs_timer = self.deferred.iter().any(|d| {
            matches!(
                d.reason,
                DeferReason::LedgerHeight { .. }
                    | DeferReason::ClockSkew { .. }
                    | DeferReason::StakeDistribution { .. }
            )
        });
        if !needs_timer {
            if let Some(id) = self.recheck_timer.take() {
                eff.cancel_schedule(id).await;
            }
            return;
        }
        let now = eff.clock().await;
        let Some(when) = self.next_recheck_at(now) else {
            return;
        };
        match self.recheck_timer {
            Some(id) if id.time() <= when => {}
            Some(id) => {
                eff.cancel_schedule(id).await;
                let id = eff.schedule_at(TrackPeersMsg::RecheckLedger, when).await;
                self.recheck_timer = Some(id);
            }
            None => {
                let id = eff.schedule_at(TrackPeersMsg::RecheckLedger, when).await;
                self.recheck_timer = Some(id);
            }
        }
    }

    /// Queue a header whose validation cannot proceed yet, tracing what is blocking it.
    ///
    /// Every new deferral goes through here so no reason stays invisible. Re-deferring an entry
    /// that is still blocked (during a recheck) deliberately does not come through here: nothing
    /// changed, and it would emit once per recheck tick for as long as the block lasts.
    fn defer(&mut self, deferred: DeferredHeader) {
        let header = deferred.reason.header();
        match &deferred.reason {
            DeferReason::LedgerHeight { min_height, .. } => {
                debug!(
                    consensus::chainsync::HEADER_DEFERRED,
                    peer = &deferred.peer,
                    reason = deferred.reason.as_str(),
                    header_hash = header.hash(),
                    header_height = header.block_height().as_u64(),
                    ledger_height = self.ledger_applied_block_height.as_u64(),
                    limit = min_height.as_u64()
                );
            }
            DeferReason::StakeDistribution { .. } | DeferReason::ClockSkew { .. } | DeferReason::FollowUp { .. } => {
                debug!(
                    consensus::chainsync::HEADER_DEFERRED,
                    peer = &deferred.peer,
                    reason = deferred.reason.as_str(),
                    header_hash = header.hash()
                );
            }
        }
        self.deferred.push(deferred);
    }

    fn is_deferred(&self, conn_id: ConnectionId) -> bool {
        self.deferred.iter().any(|d| d.conn_id == conn_id)
    }

    /// Try to execute a roll forward from a peer. Preconditions like maximum distance from applied
    /// ledger height have already been checked. Stake distribution unavailability leads to deferral,
    /// so that this method can be called again later with the same inputs. `Ok(())` is also
    /// returned in case the peer was removed due to an unrecoverable error.
    #[expect(clippy::result_large_err)]
    async fn try_roll_forward(
        &mut self,
        args: RollForwardArgs,
        eff: &Effects<TrackPeersMsg>,
        now: Instant,
    ) -> Result<(), DeferredHeader> {
        let RollForwardArgs { peer, conn_id, variant, header, tip, trace_context, .. } = &args;

        let ledger = Ledger::new(eff.clone()).with_trace_context(trace_context);
        let store = Store::new(eff.clone()).with_trace_context(trace_context);

        let result = self.validate_header(peer, *conn_id, *variant, header, *tip, &ledger, &store, now).await;
        let validated = match result {
            Ok(validated) => {
                self.chain_lag.header_validated(header.hash(), header.block_height());
                validated
            }
            Err(error) => {
                if let Some(dh) = Self::try_defer_for_stake(&args, &error, eff).await {
                    return Err(dh);
                } else if let Some(dh) = self.try_defer_for_clock_skew(&args, &error, eff).await {
                    return Err(dh);
                }
                record_header_rejected(
                    eff,
                    HeaderLifecycleOutcome::InvalidHeader,
                    Some(*peer),
                    Some(header.hash()),
                    Some(error.to_string()),
                )
                .await;

                self.purge_connection(*conn_id);
                eff.send(
                    &self.peer_selection,
                    PeerSelectionMsg::Adversarial(args.peer, ban_context(args.trace_context)),
                )
                .await;
                return Ok(());
            }
        };
        self.roll_forward(*conn_id, header, *tip).await;

        // now we can destructure to consume the pieces
        let RollForwardArgs { peer, header, tip, sent_request_next, handler, trace_context, received_at, .. } = args;
        let header_tip = header.point();
        let current = header_tip;
        let header_parent = header.parent_hash();
        match validated {
            None => {
                debug!(
                    consensus::chainsync::ROLL_FORWARD_DONE,
                    peer,
                    current,
                    highest = tip,
                    current_height = u64::from(current.block_height()),
                    tip_height = u64::from(tip.block_height()),
                    outcome = "already_stored"
                );
                let slot_start_to_header_micros = self.slot_start_to_header_micros(header_tip.slot(), received_at);
                let slot_onset = self.slot_onset(header_tip.slot());
                let already_stored = true;
                eff.external(Performance::record_header_announcement(
                    PeerCandidate::from(peer),
                    header_tip,
                    header_parent,
                    received_at,
                    slot_start_to_header_micros,
                    slot_onset,
                    already_stored,
                ))
                .await;
            }
            Some((parent, nonces)) => {
                // the header and its nonces are stored atomically, so that stored nonces always
                // denote a fully validated header, and follow-up headers can be validated
                store
                    .store_validated_header(&header, &nonces)
                    .or_terminate_with(eff, async |e| {
                        let error = ConsensusError::StoreHeaderFailed(header.hash(), e);
                        record_header_rejected(
                            eff,
                            HeaderLifecycleOutcome::StoreHeaderError,
                            Some(peer),
                            Some(current.hash()),
                            Some(error.to_string()),
                        )
                        .await;
                    })
                    .await;
                let slot_start_to_header_micros = self.slot_start_to_header_micros(header_tip.slot(), received_at);
                let slot_onset = self.slot_onset(header_tip.slot());
                let already_stored = false;
                let forward_context = eff
                    .external(Performance::open_header_forward(header_tip.hash(), Some(trace_context.clone())))
                    .await;
                eff.external(Performance::record_header_announcement(
                    PeerCandidate::from(peer),
                    header_tip,
                    header_parent,
                    received_at,
                    slot_start_to_header_micros,
                    slot_onset,
                    already_stored,
                ))
                .await;
                debug!(
                    consensus::chainsync::ROLL_FORWARD_DONE,
                    peer,
                    current,
                    highest = tip,
                    current_height = u64::from(current.block_height()),
                    tip_height = u64::from(tip.block_height()),
                    outcome = "stored"
                );
                eff.send(
                    &self.downstream,
                    NewTip { tip: header_tip, parent, trace_context: trace_context.into(), forward_context },
                )
                .await;
            }
        }

        if !sent_request_next {
            eff.send(&handler, chainsync::InitiatorMessage::RequestNext).await;
        }
        Ok(())
    }

    async fn handle_from_upstream(
        &mut self,
        peer: Peer,
        conn_id: ConnectionId,
        handler: StageRef<chainsync::InitiatorMessage>,
        msg: chainsync::InitiatorResult,
        eff: Effects<TrackPeersMsg>,
    ) {
        use amaru_protocols::chainsync::InitiatorResult::*;
        match msg {
            Initialize => {
                let had_state =
                    self.upstream.contains_key(&conn_id) || self.deferred.iter().any(|d| d.conn_id == conn_id);
                if had_state {
                    warn!(consensus::chainsync::REINITIALIZED, peer, conn_id = conn_id.as_u64());
                    self.purge_connection(conn_id);
                }
                info!(consensus::chainsync::INITIALIZED, peer, conn_id = conn_id.as_u64());
                self.upstream.insert(conn_id, PerPeer::Connecting { peer });
            }
            Terminated => {
                info!(consensus::chainsync::TERMINATED, peer, conn_id = conn_id.as_u64());
                self.purge_connection(conn_id);
                self.clear_availability_if_gone(&peer, &eff).await;
            }
            IntersectFound(current, tip) => {
                let current_tip = Store::new(eff.clone()).load_point(&current.hash()).await;
                let Some(current_tip) = current_tip else {
                    warn!(consensus::chainsync::UNKNOWN_INTERSECTION_POINT, peer, current, highest = tip);
                    eff.send(&handler, chainsync::InitiatorMessage::Done).await;
                    return;
                };
                info!(
                    consensus::chainsync::INTERSECT_FOUND,
                    peer,
                    conn_id = conn_id.as_u64(),
                    current = current_tip,
                    highest = tip,
                    tip_height = u64::from(tip.block_height())
                );
                let now = eff.clock().await;
                eff.external(Performance::record_intersection(PeerCandidate::from(peer), current_tip, None, now)).await;
                self.upstream.insert(conn_id, PerPeer::Established { peer, current: current_tip, highest: tip });
            }
            IntersectNotFound(tip) => {
                info!(consensus::chainsync::INTERSECT_NOT_FOUND, peer, highest = tip);
                // Not a ban. Ending the session tears this bearer down; selection holds the peer off from the close.
                let now = eff.clock().await;
                PeerTrack::new(&eff).record_uninteresting(peer, conn_id, now).await;
                eff.send(&handler, chainsync::InitiatorMessage::Done).await;
                self.purge_connection(conn_id);
                self.clear_availability_if_gone(&peer, &eff).await;
            }
            RollForward(header_content, tip) => {
                let span = debug_span!(root, consensus::roll_forward::PROCESS, tip, peer);
                let trace_context: TraceContext<ROLL_FORWARD_PROCESS> = (&span).into();
                async {
                    trace!(
                        consensus::chainsync::ROLL_FORWARD,
                        peer,
                        variant = header_content.variant.as_str(),
                        highest = tip
                    );

                    let variant = header_content.variant;
                    let probe = decode_header(header_content, &peer);
                    let header = match probe {
                        Ok(h) => h,
                        Err(error) => {
                            self.purge_connection(conn_id);
                            record_header_rejected(
                                &eff,
                                HeaderLifecycleOutcome::UndecodableHeader,
                                Some(peer),
                                None,
                                Some(error.to_string()),
                            )
                            .await;
                            eff.send(
                                &self.peer_selection,
                                PeerSelectionMsg::Adversarial(peer, ban_context(trace_context.clone())),
                            )
                            .await;
                            return;
                        }
                    };
                    debug_record!(consensus::roll_forward::PROCESS, header_hash = header.hash());

                    let now = eff.clock().await;
                    self.note_chain_lag(&eff, peer, &header, now).await;

                    if self.is_deferred(conn_id) {
                        self.defer(DeferredHeader {
                            peer,
                            conn_id,
                            handler,
                            reason: DeferReason::FollowUp { header, tip, variant },
                            trace_context,
                            received_at: now,
                        });
                        return;
                    }

                    let header_height = header.block_height();
                    let limit = header_height - self.max_peer_lead;
                    // maybe update ledger applied block height (rate-limited to 500ms or initial)
                    if limit > self.ledger_applied_block_height
                        && (now.saturating_since(self.ledger_last_checked_at) > Duration::from_millis(500)
                            || self.ledger_applied_block_height == BlockHeight::from(0))
                    {
                        self.ledger_last_checked_at = now;
                        self.ledger_applied_block_height = eff.external(VolatileTipEffect).await.block_height();
                    }

                    let ledger_height = self.ledger_applied_block_height;
                    if ledger_height < limit {
                        self.defer(DeferredHeader {
                            peer,
                            conn_id,
                            handler: handler.clone(),
                            reason: DeferReason::LedgerHeight {
                                header: header.clone(),
                                tip,
                                variant,
                                min_height: limit,
                            },
                            trace_context,
                            received_at: now,
                        });
                        self.ensure_recheck_armed(&eff).await;
                        return;
                    }

                    eff.send(&handler, chainsync::InitiatorMessage::RequestNext).await;
                    let args = RollForwardArgs {
                        peer,
                        conn_id,
                        sent_request_next: true,
                        handler,
                        variant,
                        header,
                        tip,
                        trace_context,
                        received_at: now,
                    };
                    if let Err(dh) = self.try_roll_forward(args, &eff, now).await {
                        self.defer(dh);
                        self.ensure_recheck_armed(&eff).await;
                    }
                }
                .instrument(span.into())
                .await
            }
            RollBackward(current, tip) => {
                info!(
                    consensus::chainsync::ROLL_BACKWARD,
                    peer,
                    current,
                    highest = tip,
                    tip_height = u64::from(tip.block_height())
                );
                let span = debug_span!(root, consensus::roll_backward::PROCESS, current, tip, peer);
                let trace_context: TraceContext<ROLL_BACKWARD_PROCESS> = (&span).into();
                async {
                    let store = Store::new(eff.clone()).with_trace_context(&trace_context);
                    match self.roll_backward(&peer, conn_id, current, tip, &store).await {
                        Ok(current_tip) => {
                            self.ensure_recheck_armed(&eff).await;
                            eff.send(&handler, chainsync::InitiatorMessage::RequestNext).await;
                            let parent =
                                self.rollback_parent(conn_id, current_tip, &store).await.filter(|p| *p != ORIGIN_HASH);
                            let now = eff.clock().await;
                            eff.external(Performance::record_rollback(
                                PeerCandidate::from(peer),
                                current_tip,
                                parent,
                                now,
                            ))
                            .await;
                        }
                        // A missing hash is included. The point is neither stored nor still
                        // deferred on this connection, so it is not a chain this node can follow.
                        Err(error) => {
                            error!(consensus::chainsync::ROLL_BACKWARD_FAILED, peer, error = error.to_string());
                            eff.send(&handler, chainsync::InitiatorMessage::RequestNext).await;
                            self.purge_connection(conn_id);
                            eff.send(
                                &self.peer_selection,
                                PeerSelectionMsg::Adversarial(peer, ban_context(trace_context)),
                            )
                            .await;
                        }
                    }
                }
                .instrument(span.into())
                .await
            }
        }
    }

    async fn recheck_deferred(&mut self, eff: &Effects<TrackPeersMsg>) {
        let curr_height = eff.external(VolatileTipEffect).await.block_height();
        self.ledger_applied_block_height = curr_height;
        // Read before the walk so a header stays deferred without another validation until this
        // epoch covers it. A missing read keeps the header deferred.
        let known_stake_epoch =
            if self.deferred.iter().any(|d| matches!(d.reason, DeferReason::StakeDistribution { .. })) {
                Some(eff.external(MaxStakeEpochEffect).await)
            } else {
                None
            };

        let current_time = eff.clock().await;

        // try_roll_forward may purge a connection, which removes its entries from
        // self.deferred. Iterating over a taken copy keeps that reentrant mutation
        // from invalidating the iteration; entries already taken out are beyond the
        // purge's reach, so they are skipped explicitly.
        let mut blocked = BTreeSet::new();
        for d in take(&mut self.deferred) {
            let conn_id = d.conn_id;
            if !self.upstream.contains_key(&conn_id) {
                continue;
            }
            let defer = blocked.contains(&conn_id)
                || match &d.reason {
                    DeferReason::LedgerHeight { min_height, .. } => curr_height < *min_height,
                    DeferReason::StakeDistribution { epoch, .. } => {
                        known_stake_epoch.is_none_or(|known| known < *epoch)
                    }
                    DeferReason::ClockSkew { min_time, .. } => current_time < *min_time,
                    DeferReason::FollowUp { .. } => false,
                };
            if defer {
                blocked.insert(conn_id);
                self.deferred.push(d);
                continue;
            }

            if let Err(dh) = self.try_roll_forward(d.into(), eff, current_time).await {
                // the connection must still be marked as blocked
                blocked.insert(conn_id);
                self.defer(dh);
            }
        }
        self.ensure_recheck_armed(eff).await;
    }
}

/// True when a deferred header is the rollback point or an ancestor of it.
fn deferred_survives_rollback(header: &Header, rollback: Point) -> bool {
    let height = header.block_height();
    let rollback_height = rollback.block_height();
    height < rollback_height || (height == rollback_height && header.hash() == rollback.hash())
}

pub fn decode_header(raw_header: HeaderContent, peer: &Peer) -> Result<Header, ConsensusError> {
    let span = debug_span!(consensus::header::DECODE, peer);
    let _guard = span.enter();
    // need to list all the variants supported by the current Amaru implementation
    if !matches!(raw_header.variant, EraName::Conway) {
        return Err(ConsensusError::InvalidHeaderVariant(raw_header.variant));
    }
    from_cbor_no_leftovers(&raw_header.cbor)
        .map_err(|reason| ConsensusError::CannotDecodeHeader { header: raw_header.cbor, reason: reason.to_string() })
}

/// Record a header rejected on reception via the performance resource (no lifecycle durations).
async fn record_header_rejected<T: amaru_pure_stage::SendData + Sync>(
    eff: &Effects<T>,
    outcome: HeaderLifecycleOutcome,
    peer: Option<Peer>,
    hash: Option<amaru_kernel::HeaderHash>,
    error: Option<String>,
) {
    eff.external(Performance::record_header_rejected_with(outcome, peer.map(PeerCandidate::from), hash, error)).await;
}

#[cfg(test)]
mod test_setup;
#[cfg(test)]
mod tests;
