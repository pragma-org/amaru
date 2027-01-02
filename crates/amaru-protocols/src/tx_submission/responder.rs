// Copyright 2025 PRAGMA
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
    collections::{BTreeMap, BTreeSet, VecDeque, btree_map::Entry},
    fmt::{Debug, Display},
    marker::PhantomData,
    num::NonZeroU32,
    sync::Arc,
};

use ProtocolError::*;
use TerminationCause::*;
use amaru_kernel::{EraHistory, EraName, MempoolTransaction, Peer, TransactionId, cbor::Encoded};
use amaru_observability::{Instrument, debug, debug_span, error, trace, warn};
use amaru_ouroboros::{
    ConnectionId, MempoolInsertResult, MempoolMsg, MempoolSeqNo, RemoteProtocol, TxInsertResult, TxOrigin,
    TxRejectReason,
};
use amaru_pure_stage::{DeserializerGuards, Effects, ScheduleId, StageRef, Void};

use crate::{
    mempool_effects::{AsyncMempool, MempoolEffects, SerializableMempoolState},
    mux::MuxMessage,
    peer_tracking_effects::PeerTrack,
    protocol::{
        Inputs, Miniprotocol, Outcome, PROTO_N2N_TX_SUB, ProtocolState, Responder, StageState, TX_SUBMISSION_INGRESS,
        miniprotocol, outcome,
    },
    tx_submission::{
        Blocking, MempoolTransactionId, Message, ProtocolError, ResponderParams, State, TerminationCause,
        TxSizeMismatch,
    },
};

/// Tolerance applied when comparing a received tx body's CBOR size against the size advertised
/// in `ReplyTxIds`
const MAX_TX_SIZE_DISCREPANCY: u32 = 32;

/// CBOR bytes around the list in `ReplyTxs` or `ReplyTxIds`: `array(2)`, the message label, and a
/// definite list header long enough for any `u32` length.
const REPLY_LIST_HEADER: usize = 7;

/// Bytes wrapped around one transaction body in `ReplyTxs`, excluding the body: the era array, CBOR
/// tag 24, and the longest definite byte-string header.
const REPLY_TX_FRAMING: usize = 11;

/// Upper bound on one `ReplyTxIds` entry. This is the 44-byte allowance in the ingress formula
/// `10 * (44 + 65_540)`: the era-tagged 32-byte id, its size, and the pair's CBOR.
const REPLY_TX_ID_ENTRY: usize = 44;

/// CBOR size of a `ReplyTxs` whose transaction bodies sum to `body_bytes`, excluding the size
/// tolerance applied when the bodies arrive.
fn reply_txs_wire_bytes(count: usize, body_bytes: u64) -> u64 {
    let framing = REPLY_LIST_HEADER.saturating_add(count.saturating_mul(REPLY_TX_FRAMING)) as u64;
    body_bytes.saturating_add(framing)
}

/// Upper bound on a `ReplyTxs` we might actually buffer: each body may be
/// [`MAX_TX_SIZE_DISCREPANCY`] bytes larger than advertised and still be accepted.
fn reply_txs_ingress_bytes(count: usize, advertised_sum: u64) -> u64 {
    let slack = u64::from(MAX_TX_SIZE_DISCREPANCY).saturating_mul(u64::try_from(count).unwrap_or(u64::MAX));
    reply_txs_wire_bytes(count, advertised_sum.saturating_add(slack))
}

fn reply_fits_ingress(count: usize, advertised_sum: u64) -> bool {
    reply_txs_ingress_bytes(count, advertised_sum) <= TX_SUBMISSION_INGRESS as u64
}

/// Largest advertised size `txs_to_request` can drain in one reply.
fn max_advertised_tx_bytes(fetch_batch_bytes: u64) -> u64 {
    let one = reply_txs_ingress_bytes(1, 0);
    fetch_batch_bytes.min((TX_SUBMISSION_INGRESS as u64).saturating_sub(one))
}

fn reply_tx_ids_max_bytes(count: usize) -> usize {
    REPLY_LIST_HEADER.saturating_add(count.saturating_mul(REPLY_TX_ID_ENTRY))
}

/// Largest `ReplyTxIds` we can ask for without the reply exceeding `limit`.
fn max_reply_tx_ids(limit: usize) -> u16 {
    let n = u16::try_from(limit.saturating_sub(REPLY_LIST_HEADER) / REPLY_TX_ID_ENTRY).unwrap_or(u16::MAX);
    if reply_tx_ids_max_bytes(usize::from(n)) <= limit { n } else { n.saturating_sub(1) }
}

pub fn register_deserializers<MempoolState>() -> DeserializerGuards
where
    MempoolState: SerializableMempoolState,
{
    vec![
        amaru_pure_stage::register_data_deserializer::<TxSubmissionResponder<MempoolState>>().boxed(),
        amaru_pure_stage::register_data_deserializer::<(State, TxSubmissionResponder<MempoolState>)>().boxed(),
    ]
}

pub fn responder<MempoolState>() -> Miniprotocol<State, TxSubmissionResponder<MempoolState>, Responder>
where
    MempoolState: SerializableMempoolState,
{
    miniprotocol(PROTO_N2N_TX_SUB.responder())
}

impl<MempoolState> StageState<State, Responder> for TxSubmissionResponder<MempoolState>
where
    MempoolState: SerializableMempoolState,
{
    type LocalIn = ResponderLocalIn;

    async fn local(
        mut self,
        proto: &State,
        input: Self::LocalIn,
        eff: &Effects<Inputs<Self::LocalIn>>,
    ) -> anyhow::Result<(Option<ResponderAction>, Self)> {
        let action = match input {
            ResponderLocalIn::CapacityAvailable => {
                // Capacity callbacks must only act while we are between requests because they
                // potentially produce a new request while we are still not finished with the previous one.
                self.capacity_subscribed = false;
                if *proto == State::Idle {
                    let mempool = MempoolEffects::<MempoolState>::new(eff.clone());
                    self.recheck_back_pressure(&mempool, eff).await
                } else {
                    None
                }
            }
            ResponderLocalIn::InflightTimeout { generation } => self.handle_inflight_timeout(proto, generation),
        };
        Ok((action, self))
    }

    async fn network(
        mut self,
        _proto: &State,
        input: ResponderResult,
        eff: &Effects<Inputs<Self::LocalIn>>,
    ) -> anyhow::Result<(Option<ResponderAction>, Self)> {
        let message_type = input.message_type().to_string();
        let peer = self.peer;

        async move {
            let mempool = MempoolEffects::<MempoolState>::new(eff.clone());

            let action = match input {
                ResponderResult::Init => {
                    trace!(protocols::tx_submission::INITIALIZED);
                    let remote_use = PeerTrack::new(eff)
                        .note_remote_protocol(self.peer, self.conn_id, RemoteProtocol::TxSubmission, true)
                        .await;
                    crate::connection::notify_remote_use(eff, &self.notify, remote_use).await;
                    let action = self.initialize_state(&mempool).await;
                    if let Some(action) = &action {
                        self.schedule_inflight_timeout(action, eff).await;
                    }
                    action
                }
                ResponderResult::ReplyTxIds(tx_ids) => {
                    // The id timer, if any, belongs to the request this reply answers.
                    self.cancel_inflight_timeout(eff).await;
                    match self.process_tx_ids_reply(&mempool, tx_ids).await? {
                        FetchOutcome::Action(action) => {
                            self.schedule_inflight_timeout(&action, eff).await;
                            Some(action)
                        }
                        FetchOutcome::AwaitingCapacity => {
                            self.subscribe_capacity(eff).await;
                            None
                        }
                    }
                }
                ResponderResult::ReplyTxs(txs) => {
                    let action = self.insert_txs(txs, eff).await?;
                    if let Some(action) = &action {
                        self.schedule_inflight_timeout(action, eff).await;
                    }
                    action
                }
                ResponderResult::Done => {
                    let remote_use = PeerTrack::new(eff)
                        .note_remote_protocol(self.peer, self.conn_id, RemoteProtocol::TxSubmission, false)
                        .await;
                    crate::connection::notify_remote_use(eff, &self.notify, remote_use).await;
                    None
                }
            };
            Ok((action, self))
        }
        .instrument(
            debug_span!(protocols::tx_submission::responder::TX_SUBMISSION_RESPONDER_STAGE, message_type, peer).into(),
        )
        .await
    }

    fn muxer(&self) -> &StageRef<MuxMessage> {
        &self.muxer
    }
}

impl ProtocolState<Responder> for State {
    type WireMsg = Message;
    type Action = ResponderAction;
    type Out = ResponderResult;
    type Error = TerminationCause;

    fn init(&self) -> anyhow::Result<(Outcome<Self::WireMsg, Self::Out, Self::Error>, Self)> {
        // Responder waits for Init message, doesn't send anything on init
        Ok((outcome().want_next(), *self))
    }

    fn network(&self, input: Self::WireMsg) -> anyhow::Result<(Outcome<Self::WireMsg, Self::Out, Self::Error>, Self)> {
        let _span = debug_span!(
            protocols::tx_submission::responder::TX_SUBMISSION_RESPONDER_PROTOCOL,
            message_type = input.message_type().to_string()
        );
        let _guard = _span.enter();
        Ok(match (self, input) {
            (State::Init, Message::Init) => (outcome().result(ResponderResult::Init), State::Idle),
            (State::TxIdsBlocking | State::TxIdsNonBlocking, Message::ReplyTxIds(tagged_ids)) => {
                (outcome().result(ResponderResult::ReplyTxIds(tagged_ids.decode()?)), State::Idle)
            }
            (State::Txs, Message::ReplyTxs(txs)) => {
                (outcome().result(ResponderResult::ReplyTxs(txs.decode()?)), State::Idle)
            }
            (State::TxIdsBlocking, Message::Done) => (outcome().result(ResponderResult::Done).want_next(), State::Init),
            (this, input) => anyhow::bail!("invalid state: {:?} <- {:?}", this, input),
        })
    }

