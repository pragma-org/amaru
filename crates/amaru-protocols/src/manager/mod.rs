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
    collections::{BTreeMap, BTreeSet},
    net::SocketAddr,
    num::NonZeroU8,
    sync::Arc,
    time::Duration,
};

use amaru_kernel::{EraHistory, NetworkMagic, Peer, Point};
use amaru_metrics::protocol::ConnectionManagerMetrics;
use amaru_observability::{CarriedHeader, Instrument, TraceContext, debug, debug_span, error, info};
use amaru_ouroboros::{CloseReason, ConnectionDirection, ConnectionId, ConnectionRecord, MempoolMsg, RemoteInitiators};
use amaru_pure_stage::{DeserializerGuards, Effects, Instant, StageRef, register_data_deserializer};

use crate::{
    accept::{self, PullAccept},
    blockfetch::Blocks,
    chainsync::ChainSyncInitiatorMsg,
    connection::{self, ConnectionMessage, MiniProtocolUse},
    mempool_effects::SerializableMempoolState,
    metrics_effects::{Metrics, MetricsOps},
    network_effects::{ConnectError, Network, NetworkOps},
    peer_sharing::{SHARE_REQUEST_AMOUNT, SHARE_REQUEST_INITIAL_DELAY, SHARE_REQUEST_INTERVAL},
    peer_tracking::observed_at,
    peer_tracking_effects::PeerTrack,
    protocol::Role,
    protocol_messages::{version_data::PeerSharing, version_number::VersionNumber},
    tx_submission::ResponderParams,
};

pub mod connector;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ManagerMessage {
    /// Start one outbound connection attempt to the given peer.
    ///
    /// A failed attempt is written to the peer-tracking resource and is not retried.
    /// After a successful session dies, peer selection issues a new `AddPeer`; the manager does not redial.
    AddPeer(Peer),
    /// Remove a peer and terminate all of its connections.
    RemovePeer(Peer),
    /// Terminate the given connection only.
    Disconnect(Peer, ConnectionId),
    /// Start listening for incoming connections on the given socket address.
    Listen(SocketAddr),
    /// Fetch blocks on the given chain fragment.
    ///
    /// When `peers` is `Some`, only those peers' initiating connections are asked.
    /// When `None`, every initiating connection is asked (cold-start / empty-selection fallback).
    FetchBlocks { from: Point, through: Point, cr: StageRef<Blocks>, id: u64, peers: Option<Vec<Peer>> },
    /// Advertise this new tip to all downstream peers.
    NewTip(Point, TraceContext<CarriedHeader>),
    /// INTERNAL message sent by the connector stage after a connection attempt completes.
    ///
    /// `attempt` is the dial [`AddPeer`](ManagerMessage::AddPeer) accepted. A connect error has
    /// no [`ConnectionId`]; the attempt number is what ties it to that dial. Two attempts to the
    /// same peer can finish out of order.
    ConnectionResult { peer: Peer, attempt: u64, result: Result<ConnectionId, ConnectError> },
    /// INTERNAL message sent from the connection stage only!
    ///
    /// Must contain the connection ID so that we can then close the actual socket;
    /// the `peers` entry could already have been removed by RemovePeer.
    // TODO move to separate message type
    ConnectionDied(Peer, ConnectionId, Role),
    /// INTERNAL message sent by the accept stage after accepting a new connection.
    Accepted(Peer, ConnectionId),
    /// INTERNAL Sent by the connection stage after a successful handshake.
    /// The manager records the bearer, including full-duplex status, on the performance resource.
    HandshakeComplete {
        peer: Peer,
        stage: StageRef<ConnectionMessage>,
        conn_id: ConnectionId,
        role: Role,
        full_duplex: bool,
        advertisable: bool,
        n2n_version: VersionNumber,
        initiator_only_diffusion_mode: bool,
        peer_sharing: PeerSharing,
        /// Completed after the admission decision. The connection terminates on [`HandshakeAdmission::Refused`].
        caller: StageRef<HandshakeAdmission>,
    },
    /// Ask a live connection to converge toward this local use.
    SetLocalUse { peer: Peer, conn_id: ConnectionId, local_use: MiniProtocolUse },
    /// A configured peer's hostname resolved. Later inbounds from this socket stay durable.
    RememberStatic(Peer),
    /// A configured hostname resolved to a different socket. This address is no longer static.
    ForgetStatic(Peer),
    /// INTERNAL. The coalesced transient-inbound timer fired.
    TransientWake,
}

impl ManagerMessage {
    fn message_type(&self) -> &'static str {
        match self {
            ManagerMessage::AddPeer(_) => "AddPeer",
            ManagerMessage::RemovePeer(_) => "RemovePeer",
            ManagerMessage::Disconnect(..) => "Disconnect",
            ManagerMessage::Listen(_) => "Listen",
            ManagerMessage::FetchBlocks { .. } => "FetchBlocks",
            ManagerMessage::NewTip(_, _) => "NewTip",
            ManagerMessage::ConnectionResult { .. } => "ConnectionResult",
            ManagerMessage::ConnectionDied(..) => "ConnectionDied",
            ManagerMessage::Accepted(..) => "Accepted",
            ManagerMessage::HandshakeComplete { .. } => "HandshakeComplete",
            ManagerMessage::SetLocalUse { .. } => "SetLocalUse",
            ManagerMessage::RememberStatic(_) => "RememberStatic",
            ManagerMessage::ForgetStatic(_) => "ForgetStatic",
            ManagerMessage::TransientWake => "TransientWake",
        }
    }

    pub fn new_tip(tip: Point) -> Self {
        ManagerMessage::NewTip(tip, TraceContext::detached())
    }
}

/// The manager stage is responsible for managing the connections to the peers.
///
/// Inbound connections are opened by the peer. The remote socket address is the [`Peer`].
/// One listener cannot have two live sockets from that address, so a new inbound replaces
/// the bearer still recorded for it.
///
/// Outbound connections are controlled and to a given peer only one may be initiated at
/// a time. The [`Peer`] we connect to may also show up as inbound, therefore we need to
/// keep these separate.
///
/// ## Design
///
/// All connections are held in `Manager::connections` indexed by [`ConnectionId`].
/// For each peer we keep track of the outbound state (which is `None` in case no
/// outbound connection has been requested) and up to one inbound connection.
/// A new inbound from the same remote address closes that connection id. A later handshake
/// or death for the old id is ignored.
///
/// `max_inbound` is a soft limit: that many bearers are kept. At least one more, and up to
/// 30% more, complete the handshake as initiator-only responders and are disconnected after
/// 1s. A connection past that hard limit is refused before a connection stage starts, so a
/// peer cannot fill unbounded buffers. Nothing is written. When a connection dies, there are
/// no retries.
///
/// An outbound connection is initiated by sending `ManagerMessage::AddPeer`. The manager makes
/// one attempt. If it fails, the failure is written to the peer-tracking resource and the manager
/// does not retry. After a successful connection and handshake, the bearer is written the same way.
/// When the connection dies, the close is written and the manager does **not** redial. Peer
/// selection decides whether to `AddPeer` again.
///
/// A message that names a [`ConnectionId`] is applied only while that id is still outstanding:
/// the handshake has not finished, or the bearer is live. A handshake, death, disconnect, or
/// local-use message for any other id is ignored. It does not record a connect failure, a close,
/// or a new bearer.
///
/// The socket is closed when this manager asks the connection stage to stop, and again when that
/// stage has terminated. The second close may find the socket already gone; that error is logged
/// at debug. A connect error carries no connection id. It counts only for the `AddPeer` attempt
/// that is still outstanding. A success for an attempt that was dropped closes that socket and
/// does not start a connection stage.
///
/// A second outbound handshake for a peer that already has an outbound bearer does not write
/// another bearer. When that extra bearer later dies, including after the outbound slot has
/// moved on, the manager does not record a connect failure. The remaining bearer stays.
///
/// Each lifecycle fact is one worker operation: handshake (`record_connection_established`),
/// a close, and a failed outbound attempt. Outbound local use at handshake is
/// [`MiniProtocolUse::Diffusion`] and inbound is [`MiniProtocolUse::None`]. The connection records a later
/// applied use on the peer resource. Fetch reads which bearers may initiate from there.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Manager<MempoolState = ()> {
    peers: BTreeMap<Peer, PeerState>,
    connections: BTreeMap<ConnectionId, Connection>,
    /// Sockets whose connection stage is running and whose handshake has not finished.
    pending: BTreeMap<ConnectionId, PendingConn>,
    /// Next [`OutboundState::Scheduled`] attempt. Starts at 1.
    next_attempt: u64,
    connector: StageRef<connector::ConnectorMsg>,
    magic: NetworkMagic,
    config: ManagerConfig,
    era_history: Arc<EraHistory>,
    chain_sync: StageRef<ChainSyncInitiatorMsg>,
    mempool: StageRef<MempoolMsg>,
    /// Bound listener address; its port is advertised, its family decides which local IPs are.
    listen_addr: Option<SocketAddr>,
    /// Configured peers admitted as durable inbounds above the soft downstream limit.
    static_peers: BTreeSet<Peer>,
    mempool_state: std::marker::PhantomData<fn() -> MempoolState>,
}

#[derive(Default, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
enum OutboundState {
    #[default]
    None,
    /// `AddPeer` was accepted. `attempt` identifies this dial. `conn_id` is set once the socket
    /// exists and the connection stage is running, still before handshake.
    Scheduled {
        attempt: u64,
        conn_id: Option<ConnectionId>,
    },
    Connected {
        conn_id: ConnectionId,
    },
}

/// How an inbound handshake was classified when the socket was accepted.
///
/// The class is fixed then, because the handshake version data has to match it.
/// In-flight durable and transient bearers occupy a slot so the next accept sees them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum InboundAdmission {
    /// Under the soft limit. The handshake may offer full duplex.
    Durable,
    /// Soft limit reached, hard limit not. The handshake offers initiator-only mode.
    Transient,
    /// Hard limit reached. The socket is closed before a connection stage starts.
    /// It does not occupy a slot.
    OverHard,
}

/// A socket whose connection stage is running and has not finished handshake.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct PendingConn {
    peer: Peer,
    stage: StageRef<ConnectionMessage>,
    direction: ConnectionDirection,
    admission: Option<InboundAdmission>,
}

#[derive(Default, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct PeerState {
    outbound: OutboundState,
    // TODO: multi-listener support needs more than `Option<ConnectionId>`. The same remote
    // SocketAddr can then be connected to more than one local listen address.
    inbound: Option<ConnectionId>,
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Connection {
    peer: Peer,
    stage: StageRef<ConnectionMessage>,
    direction: ConnectionDirection,
    full_duplex: bool,
    /// Admitted above the soft inbound limit. Peer tracking was never told about it.
    transient: bool,
    /// When a transient bearer must be closed. `None` for a durable connection.
    transient_deadline: Option<Instant>,
}

struct TransientInbound;
impl amaru_pure_stage::typestate::DynamicTimeout for TransientInbound {}

impl<MempoolState> Manager<MempoolState>
where
    MempoolState: SerializableMempoolState,
{
    pub fn new(
        magic: NetworkMagic,
        config: ManagerConfig,
        era_history: Arc<EraHistory>,
        chain_sync: StageRef<ChainSyncInitiatorMsg>,
        mempool: StageRef<MempoolMsg>,
    ) -> Self {
        Self {
            peers: BTreeMap::new(),
            connections: BTreeMap::new(),
            pending: BTreeMap::new(),
            next_attempt: 1,
            connector: StageRef::blackhole(),
            magic,
            config,
            era_history,
            chain_sync,
            mempool,
            listen_addr: None,
            static_peers: BTreeSet::new(),
            mempool_state: std::marker::PhantomData,
        }
    }

    /// Sockets that stay durable inbounds when the soft downstream limit is already full.
    pub fn with_static_peers(mut self, peers: BTreeSet<Peer>) -> Self {
        self.static_peers = peers;
        self
    }

    pub fn config(&self) -> ManagerConfig {
        self.config
    }
}