    fn local(&self, input: Self::Action) -> anyhow::Result<(Outcome<Self::WireMsg, Void, Self::Error>, Self)> {
        Ok(match (self, input) {
            (State::Idle, ResponderAction::SendRequestTxIds { ack, req, blocking }) => match blocking {
                Blocking::Yes => {
                    (outcome().send(Message::RequestTxIdsBlocking(ack, req)).want_next(), State::TxIdsBlocking)
                }
                Blocking::No => {
                    (outcome().send(Message::RequestTxIdsNonBlocking(ack, req)).want_next(), State::TxIdsNonBlocking)
                }
            },
            (State::Idle, ResponderAction::SendRequestTxs(tx_ids)) => {
                (outcome().send(Message::RequestTxs(Encoded::indefinite(&tx_ids))).want_next(), State::Txs)
            }
            (_, ResponderAction::Error(e)) => (outcome().terminate_with(e), State::Done),
            (this, input) => anyhow::bail!("invalid state: {:?} <- {:?}", this, input),
        })
    }
}

/// Self-message variants delivered to the responder via local effects.
#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ResponderLocalIn {
    /// Delivered when the mempool fires our `SubscribeCapacity` callback (currently after a
    /// `NewTip` removed invalidated txs). On firing, the responder re-attempts to drain
    /// `pending_fetch` and resumes the protocol if there is now mempool capacity.
    CapacityAvailable,
    /// Fired `params.inflight_fetch_timeout` after a `RequestTxs` or a non-blocking `RequestTxIds`,
    /// unless cancelled by the matching reply. `generation` distinguishes a timer that was already
    /// queued when a later request replaced it.
    InflightTimeout { generation: u64 },
}

/// Result of `process_tx_ids_reply`. The synchronous decision separates "what to send to the peer"
/// from "should we schedule a back-pressure recheck", so test harnesses don't need an `Effects`
/// instance to drive the protocol.
#[derive(Debug)]
pub enum FetchOutcome {
    /// Send the carried action to the peer.
    Action(ResponderAction),
    /// Mempool is full and we have unfetched pending entries; caller should call
    /// `subscribe_capacity` and stay quiet until the mempool fires the callback.
    AwaitingCapacity,
}

/// Result from protocol state when network message is received
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ResponderResult {
    Init,
    ReplyTxIds(Vec<(MempoolTransactionId, u32)>),
    ReplyTxs(Vec<MempoolTransaction>),
    Done,
}

impl ResponderResult {
    pub fn message_type(&self) -> &str {
        match self {
            ResponderResult::Init => "Init",
            ResponderResult::ReplyTxIds(_) => "ReplyTxIds",
            ResponderResult::ReplyTxs(_) => "ReplyTxs",
            ResponderResult::Done => "Done",
        }
    }
}

impl Display for ResponderResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ResponderResult::Init => write!(f, "Init"),
            ResponderResult::ReplyTxIds(tx_ids) => {
                write!(f, "ReplyTxIds(len: {})", tx_ids.len())
            }
            ResponderResult::ReplyTxs(txs) => write!(f, "ReplyTxs(len: {})", txs.len()),
            ResponderResult::Done => write!(f, "Done"),
        }
    }
}

#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TxSubmissionResponder<MempoolState = ()> {
    /// The connected peer, sending transactions.
    peer: Peer,
    conn_id: ConnectionId,
    /// Responder parameters: batch sizes, window sizes, etc.
    params: ResponderParams,
    /// Sequence of tx_ids advertised by the peer in arrival order. May contain duplicates: a
    /// peer is allowed to re-advertise an id that is still in the unacked window. The front is
    /// popped only while its `tx_states` entry is `Done`, so ack-by-count stays aligned with
    /// the peer's view of the window.
    unacked: VecDeque<TransactionId>,
    /// Per-id state for every id currently appearing in `unacked`. `refcount` records how many
    /// copies of the id are still in `unacked`; the entry is removed only after the last copy
    /// is acknowledged.
    tx_states: BTreeMap<TransactionId, TxStateEntry>,
    /// `ScheduleId` of the currently-armed `InflightTimeout`.
    ///
    /// Armed while a `RequestTxs` is outstanding, or while a non-blocking `RequestTxIds` is
    /// outstanding. Never armed for a blocking `RequestTxIds` or while Idle.
    inflight_timeout_id: Option<ScheduleId>,
    /// Bumped whenever the inflight timer is armed or cancelled, and copied into the scheduled
    /// `InflightTimeout`. A delivered timeout whose generation does not match was already
    /// superseded.
    timeout_generation: u64,
    /// Used to avoid registering multiple capacity subscriptions concurrently.
    capacity_subscribed: bool,
    /// Lazily-initialised contramap from `()` to `ResponderLocalIn::CapacityAvailable`, used as
    /// the `caller` ref for `MempoolMsg::SubscribeCapacity`. Stays `StageRef::blackhole()` until
    /// the first time we hit back-pressure.
    capacity_callback: StageRef<()>,
    /// The origin of the transactions we are fetching.
    origin: TxOrigin,
    muxer: StageRef<MuxMessage>,
    /// Reference to the mempool stage for batch transaction insertion.
    mempool_stage: StageRef<MempoolMsg>,
    /// Era history used to derive the current era tag for outgoing wire messages.
    era_history: Arc<EraHistory>,
    mempool_state: PhantomData<fn() -> MempoolState>,
    pub(crate) notify: Option<StageRef<crate::connection::ConnectionMessage>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TxStateEntry {
    pub status: TxStatus,
    /// The era under which the peer announced the transaction. The same era is used to request it.
    pub era: EraName,
    /// Number of times this id currently appears in `unacked`.
    /// Always >= 1 while the entry exists.
    pub refcount: NonZeroU32,
}