/// Parameters for the Manager: connection timeout, reconnection delay, etc...
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ManagerConfig {
    /// How long one outbound TCP connect attempt may run before it fails.
    pub connection_timeout: Duration,
    pub reconnect_delay: Duration,
    pub accept_interval: Duration,
    pub tx_submission_params: ResponderParams,
    /// BlockFetch initiator pipeline depth. `1` drives the lock-step typestate
    /// instance; values greater than 1 wrap N instances in the CIP-0164 pipeliner.
    pub blockfetch_pipeline_n: NonZeroU8,
    /// Last-to-finish bound when stopping the diffusion initiator group.
    pub diffusion_stop_timeout: Duration,
    /// Last-to-finish bound when stopping the maintenance initiator group.
    pub maintenance_stop_timeout: Duration,
    /// Highest node-to-node protocol version offered in handshake.
    ///
    /// Defaults to [`VersionNumber::CURRENT`] (V15). Tests pin V14 to check fallback.
    pub max_n2n_version: VersionNumber,
    /// Soft limit on live inbound bearers.
    ///
    /// Bearers up to this count are kept. A further 30%, and at least one more, may answer
    /// as initiator-only responders for [`TRANSIENT_INBOUND_TTL`], then are disconnected.
    /// Connections past the hard limit are refused before a connection stage is started.
    pub max_inbound: usize,
    /// Delay after the maintenance group starts before the first share request.
    pub share_request_initial_delay: Duration,
    /// Delay between a share reply and the next request.
    pub share_request_interval: Duration,
    /// Addresses requested on each share call.
    pub share_request_amount: u8,
    /// Offer peer sharing in the handshake. When off, no bearer requests or answers share
    /// calls, since the negotiated flag is the AND of both sides.
    pub peer_sharing: bool,
}

/// Default inbound soft limit. The node sets this from its downstream peer target.
pub const DEFAULT_MAX_INBOUND: usize = 100;

/// How long a bearer admitted above the soft inbound limit may answer before it is closed.
///
/// The clock starts when the handshake is admitted, before the chainsync responder is ready.
/// A tip lookup that outlasts this bound closes the socket without an answer.
pub const TRANSIENT_INBOUND_TTL: Duration = Duration::from_secs(1);

/// Hard inbound limit for a soft limit.
///
/// Thirty percent above `soft`, and always at least `soft + 1`. `0` allows one short-lived bearer.
pub fn inbound_hard_limit(soft: usize) -> usize {
    let bumped = soft.saturating_mul(13) / 10;
    bumped.max(soft.saturating_add(1))
}

/// What the manager told the connection to do with a finished handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum HandshakeAdmission {
    /// Do not keep this bearer. The connection terminates without mini-protocols.
    Refused,
    /// Keep the bearer and run the usual initiator and responder split.
    Accepted,
    /// Above the soft inbound limit. Run responder mini-protocols only.
    ///
    /// The handshake already offered initiator-only mode. The manager disconnects the bearer
    /// after [`TRANSIENT_INBOUND_TTL`].
    Transient,
}

impl ManagerConfig {
    pub fn with_reconnect_delay(mut self, reconnect_delay: Duration) -> Self {
        self.reconnect_delay = reconnect_delay;
        self
    }

    pub fn with_connection_timeout(mut self, connection_timeout: Duration) -> Self {
        self.connection_timeout = connection_timeout;
        self
    }

    pub fn with_accept_interval(mut self, accept_interval: Duration) -> Self {
        self.accept_interval = accept_interval;
        self
    }

    pub fn with_tx_submission_params(mut self, params: ResponderParams) -> Self {
        self.tx_submission_params = params;
        self
    }

    pub fn with_blockfetch_pipeline_n(mut self, n: NonZeroU8) -> Self {
        self.blockfetch_pipeline_n = n;
        self
    }

    pub fn with_max_n2n_version(mut self, version: VersionNumber) -> Self {
        self.max_n2n_version = version;
        self
    }

    pub fn with_max_inbound(mut self, max_inbound: usize) -> Self {
        self.max_inbound = max_inbound;
        self
    }

    pub fn with_share_request_delays(mut self, initial: Duration, interval: Duration) -> Self {
        self.share_request_initial_delay = initial;
        self.share_request_interval = interval;
        self
    }

    pub fn with_peer_sharing(mut self, peer_sharing: bool) -> Self {
        self.peer_sharing = peer_sharing;
        self
    }
}

impl Default for ManagerConfig {
    fn default() -> Self {
        Self {
            connection_timeout: Duration::from_secs(2),
            reconnect_delay: Duration::from_secs(2),
            accept_interval: Duration::from_millis(100),
            tx_submission_params: ResponderParams::default(),
            blockfetch_pipeline_n: NonZeroU8::MIN,
            diffusion_stop_timeout: Duration::from_secs(300),
            maintenance_stop_timeout: Duration::from_secs(120),
            max_n2n_version: VersionNumber::CURRENT,
            max_inbound: DEFAULT_MAX_INBOUND,
            share_request_initial_delay: SHARE_REQUEST_INITIAL_DELAY,
            share_request_interval: SHARE_REQUEST_INTERVAL,
            share_request_amount: SHARE_REQUEST_AMOUNT,
            peer_sharing: true,
        }
    }
}

impl<MempoolState> Manager<MempoolState>
where
    MempoolState: SerializableMempoolState,
{
    async fn add_peer(&mut self, peer: Peer, eff: &Effects<ManagerMessage>) {
        let already_dialing = matches!(
            self.peers.get(&peer).map(|state| &state.outbound),
            Some(OutboundState::Connected { .. } | OutboundState::Scheduled { .. })
        );
        if already_dialing {
            info!(protocols::manager::peer::CONNECT_DISCARDED, peer, reason = "already_connected_or_scheduled");
            return;
        }
        let attempt = self.next_attempt;
        self.next_attempt = self.next_attempt.wrapping_add(1);
        info!(protocols::manager::peer::CONNECT, peer);
        self.peers.entry(peer).or_default().outbound = OutboundState::Scheduled { attempt, conn_id: None };
        eff.ensure_child(&mut self.connector, "connector", connector::stage, || {
            connector::Connector::new(self.config.connection_timeout, eff.me())
        })
        .await;
        eff.send(&self.connector, connector::ConnectorMsg::Connect { peer, attempt }).await;
    }

    /// The dial `AddPeer` still has outstanding, before its socket id is known.
    fn current_attempt(&self, peer: Peer) -> Option<u64> {
        match self.peers.get(&peer).map(|state| &state.outbound) {
            Some(OutboundState::Scheduled { attempt, conn_id: None }) => Some(*attempt),
            _ => None,
        }
    }

    /// Report a failed attempt and forget that dial. The peer stays when an inbound bearer holds it.
    async fn abandon_attempt(&mut self, peer: Peer, eff: &Effects<ManagerMessage>) {
        let has_inbound = self.peers.get(&peer).is_some_and(|state| state.inbound.is_some());
        if has_inbound {
            if let Some(state) = self.peers.get_mut(&peer) {
                state.outbound = OutboundState::None;
            }
        } else {
            self.peers.remove(&peer);
        }
        record_connect_failed(eff, peer).await;
    }

    async fn connection_result(
        &mut self,
        peer: Peer,
        attempt: u64,
        result: Result<ConnectionId, ConnectError>,
        eff: &Effects<ManagerMessage>,
    ) {
        match result {
            Ok(conn_id) => self.connection_succeeded(peer, attempt, conn_id, eff).await,
            Err(err) => {
                if self.current_attempt(peer) != Some(attempt) {
                    return;
                }
                info!(protocols::manager::peer::CONNECT_FAILED, peer, error = err.to_string());
                self.abandon_attempt(peer, eff).await;
            }
        }
    }

    async fn connection_succeeded(
        &mut self,
        peer: Peer,
        attempt: u64,
        conn_id: ConnectionId,
        eff: &Effects<ManagerMessage>,
    ) {
        if self.outstanding(conn_id) {
            return;
        }
        let bind = self.current_attempt(peer) == Some(attempt);
        if !bind {
            debug!(
                protocols::manager::peer::DISCONNECT_IGNORED,
                peer,
                reason = "rejected_duplicate",
                conn_id = conn_id.as_u64()
            );
            close_connection(eff, &peer, conn_id).await;
            return;
        }
        if let Some(state) = self.peers.get_mut(&peer) {
            state.outbound = OutboundState::Scheduled { attempt, conn_id: Some(conn_id) };
        }
        info!(protocols::manager::peer::CONNECTED, peer, conn_id = conn_id.as_u64());
        self.start_connection_stage(eff, peer, conn_id, ConnectionDirection::Outbound, None).await;
    }

    async fn listen(&mut self, listen_addr: SocketAddr, eff: &Effects<ManagerMessage>) {
        let network = Network::new(eff);
        match network.listen(listen_addr).await {
            Ok(listen_addr) => {
                info!(protocols::manager::listen::STARTED, listen_addr = listen_addr.to_string());
                self.listen_addr = Some(listen_addr);
                // `Listen` is the manager's first message, so the gauges exist (at zero) before any connection does.
                self.record_connection_counts(eff).await;
                let accept_stage = eff.stage("accept", accept::stage).await;
                let accept_stage = eff.supervise(accept_stage, ManagerMessage::Listen(listen_addr));
                let accept_stage =
                    eff.wire_up(accept_stage, accept::AcceptState::new(eff.me(), self.config(), listen_addr)).await;
                eff.send(&accept_stage, PullAccept).await;
            }
            Err(error) => {
                error!(
                    protocols::manager::listen::FAILED,
                    listen_addr = listen_addr.to_string(),
                    error = error.to_string()
                );
                eff.terminate().await;
            }
        }
    }

    async fn accepted(&mut self, peer: Peer, conn_id: ConnectionId, eff: &Effects<ManagerMessage>) {
        // The class is fixed here so the handshake can offer initiator-only mode.
        if self.outstanding(conn_id) {
            return;
        }
        self.supersede_inbound(peer, eff).await;
        let admission = self.classify_inbound(peer);
        if matches!(admission, InboundAdmission::OverHard) {
            info!(protocols::manager::peer::INBOUND_REFUSED, peer, conn_id = conn_id.as_u64());
            close_connection(eff, &peer, conn_id).await;
            return;
        }
        self.start_connection_stage(eff, peer, conn_id, ConnectionDirection::Inbound, Some(admission)).await;
    }

    /// Close the inbound bearer recorded for this remote address.
    ///
    /// The slot is cleared here. The stage's later [`ManagerMessage::ConnectionDied`] finds no
    /// map entry and leaves the bearer that replaced it alone.
    async fn supersede_inbound(&mut self, peer: Peer, eff: &Effects<ManagerMessage>) {
        let pending_ids: Vec<ConnectionId> = self
            .pending
            .iter()
            .filter(|(_, pending)| pending.peer == peer && pending.direction == ConnectionDirection::Inbound)
            .map(|(id, _)| *id)
            .collect();
        for conn_id in pending_ids {
            let Some(pending) = self.pending.remove(&conn_id) else { continue };
            info!(protocols::manager::peer::DISCONNECTING, peer, conn_id = conn_id.as_u64(), direction = "inbound");
            close_connection(eff, &peer, conn_id).await;
            eff.send(&pending.stage, ConnectionMessage::Disconnect).await;
        }
        let Some(conn_id) = self.peers.get(&peer).and_then(|state| state.inbound) else { return };
        self.clear_inbound_slot(peer);
        let Some(connection) = self.connections.remove(&conn_id) else { return };
        self.record_connection_counts(eff).await;
        disconnect_live(eff, peer, conn_id, connection, "inbound").await;
    }

    /// Drop the inbound slot. Remove the peer when it has no outbound state either.
    fn clear_inbound_slot(&mut self, peer: Peer) {
        let Some(state) = self.peers.get_mut(&peer) else { return };
        state.inbound = None;
        if state.outbound == OutboundState::None {
            self.peers.remove(&peer);
        }
    }

    /// Inbound bearers that already hold a slot, plus in-flight handshakes that will hold one.
    fn reserved_inbound(&self) -> usize {
        let established = self.peers.values().filter(|state| state.inbound.is_some()).count();
        let pending = self.pending.values().filter(|pending| {
            matches!(pending.admission, Some(InboundAdmission::Durable | InboundAdmission::Transient))
        });
        established + pending.count()
    }

    /// Classify this accept. The previous inbound from this remote address has already been closed.
    ///
    /// A configured static peer stays [`InboundAdmission::Durable`] above the soft limit so the
    /// handshake can offer full duplex and the bearer is kept. The hard limit still refuses it.
    fn classify_inbound(&self, peer: Peer) -> InboundAdmission {
        let occupied = self.reserved_inbound();
        let soft = self.config.max_inbound;
        if occupied >= inbound_hard_limit(soft) {
            InboundAdmission::OverHard
        } else if self.static_peers.contains(&peer) {
            InboundAdmission::Durable
        } else if occupied >= soft {
            InboundAdmission::Transient
        } else {
            InboundAdmission::Durable
        }
    }

    /// Start a stage to handle the connection lifecycle.
    ///
    /// The id is pending once the stage exists and before it is told to run.
    async fn start_connection_stage(
        &mut self,
        eff: &Effects<ManagerMessage>,
        peer: Peer,
        conn_id: ConnectionId,
        direction: ConnectionDirection,
        admission: Option<InboundAdmission>,
    ) {
        let connection = eff.stage(format!("{conn_id}-{peer}"), connection::stage::<MempoolState>).await;
        let role = match direction {
            ConnectionDirection::Inbound => Role::Responder,
            ConnectionDirection::Outbound => Role::Initiator,
        };
        let initiator_only = matches!(admission, Some(InboundAdmission::Transient));
        let connection = eff.supervise(connection, ManagerMessage::ConnectionDied(peer, conn_id, role));
        let connection = eff
            .wire_up(
                connection,
                connection::Connection::new(
                    peer,
                    conn_id,
                    role,
                    initiator_only,
                    self.config,
                    self.magic,
                    self.chain_sync.clone(),
                    self.era_history.clone(),
                    self.mempool.clone(),
                    eff.me(), // manager itself to receive HandshakeComplete
                    self.listen_addr,
                ),
            )
            .await;
        self.pending.insert(conn_id, PendingConn { peer, stage: connection.clone(), direction, admission });
        eff.send(&connection, ConnectionMessage::Initialize).await;
    }

    fn outstanding(&self, conn_id: ConnectionId) -> bool {
        self.pending.contains_key(&conn_id) || self.connections.contains_key(&conn_id)
    }

    #[expect(clippy::too_many_arguments)]
    async fn handshake_complete(
        &mut self,
        peer: Peer,
        stage: StageRef<ConnectionMessage>,
        conn_id: ConnectionId,
        role: Role,
        full_duplex: bool,
        advertisable: bool,
        n2n_version: VersionNumber,
        initiator_only_diffusion_mode: bool,
        peer_sharing: PeerSharing,
        caller: StageRef<HandshakeAdmission>,
        eff: &Effects<ManagerMessage>,
    ) {
        let Some(pending) = self.pending.remove(&conn_id) else {
            self.ignore_unknown(peer, conn_id);
            eff.send(&caller, HandshakeAdmission::Refused).await;
            return;
        };
        if pending.peer != peer || pending.direction != direction_of(role) {
            self.pending.insert(conn_id, pending);
            self.ignore_unknown(peer, conn_id);
            eff.send(&caller, HandshakeAdmission::Refused).await;
            return;
        }
        let direction = pending.direction;
        let admission = pending.admission;
        info!(
            protocols::manager::peer::HANDSHAKE_COMPLETED,
            peer,
            conn_id = conn_id.as_u64(),
            role = role.to_string(),
            full_duplex,
            advertisable,
            n2n_version = n2n_version.as_u64(),
            initiator_only_diffusion_mode,
            peer_sharing = peer_sharing.to_string()
        );
        if direction == ConnectionDirection::Inbound && matches!(admission, Some(InboundAdmission::OverHard)) {
            info!(protocols::manager::peer::INBOUND_REFUSED, peer, conn_id = conn_id.as_u64());
            let empty = self
                .peers
                .get(&peer)
                .is_none_or(|state| state.inbound.is_none() && state.outbound == OutboundState::None);
            if empty {
                self.peers.remove(&peer);
            }
            self.refuse_handshake(peer, conn_id, pending.stage, stage, eff).await;
            eff.send(&caller, HandshakeAdmission::Refused).await;
            return;
        }
        let accept_this = self.take_direction_slot(peer, conn_id, direction);
        if !accept_this {
            info!(protocols::manager::peer::DUPLICATE_TERMINATED, peer, conn_id = conn_id.as_u64());
            self.refuse_handshake(peer, conn_id, pending.stage, stage, eff).await;
            eff.send(&caller, HandshakeAdmission::Refused).await;
            return;
        }
        let transient = matches!(admission, Some(InboundAdmission::Transient));
        let transient_deadline = if transient {
            let now = eff.clock().await;
            Some(now + TRANSIENT_INBOUND_TTL)
        } else {
            None
        };
        self.connections
            .insert(conn_id, Connection { stage, direction, full_duplex, peer, transient, transient_deadline });
        self.record_connection_counts(eff).await;
        if transient {
            debug!(protocols::manager::peer::INBOUND_TRANSIENT, peer, conn_id = conn_id.as_u64());
            self.arm_transient_timer(eff).await;
            eff.send(&caller, HandshakeAdmission::Transient).await;
            return;
        }
        // Outbound handshake records Diffusion on the bearer, so a later fetch sees it.
        record_established(eff, peer, conn_id, direction, full_duplex, advertisable).await;
        eff.send(&caller, HandshakeAdmission::Accepted).await;
    }

    /// Claim the one slot for this direction. A slot already held by another id is not taken.
    fn take_direction_slot(&mut self, peer: Peer, conn_id: ConnectionId, direction: ConnectionDirection) -> bool {
        let state = self.peers.entry(peer).or_default();
        match direction {
            ConnectionDirection::Outbound => {
                let bound_here = match &state.outbound {
                    OutboundState::Scheduled { conn_id: Some(bound), .. } => *bound == conn_id,
                    OutboundState::None
                    | OutboundState::Scheduled { conn_id: None, .. }
                    | OutboundState::Connected { .. } => false,
                };
                if bound_here {
                    state.outbound = OutboundState::Connected { conn_id };
                }
                bound_here
            }
            ConnectionDirection::Inbound => {
                if state.inbound.is_some() {
                    false
                } else {
                    state.inbound = Some(conn_id);
                    true
                }
            }
        }
    }

    async fn refuse_handshake(
        &mut self,
        peer: Peer,
        conn_id: ConnectionId,
        pending_stage: StageRef<ConnectionMessage>,
        reported: StageRef<ConnectionMessage>,
        eff: &Effects<ManagerMessage>,
    ) {
        close_connection(eff, &peer, conn_id).await;
        eff.send(&pending_stage, ConnectionMessage::Disconnect).await;
        if pending_stage != reported {
            eff.send(&reported, ConnectionMessage::Disconnect).await;
        }
    }

    async fn remove_peer(&mut self, peer: Peer, eff: &Effects<ManagerMessage>) {
        let entry = self.peers.remove(&peer);
        let pending_ids: Vec<ConnectionId> =
            self.pending.iter().filter(|(_, pending)| pending.peer == peer).map(|(id, _)| *id).collect();
        if entry.is_none() && pending_ids.is_empty() {
            info!(protocols::manager::peer::DISCONNECT_IGNORED, peer, reason = "not_connected");
            return;
        }
        for conn_id in pending_ids {
            let Some(pending) = self.pending.remove(&conn_id) else { continue };
            let direction = match pending.direction {
                ConnectionDirection::Inbound => "inbound",
                ConnectionDirection::Outbound => "outbound",
            };
            info!(protocols::manager::peer::DISCONNECTING, peer, conn_id = conn_id.as_u64(), direction);
            close_connection(eff, &peer, conn_id).await;
            eff.send(&pending.stage, ConnectionMessage::Disconnect).await;
        }
        let Some(entry) = entry else { return };
        let inbound = entry.inbound.map(|conn_id| (conn_id, "inbound"));
        let outbound = match entry.outbound {
            OutboundState::Connected { conn_id } => Some((conn_id, "outbound")),
            OutboundState::None | OutboundState::Scheduled { .. } => None,
        };
        // Both bearers of the peer leave `connections` before the counts are reported once.
        let live: Vec<_> = inbound
            .into_iter()
            .chain(outbound)
            .filter_map(|(conn_id, direction)| {
                self.connections.remove(&conn_id).map(|connection| (conn_id, direction, connection))
            })
            .collect();
        if live.is_empty() {
            return;
        }
        self.record_connection_counts(eff).await;
        for (conn_id, direction, connection) in live {
            disconnect_live(eff, peer, conn_id, connection, direction).await;
        }
    }

    async fn connection_died(&mut self, peer: Peer, conn_id: ConnectionId, role: Role, eff: &Effects<ManagerMessage>) {
        // The stage has ended. The socket may already have been closed before it was asked to stop.
        close_terminated_connection(eff, &peer, conn_id).await;
        if let Some(pending) = self.pending.remove(&conn_id) {
            self.pending_died(peer, conn_id, pending, eff).await;
            return;
        }
        if let Some(connection) = self.connections.remove(&conn_id) {
            self.live_died(peer, conn_id, connection, role, eff).await;
            return;
        }
        self.ignore_unknown(peer, conn_id);
    }

    async fn pending_died(
        &mut self,
        peer: Peer,
        conn_id: ConnectionId,
        pending: PendingConn,
        eff: &Effects<ManagerMessage>,
    ) {
        debug!(
            protocols::manager::peer::DISCONNECT_IGNORED,
            peer,
            reason = "before_handshake",
            conn_id = conn_id.as_u64()
        );
        let is_current = pending.direction == ConnectionDirection::Outbound
            && matches!(
                self.peers.get(&peer).map(|state| &state.outbound),
                Some(OutboundState::Scheduled { conn_id: Some(id), .. }) if *id == conn_id
            );
        if is_current {
            self.abandon_attempt(peer, eff).await;
        }
    }

    async fn live_died(
        &mut self,
        peer: Peer,
        conn_id: ConnectionId,
        connection: Connection,
        role: Role,
        eff: &Effects<ManagerMessage>,
    ) {
        let expected = match connection.direction {
            ConnectionDirection::Inbound => Role::Responder,
            ConnectionDirection::Outbound => Role::Initiator,
        };
        assert_eq!(role, expected);
        let (remove, outcome) = if let Some(state) = self.peers.get_mut(&peer) {
            match connection.direction {
                ConnectionDirection::Inbound => {
                    assert_eq!(state.inbound, Some(conn_id));
                    if state.outbound == OutboundState::None {
                        (true, "peer_removed")
                    } else {
                        state.inbound = None;
                        (false, "kept_for_outbound")
                    }
                }
                ConnectionDirection::Outbound => {
                    assert_eq!(state.outbound, OutboundState::Connected { conn_id });
                    if state.inbound.is_none() {
                        (true, "peer_removed")
                    } else {
                        state.outbound = OutboundState::None;
                        (false, "kept_for_inbound")
                    }
                }
            }
        } else {
            (false, "peer_removed")
        };
        if remove {
            self.peers.remove(&peer);
        }
        info!(protocols::manager::peer::CONNECTION_DIED_HANDLED, peer, conn_id = conn_id.as_u64(), outcome);
        self.record_connection_counts(eff).await;
        // A grace bearer was never established, so there is no peer-tracking row to close.
        // Clear its coalesced TTL timeout so stale entries do not linger after early exit.
        if connection.transient {
            self.arm_transient_timer(eff).await;
        } else {
            record_closed(eff, peer, conn_id, CloseReason::BearerEnded).await;
        }
    }

    /// Arm one timer for the earliest transient deadline, or clear it when none remain.
    async fn arm_transient_timer(&self, eff: &Effects<ManagerMessage>) {
        let Some(deadline) = self.connections.values().filter_map(|connection| connection.transient_deadline).min()
        else {
            eff.clear_named_timeout::<TransientInbound>().await;
            return;
        };
        let now = eff.clock().await;
        eff.set_dynamic_timeout::<TransientInbound>(deadline.saturating_since(now), ManagerMessage::TransientWake)
            .await;
    }

    /// Close every transient bearer whose grace window has elapsed, then arm the next deadline.
    async fn transient_wake(&mut self, eff: &Effects<ManagerMessage>) {
        let now = eff.clock().await;
        let due: Vec<_> = self
            .connections
            .iter()
            .filter(|(_, connection)| connection.transient_deadline.is_some_and(|deadline| deadline <= now))
            .map(|(conn_id, connection)| (*conn_id, connection.peer, connection.stage.clone()))
            .collect();
        for (conn_id, peer, stage) in due {
            if let Some(connection) = self.connections.get_mut(&conn_id) {
                connection.transient_deadline = None;
            }
            close_connection(eff, &peer, conn_id).await;
            eff.send(&stage, ConnectionMessage::Disconnect).await;
        }
        self.arm_transient_timer(eff).await;
    }

    /// Report the live connections as the connection manager gauges SPO tooling reads from cardano-node.
    ///
    /// Called once the listener is up, and right after `connections`, which holds exactly the connections past their
    /// handshake, gains or loses a connection (before peer tracking records that change).
    async fn record_connection_counts(&self, eff: &Effects<ManagerMessage>) {
        let mut counts = ConnectionManagerMetrics {
            inbound_connections: 0,
            outbound_connections: 0,
            unidirectional_connections: 0,
            duplex_connections: 0,
        };
        for connection in self.connections.values() {
            match connection.direction {
                ConnectionDirection::Inbound => counts.inbound_connections += 1,
                ConnectionDirection::Outbound => counts.outbound_connections += 1,
            }
            if connection.full_duplex {
                counts.duplex_connections += 1;
            } else {
                counts.unidirectional_connections += 1;
            }
        }
        Metrics::new(eff).record(counts.into()).await;
    }

    fn ignore_unknown(&self, peer: Peer, conn_id: ConnectionId) {
        let reason = if self.peers.contains_key(&peer) { "connection_not_found" } else { "peer_already_removed" };
        debug!(protocols::manager::peer::DISCONNECT_IGNORED, peer, reason, conn_id = conn_id.as_u64());
    }

    async fn fetch_blocks(
        &mut self,
        from: Point,
        through: Point,
        cr: StageRef<Blocks>,
        id: u64,
        peers: Option<Vec<Peer>>,
        eff: &Effects<ManagerMessage>,
    ) {
        debug!(protocols::manager::blocks::FETCH, from, through, peers = format!("{peers:?}"));
        let initiating = PeerTrack::new(eff).may_initiate().await;
        let mut contacted = Vec::new();
        match peers {
            None => {
                for (conn_id, conn) in &self.connections {
                    if !initiating.contains(conn_id) {
                        continue;
                    }
                    contacted.push(conn.peer);
                    eff.send(&conn.stage, ConnectionMessage::FetchBlocks { from, through, cr: cr.clone(), id }).await;
                }
            }
            Some(wanted) => {
                for peer in wanted {
                    let Some((_, conn)) = self
                        .connections
                        .iter()
                        .find(|(conn_id, conn)| initiating.contains(conn_id) && conn.peer == peer)
                    else {
                        continue;
                    };
                    contacted.push(peer);
                    eff.send(&conn.stage, ConnectionMessage::FetchBlocks { from, through, cr: cr.clone(), id }).await;
                }
            }
        }
        if contacted.is_empty() {
            debug!(protocols::manager::blocks::FETCH_NO_PEERS, id);
            eff.send(&cr, Blocks::NoPeersAvailable(id)).await;
        } else {
            debug!(protocols::manager::blocks::FETCH_SENT, id, sent = contacted.len());
            eff.send(&cr, Blocks::PeersAsked(id, contacted)).await;
        }
    }
}