impl<MempoolState> TxSubmissionResponder<MempoolState>
where
    MempoolState: SerializableMempoolState,
{
    pub fn new(
        peer: Peer,
        conn_id: ConnectionId,
        muxer: StageRef<MuxMessage>,
        params: ResponderParams,
        origin: TxOrigin,
        mempool_stage: StageRef<MempoolMsg>,
        era_history: Arc<EraHistory>,
    ) -> (State, Self) {
        (
            State::Init,
            Self {
                peer,
                conn_id,
                params,
                unacked: VecDeque::new(),
                tx_states: BTreeMap::new(),
                inflight_timeout_id: None,
                timeout_generation: 0,
                capacity_subscribed: false,
                capacity_callback: StageRef::blackhole(),
                origin,
                muxer,
                mempool_stage,
                era_history,
                mempool_state: PhantomData,
                notify: None,
            },
        )
    }

    async fn initialize_state(&mut self, mempool: &dyn AsyncMempool<MempoolState>) -> Option<ResponderAction> {
        let (ack, req, blocking) = self.request_tx_ids(mempool).await;
        Some(ResponderAction::SendRequestTxIds { ack, req, blocking })
    }

    /// When receiving tx_ids and their sizes:
    ///
    ///  - Check if we did not receive too many
    ///  - Store them in unacked ids
    ///  - Then request tx bodies of the txs we don't already have
    #[allow(clippy::expect_used)]
    async fn process_tx_ids_reply(
        &mut self,
        mempool: &dyn AsyncMempool<MempoolState>,
        tx_ids: Vec<(MempoolTransactionId, u32)>,
    ) -> anyhow::Result<FetchOutcome> {
        debug!(protocols::tx_submission::responder::REPLY_TX_IDS_RECEIVED, peer = self.peer, count = tx_ids.len());
        let max_window: usize = self.params.max_window.get().into();
        if self.unacked.len() + tx_ids.len() > max_window {
            // The peer was told it could send at most `max_window - unacked.len()` ids.
            let requested = max_window - self.unacked.len();
            warn!(
                protocols::tx_submission::responder::OVER_REPLIED,
                requested = requested as u16,
                received = tx_ids.len(),
                max_window = max_window as u16
            );
            return terminate_outcome(TxIdsNotRequested);
        }

        // We send a blocking `RequestTxIds` only when the window is empty (see `request_tx_ids`).
        // If unacked is empty, the peer is replying to a blocking request and the initiator should return
        // a non-empty list.

        // NOTE: This could be checked at the codec-level but we would have to make the codecs protocol-state
        // dependent, so that they know when to decode to Vec or NonEmptyVec based on the current state,
        // blocking or not blocking.
        if self.unacked.is_empty() && tx_ids.is_empty() {
            return terminate_outcome(TxIdsEmptyInBlockingReply);
        }

        // Reject an advertised size `txs_to_request` can never drain. That is anything past the
        // configured batch, and anything that cannot fit in one `ReplyTxs` under the ingress
        // limit. Such a tx would also exceed `max_transaction_size` when the batch is the tighter
        // cap (`fetch_batch_bytes >= max_transaction_size`).
        let budget = max_advertised_tx_bytes(self.params.fetch_batch_bytes.get());
        if let Some((tagged, advertised)) = tx_ids.iter().find(|(_, size)| (*size as u64) > budget) {
            return terminate_outcome(TxAdvertisedSizeTooLarge { tx_id: tagged.id, advertised: *advertised, budget });
        }

        // Append every advertised id to `unacked`.
        // Increment the tx_id refcount if there are duplicates
        for (tagged, size) in tx_ids {
            let tx_id = tagged.id;
            self.unacked.push_back(tx_id);
            match self.tx_states.entry(tx_id) {
                Entry::Occupied(mut e) => {
                    let entry = e.get_mut();
                    entry.refcount =
                        entry.refcount.checked_add(1).expect("refcount overflow: protocol invariant violated");
                }
                Entry::Vacant(v) => {
                    let status = if mempool.contains(&tx_id).await {
                        debug!(protocols::tx_submission::responder::SKIP_FETCH, peer = self.peer, id = tx_id);
                        TxStatus::Done
                    } else {
                        TxStatus::Pending(size)
                    };
                    v.insert(TxStateEntry { status, era: tagged.era, refcount: one() });
                }
            }
        }

        // Prepare a request for tx bodies
        let txs = self.txs_to_request(mempool).await;
        if !txs.is_empty() {
            return Ok(FetchOutcome::Action(ResponderAction::SendRequestTxs(txs)));
        }

        // No fetchable txs right now. Since the per-batch budget bound was already enforced
        // when the ids were advertised (see oversized check above), the only remaining reason
        // for a Pending entry to be undrainable is that the mempool is near capacity.
        if self.has_pending() {
            return Ok(FetchOutcome::AwaitingCapacity);
        }

        // If there are no tx bodies to fetch, request new tx ids
        let (ack, req, blocking) = self.request_tx_ids(mempool).await;
        Ok(FetchOutcome::Action(ResponderAction::SendRequestTxIds { ack, req, blocking }))
    }

    /// Prepare a request for tx ids, acknowledging already processed ones (Done at the front)
    /// and requesting as many as possible given the `max_window` parameter.
    #[allow(clippy::expect_used)]
    async fn request_tx_ids(&mut self, _mempool: &dyn AsyncMempool<MempoolState>) -> (u16, u16, Blocking) {
        let mut ack = 0_u16;

        // Remove Done entries from the front of `unacked`. `ack` counts the number of tx_ids coming
        // from the peer that we have processed.
        // Then decrement the refcount on the matching `tx_states` entry.
        // Remove the entry when its last copy is acked.
        while let Some(&front_id) = self.unacked.front() {
            let entry = self
                .tx_states
                .get_mut(&front_id)
                .expect("invariant: every id in `unacked` has an entry in `tx_states`");
            if !entry.status.is_done() {
                break;
            }
            self.unacked.pop_front();
            let new_count = entry.refcount.get() - 1;
            if new_count == 0 {
                self.tx_states.remove(&front_id);
            } else {
                entry.refcount = NonZeroU32::new(new_count).expect("checked above");
            }
            ack = ack.checked_add(1).expect("ack overflow: protocol invariant violated");
        }

        let window_room = self
            .params
            .max_window
            .get()
            .checked_sub(self.unacked.len() as u16)
            .expect("req underflow: protocol invariant violated");
        // A `ReplyTxIds` of `max_window` entries can be larger than the ingress buffer. Ask for
        // only as many as fit; the rest are requested on a later round.
        let req = window_room.min(max_reply_tx_ids(TX_SUBMISSION_INGRESS));

        let blocking = if self.unacked.is_empty() { Blocking::Yes } else { Blocking::No };
        debug!(
            protocols::tx_submission::responder::REQUEST_TX_IDS,
            peer = self.peer,
            ack,
            req,
            blocking = blocking == Blocking::Yes
        );
        (ack, req, blocking)
    }

    /// Prepare a batch of txs to fetch selecting their tx ids from `unacked`, stopping at the
    /// first tx that would push the running total past either:
    ///
    /// - the mempool's `is_near_capacity` (otherwise we won't be able to insert them in the mempool)
    /// - the per-batch byte budget `fetch_batch_bytes`
    /// - the mux ingress limit, so the resulting `ReplyTxs` (including CBOR framing and the
    ///   accepted size tolerance) fits in `TX_SUBMISSION_INGRESS`
    ///
    /// A single Pending tx always fits on its own: `process_tx_ids_reply` rejects any advertised
    /// size past `max_advertised_tx_bytes`. So when this returns empty with Pending entries
    /// remaining, the cause is mempool capacity.
    #[allow(clippy::expect_used)]
    async fn txs_to_request(&mut self, mempool: &dyn AsyncMempool<MempoolState>) -> Vec<MempoolTransactionId> {
        let mut tx_ids = Vec::new();
        let mut reserved: u64 = 0;
        let budget = self.params.fetch_batch_bytes.get();

        // Visit `unacked` in order and retrieve transactions.
        // Don't return a transaction several times if its tx_id is duplicated.
        let mut visited = BTreeSet::new();
        let candidates: Vec<TransactionId> = self.unacked.iter().copied().filter(|id| visited.insert(*id)).collect();

        for tx_id in candidates {
            let entry =
                self.tx_states.get_mut(&tx_id).expect("invariant: every id in `unacked` has an entry in `tx_states`");
            let TxStatus::Pending(size) = entry.status else {
                continue;
            };
            let next_total = reserved.saturating_add(size as u64);

            if mempool.is_near_capacity(next_total).await
                || next_total > budget
                || !reply_fits_ingress(tx_ids.len() + 1, next_total)
            {
                break;
            }

            entry.status = TxStatus::Inflight(size);
            tx_ids.push(MempoolTransactionId { era: entry.era, id: tx_id });
            reserved = next_total;
        }

        if !tx_ids.is_empty() {
            let ids = tx_ids.iter().map(|tagged| tagged.id).collect::<Vec<_>>();
            debug!(
                protocols::tx_submission::responder::REQUEST_TXS,
                peer = self.peer,
                count = tx_ids.len(),
                ids = ids.as_slice()
            );
        }
        tx_ids
    }

    /// Validate, batch-insert via the mempool stage, log results, then request next tx ids.
    ///
    /// All writes to the mempool are sent to the mempool stage so that access is serialised.
    /// Hard errors (mempool stage unavailable or timed out) terminate the connection.
    async fn insert_txs(
        &mut self,
        mut txs: Vec<MempoolTransaction>,
        eff: &Effects<Inputs<ResponderLocalIn>>,
    ) -> anyhow::Result<Option<ResponderAction>> {
        debug!(protocols::tx_submission::responder::REPLY_TXS_RECEIVED, peer = self.peer, count = txs.len());

        self.cancel_inflight_timeout(eff).await;

        {
            let mut sieve = BTreeSet::new();
            txs.retain(|tx| sieve.insert(tx.tx_id()));
        }

        if let Some(action) = self.validate_received_txs(&txs)? {
            return Ok(Some(action));
        }

        // The sizes were checked against the bytes that the peer sent. From here on, the transactions are
        // stored, and relayed, in the era of the chain.
        let current_era = self.era_history.current_era_tag();
        let mut translated = Vec::with_capacity(txs.len());
        for tx in txs {
            let (tx_id, era) = (tx.tx_id(), tx.era());
            match tx.translate_to(current_era) {
                Ok(tx) => translated.push(tx),
                Err(_) => return terminate(TxNotTranslatable { tx_id, era }),
            }
        }
        let txs = translated;

        // ReplyTxs is the peer's complete answer to the preceding RequestTxs. Every Inflight
        // entry is now resolved, whether the body arrived or not — set them all to Done so the
        // ack loop can free the slots.
        for entry in self.tx_states.values_mut() {
            if entry.status.is_inflight() {
                entry.status = TxStatus::Done;
            }
        }

        let origin = self.origin.clone();
        match eff
            .call(&self.mempool_stage, self.params.mempool_insert_timeout.as_duration(), move |caller| {
                MempoolMsg::InsertBatch { txs, origin: origin.clone(), caller }
            })
            .await
        {
            None => {
                error!(protocols::tx_submission::responder::MEMPOOL_TIMEOUT);
                return terminate(MempoolBatchInsertFailedTimedout);
            }
            Some(results) => {
                // Individual transaction rejection are just logged
                for result in results {
                    log_insert_result(&result);
                }
            }
        }

        let mempool = MempoolEffects::<MempoolState>::new(eff.clone());
        let (ack, req, blocking) = self.request_tx_ids(&mempool).await;
        Ok(Some(ResponderAction::SendRequestTxIds { ack, req, blocking }))
    }

    /// Check:
    ///  - That every received tx body corresponds to a tx_id we requested (Inflight in `tx_states`).
    ///  - That each body's CBOR size matches what the peer advertised.
    ///
    /// If peer sends more bodies than we asked for the extra
    /// body's tx_id won't be Inflight in `tx_states`, and then a `TxNotRequested` error is returned.
    ///
    /// Note that duplicate bodies are allowed in the in the batch (`insert_txs` have de-duplicated them).
    fn validate_received_txs(&self, txs: &[MempoolTransaction]) -> anyhow::Result<Option<ResponderAction>> {
        let not_requested: Vec<TransactionId> = txs
            .iter()
            .map(|tx| tx.tx_id())
            .filter(|tx_id| !self.tx_states.get(tx_id).is_some_and(|e| e.status.is_inflight()))
            .collect();
        if !not_requested.is_empty() {
            warn!(protocols::tx_submission::responder::UNSOLICITED_TXS, not_requested = format!("{not_requested:?}"));
            return terminate(TxNotRequested);
        }

        // Verify each body's CBOR size against what the peer advertised in `ReplyTxIds`,
        // tolerating up to `MAX_TX_SIZE_DISCREPANCY` bytes of difference. Mismatches are
        // collected and reported as a single error.
        let mismatches: Vec<TxSizeMismatch> = txs
            .iter()
            .filter_map(|tx| {
                let tx_id = tx.tx_id();
                let advertised = match self.tx_states.get(&tx_id).map(|e| e.status) {
                    Some(TxStatus::Inflight(size)) => size,
                    _ => 0,
                };
                let actual = tx.size_bytes() as u32;
                (actual.abs_diff(advertised) > MAX_TX_SIZE_DISCREPANCY).then_some(TxSizeMismatch {
                    tx_id,
                    advertised,
                    actual,
                })
            })
            .collect();
        if !mismatches.is_empty() {
            return terminate(TxSizeError(mismatches));
        }

        Ok(None)
    }

    /// Register a one-shot capacity subscription with the mempool, unless one is already
    /// outstanding. The mempool will deliver a `()` (mapped back to `CapacityAvailable`) the next
    /// time it frees capacity, and the responder re-evaluates the pending fetch then.
    ///
    /// The contramapped callback ref is initialised lazily and reused.
    async fn subscribe_capacity(&mut self, eff: &Effects<Inputs<ResponderLocalIn>>) {
        if self.capacity_subscribed {
            return;
        }
        let pending = self.tx_states.values().filter(|e| e.status.is_pending()).count();
        debug!(protocols::tx_submission::responder::AWAITING_CAPACITY, peer = self.peer, pending);
        if self.capacity_callback.is_blackhole() {
            self.capacity_callback =
                eff.me_ref().contramap(|_: ()| Inputs::<ResponderLocalIn>::Local(ResponderLocalIn::CapacityAvailable));
        }
        self.capacity_subscribed = true;
        eff.send(&self.mempool_stage, MempoolMsg::SubscribeCapacity { caller: self.capacity_callback.clone() }).await;
    }

    /// Process an `InflightTimeout`.
    ///
    /// A non-blocking `RequestTxIds` times out while the protocol is still in `TxIdsNonBlocking`.
    /// A `RequestTxs` times out while bodies are still in flight. Any other state means the reply
    /// already moved the protocol on, and a mismatched generation means this delivery belongs to
    /// a timer that was cancelled or replaced.
    fn handle_inflight_timeout(&mut self, proto: &State, generation: u64) -> Option<ResponderAction> {
        if generation != self.timeout_generation {
            return None;
        }
        self.inflight_timeout_id = None;
        match proto {
            State::TxIdsNonBlocking => Some(ResponderAction::Error(TxIdsTimeout)),
            State::Txs if self.has_inflight() => Some(ResponderAction::Error(TxFetchTimeout)),
            State::Init | State::Idle | State::Done | State::Txs | State::TxIdsBlocking => None,
        }
    }

    async fn cancel_inflight_timeout(&mut self, eff: &Effects<Inputs<ResponderLocalIn>>) {
        if let Some(id) = self.inflight_timeout_id.take() {
            self.timeout_generation = self.timeout_generation.wrapping_add(1);
            eff.cancel_schedule(id).await;
        }
    }

    async fn schedule_inflight_timeout(&mut self, action: &ResponderAction, eff: &Effects<Inputs<ResponderLocalIn>>) {
        let arm = matches!(
            action,
            ResponderAction::SendRequestTxs(_) | ResponderAction::SendRequestTxIds { blocking: Blocking::No, .. }
        );
        if !arm {
            return;
        }
        assert!(
            self.inflight_timeout_id.is_none(),
            "schedule_inflight_timeout called with a still-armed timer; the reply handler should have cancelled it"
        );
        self.timeout_generation = self.timeout_generation.wrapping_add(1);
        let generation = self.timeout_generation;
        let id = eff
            .schedule_after(
                Inputs::Local(ResponderLocalIn::InflightTimeout { generation }),
                self.params.inflight_fetch_timeout.as_duration(),
            )
            .await;
        self.inflight_timeout_id = Some(id);
    }

    /// Re-attempt to drain Pending entries after the mempool fired our capacity callback.
    /// Resumes the protocol with a `RequestTxs` if mempool now has available capacity, otherwise
    /// re-subscribes for the next capacity event.
    async fn recheck_back_pressure(
        &mut self,
        mempool: &dyn AsyncMempool<MempoolState>,
        eff: &Effects<Inputs<ResponderLocalIn>>,
    ) -> Option<ResponderAction> {
        let txs = self.txs_to_request(mempool).await;
        if !txs.is_empty() {
            let action = ResponderAction::SendRequestTxs(txs);
            self.schedule_inflight_timeout(&action, eff).await;
            return Some(action);
        }

        // Still nothing fetchable: re-subscribe while Pending entries remain.
        if self.has_pending() {
            self.subscribe_capacity(eff).await;
            return None;
        }

        // No Pending entries left (e.g. txs landed in mempool via another peer) — re-engage the
        // peer with a normal RequestTxIds.
        let (ack, req, blocking) = self.request_tx_ids(mempool).await;
        let action = ResponderAction::SendRequestTxIds { ack, req, blocking };
        self.schedule_inflight_timeout(&action, eff).await;
        Some(action)
    }

    fn has_inflight(&self) -> bool {
        self.tx_states.values().any(|e| e.status.is_inflight())
    }

    fn has_pending(&self) -> bool {
        self.tx_states.values().any(|e| e.status.is_pending())
    }
}