/// The manager stage is responsible for managing the connections to the peers.
///
/// The semantics of the operations are as follows:
/// - AddPeer: add a peer to the manager unless that peer is already added
/// - RemovePeer: remove a peer from the manager, which terminates a live bearer or an in-flight
///   stage whose connection id is already known
///
/// A peer can be added right after being removed. A result for the dial that was cleared does not
/// attach to the new one. The old socket is closed when that dial is dropped.
pub async fn stage<MempoolState>(
    mut manager: Manager<MempoolState>,
    msg: ManagerMessage,
    eff: Effects<ManagerMessage>,
) -> Manager<MempoolState>
where
    MempoolState: SerializableMempoolState,
{
    let message_type = msg.message_type().to_string();
    let span = debug_span!(protocols::manager::message::PROCESS, message_type);

    async move {
        match msg {
            ManagerMessage::AddPeer(peer) => {
                let span = debug_span!(protocols::manager::peer::ADD, peer);
                manager.add_peer(peer, &eff).instrument(span.into()).await;
            }
            ManagerMessage::Accepted(peer, conn_id) => {
                let span = debug_span!(protocols::manager::peer::ACCEPTED, peer, conn_id = conn_id.as_u64());
                manager.accepted(peer, conn_id, &eff).instrument(span.into()).await;
            }
            ManagerMessage::RemovePeer(peer) => {
                let span = debug_span!(protocols::manager::peer::REMOVE, peer);
                manager.remove_peer(peer, &eff).instrument(span.into()).await;
            }
            ManagerMessage::Disconnect(peer, conn_id) => {
                debug!(
                    protocols::manager::peer::DISCONNECTING,
                    peer,
                    conn_id = conn_id.as_u64(),
                    direction = "requested"
                );
                let stage = manager
                    .connections
                    .get(&conn_id)
                    .map(|connection| connection.stage.clone())
                    .or_else(|| manager.pending.get(&conn_id).map(|pending| pending.stage.clone()));
                if let Some(stage) = stage {
                    close_connection(&eff, &peer, conn_id).await;
                    eff.send(&stage, ConnectionMessage::Disconnect).await;
                } else {
                    manager.ignore_unknown(peer, conn_id);
                }
            }
            ManagerMessage::ConnectionDied(peer, conn_id, role) => {
                let span = debug_span!(
                    protocols::manager::peer::CONNECTION_DIED,
                    peer,
                    conn_id = conn_id.as_u64(),
                    role = role.to_string(),
                );
                manager.connection_died(peer, conn_id, role, &eff).instrument(span.into()).await;
            }
            ManagerMessage::HandshakeComplete {
                peer,
                stage,
                conn_id,
                role,
                full_duplex,
                advertisable,
                n2n_version,
                initiator_only_diffusion_mode,
                peer_sharing,
                caller,
            } => {
                manager
                    .handshake_complete(
                        peer,
                        stage,
                        conn_id,
                        role,
                        full_duplex,
                        advertisable,
                        n2n_version,
                        initiator_only_diffusion_mode,
                        peer_sharing,
                        caller,
                        &eff,
                    )
                    .await;
            }
            ManagerMessage::Listen(listen_addr) => {
                manager.listen(listen_addr, &eff).await;
            }
            ManagerMessage::NewTip(tip, trace_context) => {
                for conn in manager.connections.values() {
                    eff.send(&conn.stage, ConnectionMessage::NewTip(tip, trace_context.clone())).await;
                }
            }
            ManagerMessage::FetchBlocks { from, through, cr, id, peers } => {
                manager.fetch_blocks(from, through, cr, id, peers, &eff).await;
            }
            ManagerMessage::ConnectionResult { peer, attempt, result } => {
                manager.connection_result(peer, attempt, result, &eff).await;
            }
            ManagerMessage::RememberStatic(peer) => {
                manager.static_peers.insert(peer);
            }
            ManagerMessage::TransientWake => {
                manager.transient_wake(&eff).await;
            }
            ManagerMessage::ForgetStatic(peer) => {
                manager.static_peers.remove(&peer);
            }
            ManagerMessage::SetLocalUse { peer, conn_id, local_use } => {
                let stage = manager
                    .connections
                    .get(&conn_id)
                    .map(|connection| connection.stage.clone())
                    .or_else(|| manager.pending.get(&conn_id).map(|pending| pending.stage.clone()));
                if let Some(stage) = stage {
                    info!(
                        protocols::manager::peer::SET_LOCAL_USE,
                        peer,
                        conn_id = conn_id.as_u64(),
                        local_use = format!("{local_use:?}")
                    );
                    eff.send(&stage, ConnectionMessage::SetLocalUse(local_use)).await;
                }
            }
        }
        manager
    }
    .instrument(span.into())
    .await
}

fn direction_of(role: Role) -> ConnectionDirection {
    match role {
        Role::Initiator => ConnectionDirection::Outbound,
        Role::Responder => ConnectionDirection::Inbound,
    }
}

/// Local use stored at handshake: outbound starts in diffusion, inbound stays none.
fn handshake_local_use(direction: ConnectionDirection) -> MiniProtocolUse {
    match direction {
        ConnectionDirection::Outbound => MiniProtocolUse::Diffusion,
        ConnectionDirection::Inbound => MiniProtocolUse::None,
    }
}

async fn record_established(
    eff: &Effects<ManagerMessage>,
    peer: Peer,
    conn_id: ConnectionId,
    direction: ConnectionDirection,
    full_duplex: bool,
    advertisable: bool,
) {
    let at = eff.clock().await;
    let conn = ConnectionRecord {
        peer,
        conn_id,
        direction,
        full_duplex,
        advertisable,
        local_use: handshake_local_use(direction),
        remote_initiators: RemoteInitiators::default(),
        established_at: observed_at(at),
    };
    PeerTrack::new(eff).record_connection_established(conn, at).await;
}

/// Close a live connection the manager has already removed from its state, and stop its stage.
async fn disconnect_live(
    eff: &Effects<ManagerMessage>,
    peer: Peer,
    conn_id: ConnectionId,
    connection: Connection,
    direction: &'static str,
) {
    info!(protocols::manager::peer::DISCONNECTING, peer, conn_id = conn_id.as_u64(), direction);
    close_connection(eff, &peer, conn_id).await;
    // A grace bearer was never established, so there is no peer-tracking row to close.
    // Clear its coalesced TTL timeout so stale entries do not linger after early disconnect.
    if !connection.transient {
        record_closed(eff, peer, conn_id, CloseReason::LocalDisconnect).await;
    }
    eff.send(&connection.stage, ConnectionMessage::Disconnect).await;
}