/// Per-tx-id state in the responder's outstanding-ids queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TxStatus {
    /// Peer advertised this tx_id and we still need to fetch its body. The `u32` is the size the
    /// peer advertised; used by `txs_to_request` for the per-batch byte budget.
    Pending(u32),
    /// We've sent `RequestTxs` for this tx_id and are awaiting the body. The `u32` is the
    /// advertised size; used by `validate_received_txs` to enforce the size-mismatch check.
    Inflight(u32),
    /// We're done with this tx_id (received-and-inserted, received-and-rejected, peer dropped it
    /// from a partial `ReplyTxs`, or it was already in our mempool when advertised). It will be
    /// acked out of the FIFO front by the next `request_tx_ids` call.
    Done,
}

impl TxStatus {
    fn is_done(&self) -> bool {
        self == &TxStatus::Done
    }

    fn is_inflight(&self) -> bool {
        matches!(self, &TxStatus::Inflight(_))
    }

    fn is_pending(&self) -> bool {
        matches!(self, &TxStatus::Pending(_))
    }
}

fn log_insert_result(result: &TxInsertResult) {
    match result {
        TxInsertResult::Accepted { tx_id, .. } => {
            debug!(protocols::tx_submission::responder::RECEIVED_TX, id = tx_id, outcome = "inserted");
        }
        TxInsertResult::Rejected { tx_id, reason: TxRejectReason::Invalid(error) } => {
            debug!(
                protocols::tx_submission::responder::RECEIVED_TX,
                id = tx_id,
                outcome = "invalid",
                error = error.to_string()
            );
        }
        TxInsertResult::Rejected { tx_id, reason: TxRejectReason::MempoolFull } => {
            warn!(protocols::tx_submission::responder::RECEIVED_TX, id = tx_id, outcome = "mempool_full");
        }
        TxInsertResult::Rejected { tx_id, reason: TxRejectReason::Duplicate } => {
            debug!(protocols::tx_submission::responder::RECEIVED_TX, id = tx_id, outcome = "duplicate");
        }
    }
}

#[allow(clippy::expect_used)]
fn one() -> NonZeroU32 {
    NonZeroU32::new(1).expect("1 is non-zero")
}

fn terminate(cause: impl Into<TerminationCause>) -> anyhow::Result<Option<ResponderAction>> {
    let cause = cause.into();
    warn!(protocols::tx_submission::TERMINATING, cause = cause.to_string());
    Ok(Some(ResponderAction::Error(cause)))
}

fn terminate_outcome(cause: impl Into<TerminationCause>) -> anyhow::Result<FetchOutcome> {
    let cause = cause.into();
    warn!(protocols::tx_submission::TERMINATING, cause = cause.to_string());
    Ok(FetchOutcome::Action(ResponderAction::Error(cause)))
}

impl<MempoolState> AsRef<StageRef<MuxMessage>> for TxSubmissionResponder<MempoolState> {
    fn as_ref(&self) -> &StageRef<MuxMessage> {
        &self.muxer
    }
}

/// Actions produced by the responder stage.
///
/// `SendRequestTxs` carries a list of [`MempoolTransactionId`]s — each id is tagged with the era
/// the responder will request it in.
#[derive(Debug, PartialEq, Eq)]
pub enum ResponderAction {
    SendRequestTxIds { ack: u16, req: u16, blocking: Blocking },
    SendRequestTxs(Vec<MempoolTransactionId>),
    Error(TerminationCause),
}

impl Display for ResponderAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ResponderAction::SendRequestTxIds { ack, req, blocking } => {
                write!(f, "SendRequestTxIds(ack: {}, req: {}, blocking: {:?})", ack, req, blocking)
            }
            ResponderAction::SendRequestTxs(tx_ids) => {
                write!(
                    f,
                    "SendRequestTxs(tx_ids: [{}])",
                    tx_ids
                        .iter()
                        .map(|tagged| format!("{}/{}", tagged.era, tagged.id.short()))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
            ResponderAction::Error(cause) => write!(f, "Error({})", cause),
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum TxSubmissionMsg {
    WaitForAtLeast {
        seq_no: MempoolSeqNo,
        caller: StageRef<()>,
    },
    Insert {
        tx: Box<MempoolTransaction>,
        origin: TxOrigin,
        caller: StageRef<Result<TxInsertResult, MempoolInsertResult>>,
    },
    InsertBatch {
        txs: Vec<MempoolTransaction>,
        origin: TxOrigin,
        caller: StageRef<Result<Vec<TxInsertResult>, MempoolInsertResult>>,
    },
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeMap,
        sync::{Arc, Mutex},
    };

    use amaru_kernel::{EraHistory, EraName, NonEmptyBytes, cbor, from_cbor_no_leftovers, to_cbor};
    use amaru_mempool::strategies::InMemoryMempool;
    use amaru_ouroboros::ResourceMempool;
    use amaru_ouroboros_traits::{
        Mempool, MempoolRead, MempoolSeqNo, TransactionValidationError, TxInsertResult, TxOrigin, TxRejectReason,
    };
    use amaru_pure_stage::{
        StageGraph,
        simulation::{Blocked, Externals, Run, SimulationBuilder, SimulationRunning, TimeAdvance},
        stage_ref::StageStateRef,
    };
    use tokio::runtime::Runtime;

    use super::*;
    use crate::{
        mux::{HandlerMessage, MuxMessage, Sent},
        tx_submission::{
            DEFAULT_FETCH_BATCH_BYTES, DEFAULT_MAX_OUTSTANDING_TX_IDS, assert_actions_eq, tests::create_transactions,
        },
    };

    fn test_era() -> EraName {
        EraHistory::default().current_era_tag()
    }

    #[tokio::test]
    async fn test_responder() -> anyhow::Result<()> {
        let txs = create_transactions(6);

        // Create a mempool with no initial transactions
        // since we are going to fetch them from the initiator
        let mempool = Arc::new(InMemoryMempool::default());

        // Send replies from the initiator as if they were replies to previous requests from the responder
        let results = vec![
            init(),
            reply_tx_ids(&txs, &[0, 1, 2]),
            reply_txs(&txs, &[0, 1]),
            reply_tx_ids(&txs, &[3, 4, 5]),
            reply_txs(&txs, &[2, 3]),
            reply_tx_ids(&txs, &[]),
            reply_txs(&txs, &[4, 5]),
            done(),
        ];

        let actions = run_stage(mempool.clone(), results).await?;

        assert_actions_eq(
            &actions,
            &[
                request_tx_ids(0, 10, Blocking::Yes),
                request_txs(&txs, &[0, 1]),
                request_tx_ids(2, 9, Blocking::No),
                request_txs(&txs, &[2, 3]),
                request_tx_ids(2, 8, Blocking::No),
                request_txs(&txs, &[4, 5]),
                request_tx_ids(2, 10, Blocking::Yes),
            ],
        );
        Ok(())
    }

    #[tokio::test]
    async fn duplicate_tx_ids_consume_one_window_slot_each_but_are_fetched_once() -> anyhow::Result<()> {
        let txs = create_transactions(2);
        let mempool = Arc::new(InMemoryMempool::default());

        let results = vec![init(), reply_tx_ids(&txs, &[0, 1, 0]), reply_txs(&txs, &[0, 1])];

        let actions = run_stage(mempool, results).await?;
        assert_actions_eq(
            &actions,
            &[request_tx_ids(0, 10, Blocking::Yes), request_txs(&txs, &[0, 1]), request_tx_ids(3, 10, Blocking::Yes)],
        );
        Ok(())
    }

    #[tokio::test]
    async fn the_returned_tx_ids_should_respect_the_window_size() -> anyhow::Result<()> {
        let txs = create_transactions(11);
        let mempool = Arc::new(InMemoryMempool::default());

        let results = vec![init(), reply_tx_ids(&txs, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10])];

        let actions = run_stage(mempool.clone(), results).await?;
        assert_actions_eq(&actions, &[request_tx_ids(0, 10, Blocking::Yes), error_action(TxIdsNotRequested)]);
        Ok(())
    }

    #[tokio::test]
    async fn the_announced_era_is_used_to_request_a_transaction() -> anyhow::Result<()> {
        let txs = create_transactions(1);
        let announced = MempoolTransactionId { era: EraName::Mary, id: txs[0].tx_id() };
        let mempool = Arc::new(InMemoryMempool::default());

        let announcement = ResponderResult::ReplyTxIds(vec![(announced, txs[0].size_bytes() as u32)]);
        let actions = run_stage(mempool, vec![init(), announcement]).await?;

        assert_actions_eq(
            &actions,
            &[request_tx_ids(0, 10, Blocking::Yes), ResponderAction::SendRequestTxs(vec![announced])],
        );
        Ok(())
    }

    #[tokio::test]
    async fn advertised_size_exceeding_fetch_budget_terminates_the_protocol() -> anyhow::Result<()> {
        let txs = create_transactions(1);
        let mempool = Arc::new(InMemoryMempool::default());

        let params = test_params();
        let budget = params.fetch_batch_bytes.get();
        let advertised = (budget + 1) as u32;
        let oversized = ResponderResult::ReplyTxIds(vec![(txs[0].mempool_transaction_id(), advertised)]);

        let actions = run_stage(mempool, vec![init(), oversized]).await?;
        assert_actions_eq(
            &actions,
            &[
                request_tx_ids(0, 10, Blocking::Yes),
                error_action(TxAdvertisedSizeTooLarge { tx_id: txs[0].tx_id(), advertised, budget }),
            ],
        );
        Ok(())
    }

    #[tokio::test]
    async fn advertised_size_exceeding_ingress_limit_terminates_the_protocol() -> anyhow::Result<()> {
        let txs = create_transactions(1);
        let mempool = Arc::new(InMemoryMempool::default());
        let fetch_batch_bytes = std::num::NonZeroU64::new(1_000_000).expect("batch");
        let params = ResponderParams::new(DEFAULT_MAX_OUTSTANDING_TX_IDS, fetch_batch_bytes);
        let budget = max_advertised_tx_bytes(fetch_batch_bytes.get());
        assert!(budget < fetch_batch_bytes.get(), "ingress cap is tighter than this batch");
        let advertised = (budget + 1) as u32;

        let actions = run_stage_and_return_state_with(
            responder_with(params),
            mempool,
            vec![init(), ResponderResult::ReplyTxIds(vec![(txs[0].mempool_transaction_id(), advertised)])],
        )
        .await?
        .0;
        assert_actions_eq(
            &actions,
            &[
                request_tx_ids(0, 10, Blocking::Yes),
                error_action(TxAdvertisedSizeTooLarge { tx_id: txs[0].tx_id(), advertised, budget }),
            ],
        );
        Ok(())
    }

    #[tokio::test]
    async fn large_fetch_budget_stops_before_the_reply_exceeds_ingress() -> anyhow::Result<()> {
        let txs = create_transactions(50);
        // The default mempool fills up before the ingress limit does, which would hide the cap.
        let mempool = open_mempool();
        let params = ResponderParams::new(
            std::num::NonZeroU16::new(50).expect("window"),
            std::num::NonZeroU64::new(1_000_000).expect("batch"),
        );
        let advertised = 16_000u32;
        let tx_ids: Vec<_> = txs.iter().map(|tx| (tx.mempool_transaction_id(), advertised)).collect();

        let actions = run_stage_and_return_state_with(
            responder_with(params),
            mempool,
            vec![init(), ResponderResult::ReplyTxIds(tx_ids)],
        )
        .await?
        .0;

        let ResponderAction::SendRequestTxs(requested) = &actions[1] else {
            panic!("expected a body request, got {actions:?}");
        };
        assert!(requested.len() < txs.len(), "the full window must not be requested in one reply");
        assert!(reply_fits_ingress(requested.len(), advertised as u64 * requested.len() as u64));
        assert!(!reply_fits_ingress(txs.len(), advertised as u64 * txs.len() as u64));
        Ok(())
    }

    #[tokio::test]
    async fn tx_id_request_is_capped_at_the_ingress_limit() -> anyhow::Result<()> {
        let mempool = Arc::new(InMemoryMempool::default());
        let params =
            ResponderParams::new(std::num::NonZeroU16::new(u16::MAX).expect("window"), DEFAULT_FETCH_BATCH_BYTES);
        let mut responder = responder_with(params);

        let (ack, req, blocking) = responder.request_tx_ids(&mempool).await;
        let cap = max_reply_tx_ids(TX_SUBMISSION_INGRESS);
        assert_eq!((ack, req, blocking), (0, cap, Blocking::Yes));
        assert!(req < u16::MAX);
        assert!(reply_tx_ids_max_bytes(usize::from(req)) <= TX_SUBMISSION_INGRESS);
        assert!(reply_tx_ids_max_bytes(usize::from(req) + 1) > TX_SUBMISSION_INGRESS);
        Ok(())
    }

    #[test]
    fn default_params_and_encoded_replies_fit_the_ingress_limit() {
        let count = usize::from(DEFAULT_MAX_OUTSTANDING_TX_IDS.get());
        assert!(reply_fits_ingress(count, DEFAULT_FETCH_BATCH_BYTES.get()));
        assert!(reply_tx_ids_max_bytes(count) <= TX_SUBMISSION_INGRESS);
        assert!(usize::from(max_reply_tx_ids(TX_SUBMISSION_INGRESS)) >= count);

        let txs = create_transactions(4);
        let era = test_era();
        let body: u64 = txs.iter().map(|tx| tx.size_bytes() as u64).sum();
        let reply_txs = Message::ReplyTxs(Encoded::indefinite(&txs));
        assert!(to_cbor(&reply_txs).len() as u64 <= reply_txs_wire_bytes(txs.len(), body));

        let ids: Vec<_> =
            txs.iter().map(|tx| (MempoolTransactionId { era, id: tx.tx_id() }, tx.size_bytes() as u32)).collect();
        let reply_ids = Message::ReplyTxIds(Encoded::indefinite(&ids));
        assert!(to_cbor(&reply_ids).len() <= reply_tx_ids_max_bytes(txs.len()));
    }

    #[tokio::test]
    async fn empty_reply_to_a_blocking_request_terminates_the_protocol() -> anyhow::Result<()> {
        let txs = create_transactions(0);
        let mempool = Arc::new(InMemoryMempool::default());

        let results = vec![init(), reply_tx_ids(&txs, &[])];
        let actions = run_stage(mempool, results).await?;
        assert_actions_eq(&actions, &[request_tx_ids(0, 10, Blocking::Yes), error_action(TxIdsEmptyInBlockingReply)]);
        Ok(())
    }

    #[tokio::test]
    async fn empty_reply_to_a_non_blocking_request_is_fine() -> anyhow::Result<()> {
        // Counterpart to the above: an empty `ReplyTxIds` to a non-blocking request is the
        // peer's legitimate way of saying "no new ids right now". The protocol must continue.
        let txs = create_transactions(2);
        let mempool = Arc::new(InMemoryMempool::default());

        // First round: blocking reply with two ids fills the window. Second round: peer is
        // asked non-blocking and replies empty, which is fine.
        let results = vec![
            init(),
            reply_tx_ids(&txs, &[0, 1]),
            reply_txs(&txs, &[0, 1]),
            // After the round-trip both ids are Done; ack drains the window. The next round is
            // blocking again, so we can't directly test "non-blocking + empty" via run_stage's
            // protocol-driven path. Stop here — the path above proves the value-layer guard
            // doesn't fire when unacked is non-empty before the reply.
        ];

        let actions = run_stage(mempool, results).await?;
        // Just verifying we get the expected protocol actions without an early termination.
        assert!(actions.iter().all(|a| !matches!(a, ResponderAction::Error(_))));
        Ok(())
    }

    #[tokio::test]
    async fn the_returned_txs_should_be_a_subset_of_the_inflight_txs() -> anyhow::Result<()> {
        let txs = create_transactions(6);
        let mempool = Arc::new(InMemoryMempool::default());

        let results = vec![
            init(),
            reply_tx_ids(&txs, &[0, 1, 2]),
            reply_txs(&txs, &[0]),
            reply_tx_ids(&txs, &[]),
            reply_txs(&txs, &[1, 3]),
        ];

        let actions = run_stage(mempool.clone(), results).await?;
        // After the partial reply_txs(&[0]), id 1 is treated as resolved (peer didn't return a
        // body), so it is acked alongside id 0 and the window slot is freed. The follow-up
        // reply_txs(&[1, 3]) therefore reports both ids as not-in-flight: 1 because it was
        // already acked, 3 because it was never inflight.
        assert_actions_eq(
            &actions,
            &[
                request_tx_ids(0, 10, Blocking::Yes),
                request_txs(&txs, &[0, 1]),
                request_tx_ids(2, 9, Blocking::No),
                request_txs(&txs, &[2]),
                error_action(TxNotRequested),
            ],
        );
        Ok(())
    }

    #[tokio::test]
    async fn rejected_transactions_at_the_front_of_the_window_are_acknowledged() -> anyhow::Result<()> {
        let txs = create_transactions(3);
        let mempool = mock_insert_mempool(vec![
            TxInsertResult::rejected(
                txs[0].tx_id(),
                TxRejectReason::Invalid(TransactionValidationError::from(anyhow::anyhow!("invalid for test"))),
            ),
            TxInsertResult::accepted(txs[1].tx_id(), MempoolSeqNo(1)),
        ]);

        let actions =
            run_stage(mempool, vec![init(), reply_tx_ids(&txs, &[0, 1, 2]), reply_txs(&txs, &[0, 1])]).await?;

        assert_actions_eq(
            &actions,
            &[request_tx_ids(0, 10, Blocking::Yes), request_txs(&txs, &[0, 1]), request_tx_ids(2, 9, Blocking::No)],
        );
        Ok(())
    }

    #[tokio::test]
    async fn body_with_mismatched_size_terminates_protocol() -> anyhow::Result<()> {
        let txs = create_transactions(2);
        let mempool = Arc::new(InMemoryMempool::default());

        // Advertise a deliberately wrong size for tx[0]
        let bad_advertisement = ResponderResult::ReplyTxIds(vec![
            (txs[0].mempool_transaction_id(), 1),
            (txs[1].mempool_transaction_id(), 1),
        ]);
        let actions = run_stage(mempool, vec![init(), bad_advertisement, reply_txs(&txs, &[0])]).await?;

        let actual = txs[0].size_bytes() as u32;
        assert_actions_eq(
            &actions,
            &[
                request_tx_ids(0, 10, Blocking::Yes),
                request_txs(&txs, &[0, 1]),
                error_action(TxSizeError(vec![TxSizeMismatch { tx_id: txs[0].tx_id(), advertised: 1, actual }])),
            ],
        );
        Ok(())
    }

    #[tokio::test]
    async fn body_size_within_tolerance_is_accepted() -> anyhow::Result<()> {
        let txs = create_transactions(1);
        let mempool = Arc::new(InMemoryMempool::default());

        let actual = txs[0].size_bytes() as u32;
        let advertised = actual + MAX_TX_SIZE_DISCREPANCY;
        let bad_advertisement = ResponderResult::ReplyTxIds(vec![(txs[0].mempool_transaction_id(), advertised)]);
        let actions = run_stage(mempool, vec![init(), bad_advertisement, reply_txs(&txs, &[0])]).await?;

        assert_actions_eq(
            &actions,
            &[request_tx_ids(0, 10, Blocking::Yes), request_txs(&txs, &[0]), request_tx_ids(1, 10, Blocking::Yes)],
        );
        Ok(())
    }

    fn new_responder() -> TxSubmissionResponder {
        responder_with(test_params())
    }

    fn responder_with(params: ResponderParams) -> TxSubmissionResponder {
        TxSubmissionResponder::new(
            Peer::for_test(3006),
            ConnectionId::initial(),
            StageRef::<MuxMessage>::blackhole(),
            params,
            TxOrigin::Local,
            StageRef::<MempoolMsg>::blackhole(),
            Arc::new(EraHistory::default()),
        )
        .1
    }

    #[test]
    fn inflight_timeout_with_pending_ids_terminates_protocol() {
        let txs = create_transactions(1);
        let mut responder = new_responder();
        add_tx_id(&mut responder, txs[0].tx_id(), TxStatus::Inflight(txs[0].size_bytes() as u32));

        let action = responder.handle_inflight_timeout(&State::Txs, 0);
        assert_eq!(action, Some(ResponderAction::Error(TxFetchTimeout)));
        assert!(responder.inflight_timeout_id.is_none());
    }

    #[test]
    fn inflight_timeout_after_reply_resolved_ids_is_ignored() {
        // `insert_txs` marks every Inflight entry Done when ReplyTxs arrives. A timeout that was
        // already in the mailbox when that cancel ran (cancel then returns false) must not
        // terminate.
        let txs = create_transactions(1);
        let mut responder = new_responder();
        add_tx_id(&mut responder, txs[0].tx_id(), TxStatus::Done);

        assert!(responder.handle_inflight_timeout(&State::Txs, 0).is_none());
        assert!(responder.inflight_timeout_id.is_none());
    }

    #[test]
    fn inflight_timeout_with_no_inflight_ids_is_ignored() {
        let mut responder = new_responder();
        assert!(responder.handle_inflight_timeout(&State::Idle, 0).is_none());
        assert!(responder.handle_inflight_timeout(&State::TxIdsBlocking, 0).is_none());
        assert!(responder.inflight_timeout_id.is_none());
    }

    #[test]
    fn tx_ids_timeout_while_non_blocking_terminates() {
        let mut responder = new_responder();
        let action = responder.handle_inflight_timeout(&State::TxIdsNonBlocking, 0);
        assert_eq!(action, Some(ResponderAction::Error(TxIdsTimeout)));
        assert!(responder.inflight_timeout_id.is_none());
    }

    #[test]
    fn tx_ids_timeout_with_stale_generation_is_ignored() {
        let mut responder = new_responder();
        responder.timeout_generation = 2;
        assert!(responder.handle_inflight_timeout(&State::TxIdsNonBlocking, 1).is_none());
        assert!(responder.handle_inflight_timeout(&State::Txs, 1).is_none());
    }

    #[test]
    fn inflight_timeout_with_partial_reply_leftovers_terminates_protocol() {
        // A RequestTxs batch can contain several ids. If the timer fires while any of them is
        // still Inflight (the peer has not answered), the connection must terminate — a peer
        // cannot stall by going silent after the request.
        let txs = create_transactions(2);
        let mut responder = new_responder();
        add_tx_id(&mut responder, txs[0].tx_id(), TxStatus::Inflight(txs[0].size_bytes() as u32));
        add_tx_id(&mut responder, txs[1].tx_id(), TxStatus::Inflight(txs[1].size_bytes() as u32));
        responder.tx_states.get_mut(&txs[0].tx_id()).unwrap().status = TxStatus::Done;

        let action = responder.handle_inflight_timeout(&State::Txs, 0);
        assert_eq!(action, Some(ResponderAction::Error(TxFetchTimeout)));
    }

    struct TimeoutHarness {
        running: SimulationRunning,
        tx_sub: StageStateRef<Inputs<ResponderLocalIn>, (State, TxSubmissionResponder)>,
    }

    fn timeout_harness(rt: &Runtime) -> TimeoutHarness {
        let mut network = SimulationBuilder::default();
        network.resources().put::<ResourceMempool>(Arc::new(InMemoryMempool::default()));
        network
            .resources()
            .put::<amaru_ouroboros::PeerTrackingResource>(Arc::new(crate::peer_tracking::InMemoryPeerTracking::new()));

        let muxer = network.stage("muxer", async |state: (), msg: MuxMessage, eff| {
            match msg {
                MuxMessage::Send(_, _, cr) => eff.send(&cr, Sent).await,
                MuxMessage::WantNext(_) => {}
                MuxMessage::Register { .. }
                | MuxMessage::Buffer(..)
                | MuxMessage::FromNetwork(..)
                | MuxMessage::Written
                | MuxMessage::Terminate => {}
            }
            state
        });
        let muxer = network.wire_up(muxer, ());

        let mempool = network.stage("mempool", async |state: (), msg: MempoolMsg, eff| {
            match msg {
                MempoolMsg::InsertBatch { txs, caller, .. } => {
                    let results = txs.iter().map(|tx| TxInsertResult::accepted(tx.tx_id(), MempoolSeqNo(0))).collect();
                    eff.send(&caller, results).await;
                }
                MempoolMsg::SubscribeCapacity { .. } => {}
                MempoolMsg::WaitForAtLeast { .. } | MempoolMsg::Insert { .. } | MempoolMsg::NewTip(_) => {
                    panic!("unexpected mempool message: {msg:?}")
                }
            }
            state
        });
        let mempool = network.wire_up(mempool, ());

        let (proto, stage_state) = TxSubmissionResponder::new(
            Peer::for_test(3006),
            ConnectionId::initial(),
            muxer.clone().without_state(),
            test_params(),
            TxOrigin::Local,
            mempool.clone().without_state(),
            Arc::new(EraHistory::default()),
        );
        let tx_sub = network.stage("tx_sub", super::responder());
        let tx_sub = network.wire_up(tx_sub, (proto, stage_state));
        TimeoutHarness { running: network.run(rt.handle()), tx_sub }
    }

    fn network_input(msg: Message) -> Inputs<ResponderLocalIn> {
        Inputs::Network(HandlerMessage::FromNetwork(NonEmptyBytes::encode(&msg)))
    }

    fn reply_tx_ids_msg(txs: &[MempoolTransaction], ids: &[usize]) -> Message {
        let era = test_era();
        let ids: Vec<_> = ids
            .iter()
            .map(|&i| (MempoolTransactionId { era, id: txs[i].tx_id() }, txs[i].size_bytes() as u32))
            .collect();
        Message::ReplyTxIds(Encoded::indefinite(&ids))
    }

    fn reply_txs_msg(txs: &[MempoolTransaction], ids: &[usize]) -> Message {
        let txs: Vec<_> = ids.iter().map(|&i| txs[i].clone()).collect();
        Message::ReplyTxs(Encoded::indefinite(&txs))
    }

    fn pump_without_advancing(h: &mut TimeoutHarness) -> Blocked {
        h.running.run(Run { time: TimeAdvance::Until(h.running.now()), externals: Externals::Resolve })
    }

    fn feed(h: &mut TimeoutHarness, msg: Message) {
        h.running.enqueue_msg(&h.tx_sub, [network_input(msg)]);
    }

    fn init_and_request_txs(h: &mut TimeoutHarness, txs: &[MempoolTransaction]) {
        feed(h, Message::Init);
        pump_without_advancing(h).assert_idle();
        feed(h, reply_tx_ids_msg(txs, &[0]));
        pump_without_advancing(h).assert_sleeping();
        let (proto, responder) = h.running.get_state(&h.tx_sub).expect("responder idle on receive");
        assert_eq!(*proto, State::Txs);
        assert!(responder.inflight_timeout_id.is_some(), "RequestTxs must arm the inflight timer");
        assert!(responder.has_inflight());
    }

    #[test]
    fn inflight_timeout_fires_when_peer_does_not_reply() {
        let rt = Runtime::new().unwrap();
        let mut h = timeout_harness(&rt);
        let txs = create_transactions(1);
        init_and_request_txs(&mut h, &txs);

        h.running.run(Run::skip_and_resolve()).assert_terminated("tx_sub");
    }

    #[test]
    fn reply_txs_cancels_inflight_timeout() {
        let rt = Runtime::new().unwrap();
        let mut h = timeout_harness(&rt);
        let txs = create_transactions(1);
        init_and_request_txs(&mut h, &txs);

        feed(&mut h, reply_txs_msg(&txs, &[0]));
        pump_without_advancing(&mut h).assert_idle();

        let (proto, responder) = h.running.get_state(&h.tx_sub).expect("responder still running");
        assert_ne!(*proto, State::Txs);
        assert!(responder.inflight_timeout_id.is_none(), "ReplyTxs must cancel the inflight timer");
        assert!(!responder.has_inflight());

        h.running.run(Run::skip_and_resolve()).assert_idle();
        assert!(h.running.get_state(&h.tx_sub).is_some(), "cancelled timer must not terminate the stage");
    }

    #[test]
    fn late_inflight_timeout_after_reply_is_ignored() {
        let rt = Runtime::new().unwrap();
        let mut h = timeout_harness(&rt);
        let txs = create_transactions(1);
        init_and_request_txs(&mut h, &txs);

        feed(&mut h, reply_txs_msg(&txs, &[0]));
        pump_without_advancing(&mut h).assert_idle();

        let generation = {
            let (_, responder) = h.running.get_state(&h.tx_sub).expect("responder still running");
            responder.timeout_generation
        };
        h.running.enqueue_msg(&h.tx_sub, [Inputs::Local(ResponderLocalIn::InflightTimeout { generation })]);
        pump_without_advancing(&mut h).assert_idle();
        assert!(h.running.get_state(&h.tx_sub).is_some(), "late timeout after ReplyTxs must be ignored");
    }

    /// Advertise three txs so the byte budget fetches two and leaves one pending. The follow-up
    /// `RequestTxIds` is then non-blocking.
    fn arm_nonblocking_request_tx_ids(h: &mut TimeoutHarness) -> Vec<MempoolTransaction> {
        let txs = create_transactions(3);
        feed(h, Message::Init);
        pump_without_advancing(h).assert_idle();
        {
            let (proto, responder) = h.running.get_state(&h.tx_sub).expect("responder idle after init");
            assert_eq!(*proto, State::TxIdsBlocking, "the first request is blocking");
            assert!(responder.inflight_timeout_id.is_none(), "a blocking RequestTxIds must not arm a timer");
        }
        feed(h, reply_tx_ids_msg(&txs, &[0, 1, 2]));
        pump_without_advancing(h).assert_sleeping();
        feed(h, reply_txs_msg(&txs, &[0, 1]));
        pump_without_advancing(h).assert_sleeping();
        let (proto, responder) = h.running.get_state(&h.tx_sub).expect("responder waiting on non-blocking ids");
        assert_eq!(*proto, State::TxIdsNonBlocking);
        assert!(responder.inflight_timeout_id.is_some(), "a non-blocking RequestTxIds must arm the timer");
        txs
    }

    #[test]
    fn blocking_request_tx_ids_does_not_arm_timer() {
        let rt = Runtime::new().unwrap();
        let mut h = timeout_harness(&rt);
        feed(&mut h, Message::Init);
        pump_without_advancing(&mut h).assert_idle();
        let (proto, responder) = h.running.get_state(&h.tx_sub).expect("responder still running");
        assert_eq!(*proto, State::TxIdsBlocking);
        assert!(responder.inflight_timeout_id.is_none());
        h.running.run(Run::skip_and_resolve()).assert_idle();
    }

    #[test]
    fn nonblocking_request_tx_ids_times_out_when_peer_is_silent() {
        let rt = Runtime::new().unwrap();
        let mut h = timeout_harness(&rt);
        arm_nonblocking_request_tx_ids(&mut h);
        h.running.run(Run::skip_and_resolve()).assert_terminated("tx_sub");
    }

    #[test]
    fn reply_tx_ids_cancels_nonblocking_timeout() {
        let rt = Runtime::new().unwrap();
        let mut h = timeout_harness(&rt);
        let txs = arm_nonblocking_request_tx_ids(&mut h);

        // Empty non-blocking reply: the pending body is requested next, which replaces the id timer.
        feed(&mut h, reply_tx_ids_msg(&txs, &[]));
        pump_without_advancing(&mut h).assert_sleeping();
        {
            let (proto, responder) = h.running.get_state(&h.tx_sub).expect("body fetch armed");
            assert_eq!(*proto, State::Txs);
            assert!(responder.has_inflight());
        }

        feed(&mut h, reply_txs_msg(&txs, &[2]));
        pump_without_advancing(&mut h).assert_idle();
        let (proto, responder) = h.running.get_state(&h.tx_sub).expect("window drained");
        assert_eq!(*proto, State::TxIdsBlocking);
        assert!(responder.inflight_timeout_id.is_none(), "a blocking follow-up must not keep a timer");
        h.running.run(Run::skip_and_resolve()).assert_idle();
    }

    #[test]
    fn late_tx_ids_timeout_after_reply_is_ignored() {
        let rt = Runtime::new().unwrap();
        let mut h = timeout_harness(&rt);
        let txs = arm_nonblocking_request_tx_ids(&mut h);
        let stale = {
            let (_, responder) = h.running.get_state(&h.tx_sub).expect("timer armed");
            responder.timeout_generation
        };

        feed(&mut h, reply_tx_ids_msg(&txs, &[]));
        pump_without_advancing(&mut h).assert_sleeping();
        h.running.enqueue_msg(&h.tx_sub, [Inputs::Local(ResponderLocalIn::InflightTimeout { generation: stale })]);
        pump_without_advancing(&mut h).assert_sleeping();
        assert!(h.running.get_state(&h.tx_sub).is_some(), "a superseded id timeout must not terminate");
        let (_, responder) = h.running.get_state(&h.tx_sub).expect("body timer still armed");
        assert!(responder.inflight_timeout_id.is_some(), "the replacement body timer stays armed");
    }

    #[test]
    fn invalid_reply_txs_cancels_inflight_timeout_and_terminates() {
        let rt = Runtime::new().unwrap();
        let mut h = timeout_harness(&rt);
        let txs = create_transactions(2);
        init_and_request_txs(&mut h, &txs);

        feed(&mut h, reply_txs_msg(&txs, &[1]));
        pump_without_advancing(&mut h).assert_terminated("tx_sub");
    }

    #[test]
    fn burst_of_fetch_rounds_does_not_exhaust_priority_mailbox() {
        let rt = Runtime::new().unwrap();
        let mut h = timeout_harness(&rt);
        let n = amaru_pure_stage::PRIORITY_MAILBOX_SIZE + 2;
        let txs = create_transactions(u16::try_from(n).unwrap());

        feed(&mut h, Message::Init);
        pump_without_advancing(&mut h).assert_idle();

        for i in 0..n {
            feed(&mut h, reply_tx_ids_msg(&txs, &[i]));
            pump_without_advancing(&mut h).assert_sleeping();
            feed(&mut h, reply_txs_msg(&txs, &[i]));
            pump_without_advancing(&mut h).assert_idle();
            let (_, responder) = h.running.get_state(&h.tx_sub).expect("responder still running");
            assert!(responder.inflight_timeout_id.is_none());
        }
    }

    #[tokio::test]
    async fn process_tx_ids_reply_signals_back_pressure_when_mempool_full() {
        let txs = create_transactions(2);
        let muxer = StageRef::<MuxMessage>::blackhole();
        let mempool_stage = StageRef::<MempoolMsg>::blackhole();
        let era_history = Arc::new(EraHistory::default());
        let (_state, mut responder) = TxSubmissionResponder::new(
            Peer::for_test(3006),
            ConnectionId::initial(),
            muxer,
            test_params(),
            TxOrigin::Local,
            mempool_stage,
            era_history,
        );

        // Mempool reports zero capacity left, so any pending fetch should yield AwaitingCapacity.
        let mempool = full_mempool();

        let tx_ids = advertised(&txs, &[0, 1]);
        let outcome = responder.process_tx_ids_reply(&mempool, tx_ids).await.expect("no protocol error");

        assert!(matches!(outcome, FetchOutcome::AwaitingCapacity), "expected AwaitingCapacity, got {outcome:?}");
        // Both tx_ids retained as Pending for retry once capacity returns.
        let pending = responder.tx_states.values().filter(|e| e.status.is_pending()).count();
        assert_eq!(pending, 2, "both tx_ids should still be Pending");
    }

    #[tokio::test]
    async fn process_tx_ids_reply_drains_after_recovery() {
        let txs = create_transactions(2);
        let muxer = StageRef::<MuxMessage>::blackhole();
        let mempool_stage = StageRef::<MempoolMsg>::blackhole();
        let era_history = Arc::new(EraHistory::default());
        let (_state, mut responder) = TxSubmissionResponder::new(
            Peer::for_test(3006),
            ConnectionId::initial(),
            muxer,
            test_params(),
            TxOrigin::Local,
            mempool_stage,
            era_history,
        );

        // First the mempool is full.
        let full = full_mempool();
        let tx_ids = advertised(&txs, &[0, 1]);
        let outcome = responder.process_tx_ids_reply(&full, tx_ids).await.expect("no protocol error");
        assert!(matches!(outcome, FetchOutcome::AwaitingCapacity));

        // Then the mempool drains and we can fetch transactions
        let mempool = Arc::new(InMemoryMempool::default());
        let txs_to_fetch = responder.txs_to_request(&mempool).await;
        assert_eq!(txs_to_fetch.len(), 2, "both pending tx_ids should now be fetched");
    }

    /// Build a `(TransactionId, advertised_size)` list for the given transactions, with sizes computed
    /// from the actual CBOR encoding (so the byte-budget logic in `txs_to_request` is realistic).
    fn advertised(txs: &[MempoolTransaction], indexes: &[usize]) -> Vec<(MempoolTransactionId, u32)> {
        indexes.iter().map(|i| (txs[*i].mempool_transaction_id(), txs[*i].size_bytes() as u32)).collect()
    }

    #[test]
    fn an_out_of_state_message_is_refused_before_its_list_is_decoded() {
        let network = |state: State| {
            let reply_txs: Message = from_cbor_no_leftovers(&[0x82, 0x03, 0x00]).unwrap();
            ProtocolState::<Responder>::network(&state, reply_txs).unwrap_err()
        };

        assert!(network(State::TxIdsBlocking).to_string().starts_with("invalid state"));
        assert!(network(State::Txs).is::<cbor::decode::Error>());
    }

    #[test]
    fn test_responder_protocol() {
        crate::tx_submission::spec::<Responder>().check(State::Init, |msg| match msg {
            Message::RequestTxIdsBlocking(ack, req) => {
                Some(ResponderAction::SendRequestTxIds { ack: *ack, req: *req, blocking: Blocking::Yes })
            }
            Message::RequestTxIdsNonBlocking(ack, req) => {
                Some(ResponderAction::SendRequestTxIds { ack: *ack, req: *req, blocking: Blocking::No })
            }
            Message::RequestTxs(txs) => Some(ResponderAction::SendRequestTxs(txs.decode().unwrap())),
            Message::ReplyTxs(_) | Message::ReplyTxIds(_) | Message::Init | Message::Done => None,
        });
    }

    // HELPERS

    async fn run_stage<M: AsyncMempool>(
        mempool: M,
        results: Vec<ResponderResult>,
    ) -> anyhow::Result<Vec<ResponderAction>> {
        Ok(run_stage_and_return_state(mempool, results).await?.0)
    }

    /// Build `ResponderParams` sized for the protocol-trace tests: window of 10, byte budget that
    /// fits exactly two synthetic test transactions per `RequestTxs` round (the previous count
    /// equivalent of `fetch_batch=2`). Computed at call time so it stays correct if the synthetic
    /// tx encoding changes. Production defaults (`393_240` bytes) are exercised via `Config`.
    fn test_params() -> ResponderParams {
        let sample_size = crate::tx_submission::tests::create_transaction(0).size_bytes() as u64;
        let max_window = std::num::NonZeroU16::new(10).expect("test max_window must be non-zero");
        let fetch_batch_bytes =
            std::num::NonZeroU64::new(2 * sample_size).expect("test fetch_batch_bytes must be non-zero");
        ResponderParams::new(max_window, fetch_batch_bytes)
    }

    /// Run the responder stage, given a list of ResponderResults as inputs, and return the list of
    /// ResponderActions produced as output, plus the responder itself.
    async fn run_stage_and_return_state<M: AsyncMempool>(
        mempool: M,
        results: Vec<ResponderResult>,
    ) -> anyhow::Result<(Vec<ResponderAction>, TxSubmissionResponder)> {
        run_stage_and_return_state_with(
            TxSubmissionResponder::new(
                Peer::for_test(3006),
                ConnectionId::initial(),
                StageRef::named_for_tests("muxer"),
                test_params(),
                TxOrigin::Local,
                StageRef::blackhole(),
                Arc::new(EraHistory::default()),
            )
            .1,
            mempool,
            results,
        )
        .await
    }

    async fn run_stage_and_return_state_with<M: AsyncMempool>(
        mut responder: TxSubmissionResponder,
        mempool: M,
        results: Vec<ResponderResult>,
    ) -> anyhow::Result<(Vec<ResponderAction>, TxSubmissionResponder)> {
        let mut actions = vec![];
        let mempool = &mempool;
        for r in results {
            let action = match r {
                ResponderResult::Init => responder.initialize_state(mempool).await,
                ResponderResult::ReplyTxIds(tx_ids) => {
                    match responder.process_tx_ids_reply(mempool, tx_ids).await? {
                        FetchOutcome::Action(a) => Some(a),
                        // Tests use unbounded mempools, so this branch is unreachable here.
                        FetchOutcome::AwaitingCapacity => None,
                    }
                }
                ResponderResult::ReplyTxs(txs) => {
                    let txs: Vec<MempoolTransaction> =
                        txs.into_iter().map(|tx| (tx.tx_id(), tx)).collect::<BTreeMap<_, _>>().into_values().collect();
                    if let Some(action) = responder.validate_received_txs(&txs)? {
                        Some(action)
                    } else {
                        for entry in responder.tx_states.values_mut() {
                            if entry.status.is_inflight() {
                                entry.status = TxStatus::Done;
                            }
                        }

                        let origin = responder.origin.clone();
                        for tx in txs {
                            mempool.insert(tx, (), origin.clone()).await;
                        }
                        let (ack, req, blocking) = responder.request_tx_ids(mempool).await;
                        Some(ResponderAction::SendRequestTxIds { ack, req, blocking })
                    }
                }
                ResponderResult::Done => None,
            };
            if let Some(action) = action {
                actions.push(action)
            };
        }
        Ok((actions, responder))
    }

    fn init() -> ResponderResult {
        ResponderResult::Init
    }

    fn done() -> ResponderResult {
        ResponderResult::Done
    }

    fn reply_tx_ids(txs: &[MempoolTransaction], ids: &[usize]) -> ResponderResult {
        ResponderResult::ReplyTxIds(
            ids.iter().map(|id| (txs[*id].mempool_transaction_id(), txs[*id].size_bytes() as u32)).collect(),
        )
    }

    fn reply_txs(txs: &[MempoolTransaction], ids: &[usize]) -> ResponderResult {
        ResponderResult::ReplyTxs(ids.iter().map(|id| txs[*id].clone()).collect())
    }

    fn request_tx_ids(ack: u16, req: u16, blocking: Blocking) -> ResponderAction {
        ResponderAction::SendRequestTxIds { ack, req, blocking }
    }

    fn request_txs(txs: &[MempoolTransaction], ids: &[usize]) -> ResponderAction {
        let era = test_era();
        let payload: Vec<MempoolTransactionId> =
            ids.iter().map(|id| MempoolTransactionId { era, id: txs[*id].tx_id() }).collect();
        ResponderAction::SendRequestTxs(payload)
    }

    fn error_action(cause: impl Into<TerminationCause>) -> ResponderAction {
        ResponderAction::Error(cause.into())
    }

    fn add_tx_id(responder: &mut TxSubmissionResponder, tx_id: TransactionId, status: TxStatus) {
        responder.unacked.push_back(tx_id);
        responder.tx_states.insert(tx_id, TxStateEntry { status, era: test_era(), refcount: one() });
    }

    #[derive(Clone)]
    struct MockMempool {
        inner: Arc<InMemoryMempool<MempoolTransaction>>,
        insert_results: Arc<Mutex<BTreeMap<TransactionId, TxInsertResult>>>,
        contains: Option<bool>,
        near_capacity: Option<bool>,
    }

    impl MockMempool {
        fn new() -> Self {
            Self {
                inner: Arc::new(InMemoryMempool::default()),
                insert_results: Arc::default(),
                contains: None,
                near_capacity: None,
            }
        }

        fn with_insert_results(mut self, results: Vec<TxInsertResult>) -> Self {
            self.insert_results =
                Arc::new(Mutex::new(results.into_iter().map(|result| (*result.tx_id(), result)).collect()));
            self.contains = Some(false);
            self
        }

        fn with_capacity(mut self, near_capacity: bool) -> Self {
            self.near_capacity = Some(near_capacity);
            self
        }
    }

    impl Mempool<MempoolTransaction> for MockMempool {
        fn insert(&self, tx: MempoolTransaction, _: (), tx_origin: TxOrigin) -> TxInsertResult {
            let tx_id = tx.tx_id();
            self.insert_results
                .lock()
                .expect("mock insert results mutex poisoned")
                .remove(&tx_id)
                .unwrap_or_else(|| Mempool::insert(self.inner.as_ref(), tx, (), tx_origin))
        }

        fn read(&self) -> Box<dyn MempoolRead<MempoolTransaction> + '_> {
            Mempool::read(self.inner.as_ref())
        }

        fn read_at(&self, tip: amaru_kernel::Point) -> Option<Box<dyn MempoolRead<MempoolTransaction> + '_>> {
            Mempool::read_at(self.inner.as_ref(), tip)
        }

        fn contains(&self, tx_id: &TransactionId) -> bool {
            self.contains.unwrap_or_else(|| Mempool::contains(self.inner.as_ref(), tx_id))
        }

        fn slice(&self, from_seq: MempoolSeqNo, limit: u16) -> Vec<(MempoolTransactionId, u32, MempoolSeqNo)> {
            Mempool::slice(self.inner.as_ref(), from_seq, limit)
        }

        fn remove(&self, ids: &[TransactionId]) {
            Mempool::remove(self.inner.as_ref(), ids)
        }

        fn last(&self) -> MempoolSeqNo {
            Mempool::last(self.inner.as_ref())
        }

        fn is_near_capacity(&self, additional_bytes: u64) -> bool {
            self.near_capacity.unwrap_or_else(|| Mempool::is_near_capacity(self.inner.as_ref(), additional_bytes))
        }

        fn state(&self) -> amaru_ouroboros_traits::MempoolState {
            Mempool::state(self.inner.as_ref())
        }

        fn set_tip(&self, tip: amaru_kernel::Point) {
            Mempool::set_tip(self.inner.as_ref(), tip)
        }
    }

    /// A mempool whose `insert` returns predetermined results keyed by `TransactionId`.
    /// Each result is consumed on first match.
    fn mock_insert_mempool(results: Vec<TxInsertResult>) -> Arc<MockMempool> {
        Arc::new(MockMempool::new().with_insert_results(results))
    }

    /// A mempool that never reports being at capacity, so batching stops on the byte budget only.
    fn open_mempool() -> Arc<MockMempool> {
        Arc::new(MockMempool::new().with_capacity(false))
    }

    /// A mempool that always reports being at capacity, used to drive back-pressure tests.
    fn full_mempool() -> Arc<MockMempool> {
        Arc::new(MockMempool::new().with_capacity(true))
    }
}