async fn record_closed(eff: &Effects<ManagerMessage>, peer: Peer, conn_id: ConnectionId, reason: CloseReason) {
    let at = eff.clock().await;
    PeerTrack::new(eff).record_connection_closed(peer, conn_id, reason, at).await;
}

async fn record_connect_failed(eff: &Effects<ManagerMessage>, peer: Peer) {
    let at = eff.clock().await;
    PeerTrack::new(eff).record_connect_failed(peer, at).await;
}

/// Close the socket before the connection stage is asked to stop.
async fn close_connection(eff: &Effects<ManagerMessage>, peer: &Peer, conn_id: ConnectionId) {
    if let Err(err) = Network::new(eff).close(conn_id).await {
        error!(protocols::manager::peer::CLOSE_FAILED, peer, error = err.to_string());
    }
}

/// Close the socket after the connection stage has terminated.
///
/// The socket may already have been closed. That error is logged at debug.
async fn close_terminated_connection(eff: &Effects<ManagerMessage>, peer: &Peer, conn_id: ConnectionId) {
    if let Err(err) = Network::new(eff).close(conn_id).await {
        debug!(protocols::manager::peer::CLOSE_FAILED, peer, error = err.to_string());
    }
}

pub fn register_deserializers<MempoolState>() -> DeserializerGuards
where
    MempoolState: SerializableMempoolState,
{
    let mut guards = vec![
        register_data_deserializer::<Manager<MempoolState>>().boxed(),
        register_data_deserializer::<ManagerMessage>().boxed(),
        register_data_deserializer::<HandshakeAdmission>().boxed(),
        register_data_deserializer::<Instant>().boxed(),
    ];
    guards.extend(connector::register_deserializers());
    guards
}
