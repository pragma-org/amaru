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

use std::{collections::BTreeSet, fmt, sync::Arc, time::Duration};

use amaru_kernel::{EraHistory, NetworkMagic, Peer, Point};
use amaru_observability::{CarriedHeader, Instrument, TraceContext, debug_span, error, info, warn};
use amaru_ouroboros::{ConnectionId, MempoolMsg, TxOrigin};
use amaru_pure_stage::{
    DeserializerGuards, Effects, StageRef, Void, register_data_deserializer,
    typestate::{DynamicTimeout, StateTimeout},
};

use crate::{
    blockfetch::{self, BlockFetchMessage, Blocks, register_blockfetch_initiator, register_blockfetch_responder},
    chainsync::{
        self, ChainSyncInitiatorMsg, InitiatorResult, register_chainsync_initiator, register_chainsync_responder,
    },
    handshake,
    keepalive::{self, register_keepalive},
    manager::{HandshakeAdmission, ManagerConfig, ManagerMessage},
    mempool_effects::SerializableMempoolState,
    mux::{self, MuxMessage},
    network_effects::{Network, NetworkOps},
    peer_sharing::{PeerSharingMessage, register_peer_sharing_initiator, register_peer_sharing_responder},
    peer_tracking_effects::PeerTrack,
    protocol::{
        PROTO_HANDSHAKE, PROTO_N2N_BLOCK_FETCH, PROTO_N2N_CHAIN_SYNC, PROTO_N2N_KEEP_ALIVE, PROTO_N2N_PEER_SHARE,
        PROTO_N2N_TX_SUB, Role, early_mini_protocol_buffers, ingress_limit,
    },
    protocol_messages::{
        handshake::HandshakeResult, version_data::VersionData, version_number::VersionNumber,
        version_table::VersionTable,
    },
    store_effects::Store,
    tx_submission,
};

struct StopTimeout;
impl DynamicTimeout for StopTimeout {}

struct InboundIdleTimeout;
impl StateTimeout for InboundIdleTimeout {
    const TIMEOUT: Duration = INBOUND_IDLE_TIMEOUT;
}
/// The establish write is in-memory. This bound only covers a stalled performance queue.
const HANDSHAKE_RECORD_TIMEOUT: Duration = Duration::from_secs(10);
/// Inbound bearer with no running responder mini-protocol.
pub const INBOUND_IDLE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Connection<MempoolState = ()> {
    params: Params<MempoolState>,
    state: State<MempoolState>,
}

impl<MempoolState> Connection<MempoolState> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        peer: Peer,
        conn_id: ConnectionId,
        role: Role,
        initiator_only: bool,
        config: ManagerConfig,
        magic: NetworkMagic,
        pipeline: StageRef<ChainSyncInitiatorMsg>,
        era_history: Arc<EraHistory>,
        mempool_stage: StageRef<MempoolMsg>,
        manager: StageRef<ManagerMessage>,
        listen_addr: Option<std::net::SocketAddr>,
    ) -> Self {
        Self {
            params: Params {
                peer,
                conn_id,
                role,
                initiator_only,
                config,
                magic,
                pipeline,
                era_history,
                mempool_stage,
                manager,
                listen_addr,
                mempool_state: std::marker::PhantomData,
            },
            state: State::Initial,
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Params<MempoolState = ()> {
    peer: Peer,
    conn_id: ConnectionId,
    role: Role,
    initiator_only: bool,
    magic: NetworkMagic,
    config: ManagerConfig,
    pipeline: StageRef<ChainSyncInitiatorMsg>,
    era_history: Arc<EraHistory>,
    mempool_stage: StageRef<MempoolMsg>,
    manager: StageRef<ManagerMessage>,
    /// Bound listener address: its port is advertised, the bearer's local IP is read from the socket.
    /// `None` when this node is not listening.
    listen_addr: Option<std::net::SocketAddr>,
    mempool_state: std::marker::PhantomData<fn() -> MempoolState>,
}

pub use amaru_ouroboros::MiniProtocolUse;

fn local_use_for_role(role: Role) -> MiniProtocolUse {
    match role {
        Role::Initiator => MiniProtocolUse::Diffusion,
        Role::Responder => MiniProtocolUse::None,
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
enum State<MempoolState = ()> {
    Initial,
    Handshake { muxer: StageRef<MuxMessage>, handshake: StageRef<handshake::Mail> },
    Established(Established<MempoolState>),
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Established<MempoolState = ()> {
    desired_use: MiniProtocolUse,
    actual_use: MiniProtocolUse,
    /// Admitted above the soft inbound limit.
    ///
    /// Peer tracking was never told about this bearer, so applied local use is not written.
    transient: bool,
    duplex: bool,
    version_number: VersionNumber,
    version_data: VersionData,
    muxer: StageRef<MuxMessage>,
    handshake: StageRef<handshake::Mail>,
    keepalive_initiator: Option<StageRef<keepalive::InitiatorMessage>>,
    tx_submission_initiator: Option<StageRef<tx_submission::InitiatorLocalIn>>,
    chainsync_initiator: Option<StageRef<chainsync::InitiatorMessage>>,
    blockfetch_initiator: Option<StageRef<blockfetch::BlockFetchMessage>>,
    peer_sharing_initiator: Option<StageRef<PeerSharingMessage>>,
    chainsync_responder: Option<StageRef<chainsync::ResponderMessage>>,
    blockfetch_responder: Option<StageRef<Void>>,
    peer_sharing_responder: Option<StageRef<amaru_pure_stage::Void>>,
    stopping: BTreeSet<ChildId>,
    mempool_state: std::marker::PhantomData<fn() -> MempoolState>,
}

/// Identity of a supervised child stage of a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub enum ChildId {
    Mux,
    Handshake,
    KeepAlive,
    TxSubmission,
    ChainSync,
    BlockFetch,
    PeerSharing,
    /// Any eager responder instance. Death is always unexpected (reset in place, do not stop).
    Responder,
}

impl fmt::Display for ChildId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ConnectionMessage {
    Initialize,
    Disconnect,
    Handshake(HandshakeResult),
    FetchBlocks {
        from: Point,
        through: Point,
        id: u64,
        cr: StageRef<Blocks>,
    },
    NewTip(Point, TraceContext<CarriedHeader>),
    /// A supervised mini-protocol or mux stage terminated.
    ChildDied(ChildId),
    /// Record the desired local use for a live connection.
    ///
    /// The connection stage does not currently reconcile `actual_use`.
    SetLocalUse(MiniProtocolUse),
    /// Last-to-finish group stop exceeded its bound.
    StopTimeout,
    /// A remote mini-protocol bit changed. The idle decision reads the resource, not this message.
    RemoteUse,
    /// No responder protocol is active on an inbound bearer this node is not using outbound.
    InboundIdle,
}

impl ConnectionMessage {
    fn message_type(&self) -> &'static str {
        match self {
            ConnectionMessage::Initialize => "Initialize",
            ConnectionMessage::Disconnect => "Disconnect",
            ConnectionMessage::Handshake(_) => "Handshake",
            ConnectionMessage::FetchBlocks { .. } => "FetchBlocks",
            ConnectionMessage::NewTip(_, _) => "NewTip",
            ConnectionMessage::ChildDied(_) => "ChildDied",
            ConnectionMessage::SetLocalUse(_) => "SetLocalUse",
            ConnectionMessage::StopTimeout => "StopTimeout",
            ConnectionMessage::RemoteUse => "RemoteUse",
            ConnectionMessage::InboundIdle => "InboundIdle",
        }
    }

    pub fn new_tip(tip: Point) -> Self {
        ConnectionMessage::NewTip(tip, TraceContext::detached())
    }
}

pub async fn stage<MempoolState>(
    Connection { params, state }: Connection<MempoolState>,
    msg: ConnectionMessage,
    eff: Effects<ConnectionMessage>,
) -> Connection<MempoolState>
where
    MempoolState: SerializableMempoolState,
{
    let message_type = msg.message_type().to_string();
    let Params { conn_id, role, .. } = params;
    let peer = params.peer;
    let (local_use, duplex, stopping) = match &state {
        State::Established(s) => (s.actual_use.as_str(), s.duplex, s.stopping.len() as u64),
        State::Initial | State::Handshake { .. } => ("negotiating", false, 0),
    };

    async move {
        let state = match (state, msg) {
            (state, ConnectionMessage::Disconnect) => {
                return teardown(state, &params, &eff).await;
            }
            (State::Established(s), ConnectionMessage::ChildDied(child)) if s.stopping.contains(&child) => {
                info!(
                    protocols::connection::CHILD_STOPPED,
                    peer = &params.peer,
                    conn_id = conn_id.as_u64(),
                    child = child.to_string()
                );
                State::Established(on_expected_stop(s, child, &params, &eff).await)
            }
            (state, ConnectionMessage::ChildDied(child)) => {
                info!(
                    protocols::connection::CHILD_DIED,
                    peer = &params.peer,
                    conn_id = conn_id.as_u64(),
                    child = child.to_string()
                );
                return teardown(state, &params, &eff).await;
            }
            (State::Established(s), ConnectionMessage::StopTimeout) => {
                if s.stopping.is_empty() {
                    State::Established(s)
                } else {
                    return teardown(State::Established(s), &params, &eff).await;
                }
            }
            (State::Established(mut s), ConnectionMessage::RemoteUse) => {
                sync_inbound_idle(&mut s, &params, &eff).await;
                State::Established(s)
            }
            (State::Established(s), ConnectionMessage::InboundIdle) => {
                if params.role != Role::Responder || outbound_in_use(&s) || remote_protocols_open(&params, &eff).await {
                    State::Established(s)
                } else {
                    return idle_close(State::Established(s), &params, &eff).await;
                }
            }
            (
                state @ (State::Initial | State::Handshake { .. }),
                ConnectionMessage::InboundIdle | ConnectionMessage::RemoteUse,
            ) => state,
            (State::Initial, ConnectionMessage::Initialize) => do_initialize(&params, eff).await,
            (State::Handshake { muxer, handshake }, ConnectionMessage::Handshake(handshake_result)) => {
                do_handshake(&params, muxer, handshake, handshake_result, eff).await
            }
            (State::Established(s), ConnectionMessage::FetchBlocks { from, through, id, cr }) => {
                if !s.stopping.contains(&ChildId::BlockFetch)
                    && let Some(blockfetch) = &s.blockfetch_initiator
                {
                    eff.send(blockfetch, BlockFetchMessage::RequestRange { from, through, id, cr }).await;
                }
                State::Established(s)
            }
            (State::Established(s), ConnectionMessage::NewTip(tip, trace_context)) => {
                if let Some(cs) = &s.chainsync_responder {
                    eff.send(cs, chainsync::ResponderMessage::NewTip(tip, trace_context)).await;
                }
                State::Established(s)
            }
            (State::Established(mut s), ConnectionMessage::SetLocalUse(desired)) => {
                // Record only; `actual_use` is not reconciled here.
                s.desired_use = desired;
                State::Established(converge_use(s, &params, &eff).await)
            }
            (state @ (State::Initial | State::Handshake { .. }), msg @ ConnectionMessage::FetchBlocks { .. }) => {
                // The peer might still be connecting. Reschedule until the attempt finishes;
                // if it never does, the caller times out. The delay is the reconnect delay
                // (2s by default), shorter than the 5s call timeout. The connect attempt
                // itself fails after 2s.
                eff.schedule_after(msg, params.config.reconnect_delay).await;
                state
            }
            (state @ (State::Initial | State::Handshake { .. }), msg @ ConnectionMessage::NewTip(_, _)) => {
                // The peer might be still connecting. Reschedule the NewTip message.
                eff.schedule_after(msg, params.config.reconnect_delay).await;
                state
            }
            (state @ (State::Initial | State::Handshake { .. }), msg @ ConnectionMessage::SetLocalUse(_)) => {
                eff.schedule_after(msg, params.config.reconnect_delay).await;
                state
            }
            (state @ (State::Initial | State::Handshake { .. }), ConnectionMessage::StopTimeout) => state,
            x => unimplemented!("{x:?}"),
        };
        Connection { params, state }
    }
    .instrument(
        debug_span!(
            protocols::connection::message::PROCESS,
            message_type,
            conn_id = conn_id.as_u64(),
            peer,
            role = role.to_string(),
            local_use,
            duplex,
            stopping,
        )
        .into(),
    )
    .await
}

/// Notify track_peers that the initiator chainsync session ended, then terminate this connection.
///
/// Parent termination aborts children without delivering their tombstones, so the chainsync
/// purge signal must be sent explicitly here whenever an initiator session may have been started.
async fn teardown<MempoolState>(
    state: State<MempoolState>,
    params: &Params<MempoolState>,
    eff: &Effects<ConnectionMessage>,
) -> Connection<MempoolState> {
    match state {
        State::Established(s) if s.chainsync_initiator.is_some() => {
            notify_chainsync_terminated(params, eff).await;
        }
        State::Initial | State::Handshake { .. } | State::Established(_) => {}
    }
    eff.terminate().await
}

async fn notify_chainsync_terminated<MempoolState>(params: &Params<MempoolState>, eff: &Effects<ConnectionMessage>) {
    eff.send(
        &params.pipeline,
        ChainSyncInitiatorMsg {
            peer: params.peer,
            conn_id: params.conn_id,
            handler: StageRef::blackhole(),
            msg: InitiatorResult::Terminated,
        },
    )
    .await;
}

async fn do_initialize<MempoolState>(
    Params { conn_id, role, magic, peer, config, initiator_only, .. }: &Params<MempoolState>,
    eff: Effects<ConnectionMessage>,
) -> State<MempoolState>
where
    MempoolState: SerializableMempoolState,
{
    let peer = *peer;
    // A responder always serves; an initiator serves when it advertises full duplex.
    // The mux holds opening requests until `Register`. Peer sharing follows this node's offer.
    let initiator_only = *initiator_only;
    let advertisable = config.peer_sharing;
    let muxer = eff.stage_with_mailbox_size("mux", mux::stage, mux::MUX_MAILBOX_SIZE).await;
    let muxer = eff.supervise(muxer, ConnectionMessage::ChildDied(ChildId::Mux));
    let early = early_mini_protocol_buffers(advertisable);
    let muxer = eff.wire_up(muxer, mux::State::new(*conn_id, &early, *role, peer)).await;

    let handshake_result = eff.me_ref().contramap(ConnectionMessage::Handshake);

    let handshake = match role {
        Role::Initiator => {
            let hs = eff.stage("handshake", handshake::initiator).await;
            let hs = eff.supervise(hs, ConnectionMessage::ChildDied(ChildId::Handshake));
            eff.wire_up(
                hs,
                handshake::HandshakeInitiator::new(
                    muxer.clone(),
                    handshake_result,
                    VersionTable::v11_through(config.max_n2n_version, *magic, initiator_only, advertisable),
                    peer,
                ),
            )
            .await
        }
        Role::Responder => {
            let hs = eff.stage("handshake", handshake::responder).await;
            let hs = eff.supervise(hs, ConnectionMessage::ChildDied(ChildId::Handshake));
            eff.wire_up(
                hs,
                handshake::HandshakeResponder::new(
                    muxer.clone(),
                    handshake_result,
                    VersionTable::v11_through(config.max_n2n_version, *magic, initiator_only, advertisable),
                    peer,
                ),
            )
            .await
        }
    };

    let handler = handshake.contramap(handshake::ingest);

    let protocol = match role {
        Role::Initiator => PROTO_HANDSHAKE.erase(),
        Role::Responder => PROTO_HANDSHAKE.responder().erase(),
    };
    eff.send(
        &muxer,
        MuxMessage::Register { protocol, frame: mux::Frame::OneCborItem, handler, max_buffer: ingress_limit(protocol) },
    )
    .await;

    State::Handshake { muxer, handshake }
}

async fn do_handshake<MempoolState>(
    params: &Params<MempoolState>,
    muxer: StageRef<MuxMessage>,
    handshake: StageRef<handshake::Mail>,
    handshake_result: HandshakeResult,
    eff: Effects<ConnectionMessage>,
) -> State<MempoolState>
where
    MempoolState: SerializableMempoolState,
{
    let Params { role, peer, conn_id, manager, .. } = params;
    let peer = *peer;
    let (version_number, version_data) = match handshake_result {
        HandshakeResult::Accepted(version_number, version_data) => (version_number, version_data),
        HandshakeResult::Refused(refuse_reason) => {
            error!(
                protocols::connection::HANDSHAKE_REFUSED,
                peer = &peer,
                conn_id = conn_id.as_u64(),
                role = role.to_string(),
                reason = format!("{refuse_reason:?}")
            );
            eff.terminate().await;
        }
        HandshakeResult::Query(version_table) => {
            info!(
                protocols::connection::HANDSHAKE_QUERY_REPLY,
                peer = &peer,
                conn_id = conn_id.as_u64(),
                role = role.to_string(),
                version_table = format!("{version_table:?}")
            );
            eff.terminate().await;
        }
    };

    let full_duplex = version_data.is_full_duplex_capable();
    let advertisable = version_data.is_advertisable();
    let n2n_version = version_number;
    let initiator_only_diffusion_mode = version_data.initiator_only_diffusion_mode();
    let peer_sharing = version_data.peer_sharing();
    let stage = eff.me();
    let conn_id = *conn_id;
    let role = *role;

    // Responders stay unregistered until the worker has the bearer row, so the first
    // remote opener is not dropped as an unknown connection.
    let admission = eff
        .call(manager, HANDSHAKE_RECORD_TIMEOUT, move |caller| ManagerMessage::HandshakeComplete {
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
        })
        .await;
    let transient = match admission {
        Some(HandshakeAdmission::Accepted) => false,
        Some(HandshakeAdmission::Transient) => true,
        Some(HandshakeAdmission::Refused) | None => eff.terminate().await,
    };

    let local_use = local_use_for_role(role);
    // A transient inbound already offered initiator-only mode. Do not open initiators
    // even when the peer's own version data was full duplex: the agreed record ORs the flag.
    let run_initiators = !transient && (role == Role::Initiator || full_duplex);
    let run_responders = role == Role::Responder || full_duplex;
    let mut established = Established {
        desired_use: local_use,
        actual_use: MiniProtocolUse::None,
        transient,
        duplex: full_duplex,
        version_number,
        version_data,
        muxer: muxer.clone(),
        handshake,
        keepalive_initiator: None,
        tx_submission_initiator: None,
        chainsync_initiator: None,
        blockfetch_initiator: None,
        peer_sharing_initiator: None,
        chainsync_responder: None,
        blockfetch_responder: None,
        peer_sharing_responder: None,
        stopping: BTreeSet::new(),
        mempool_state: std::marker::PhantomData,
    };

    if run_responders {
        established = register_responders(established, params, &eff).await;
    }
    if run_initiators && local_use > MiniProtocolUse::None {
        established = start_initiators(established, params, &eff).await;
    } else {
        established.actual_use = local_use;
        notify_local_use(&established, params, &eff).await;
    }
    sync_inbound_idle(&mut established, params, &eff).await;
    State::Established(established)
}

fn outbound_in_use<MempoolState>(s: &Established<MempoolState>) -> bool {
    s.keepalive_initiator.is_some()
        || s.peer_sharing_initiator.is_some()
        || s.chainsync_initiator.is_some()
        || s.blockfetch_initiator.is_some()
        || s.tx_submission_initiator.is_some()
}

/// Arm the 5s inbound idle timer only when this node is not running initiators and the
/// resource shows every remote bit clear. Otherwise cancel it.
async fn sync_inbound_idle<MempoolState>(
    s: &mut Established<MempoolState>,
    params: &Params<MempoolState>,
    eff: &Effects<ConnectionMessage>,
) {
    let quiescent = params.role == Role::Responder && !outbound_in_use(s) && !remote_protocols_open(params, eff).await;
    if quiescent {
        eff.set_named_timeout::<InboundIdleTimeout>(ConnectionMessage::InboundIdle).await;
    } else {
        eff.clear_named_timeout::<InboundIdleTimeout>().await;
    }
}

/// `true` when the resource has a remote mini-protocol open on this bearer.
async fn remote_protocols_open<MempoolState>(params: &Params<MempoolState>, eff: &Effects<ConnectionMessage>) -> bool {
    PeerTrack::new(eff).remote_use(params.conn_id).await != MiniProtocolUse::None
}

async fn idle_close<MempoolState>(
    state: State<MempoolState>,
    params: &Params<MempoolState>,
    eff: &Effects<ConnectionMessage>,
) -> Connection<MempoolState>
where
    MempoolState: SerializableMempoolState,
{
    let peer = params.peer;
    warn!(protocols::connection::INBOUND_IDLE, peer, conn_id = params.conn_id.as_u64(), reason = "no_remote_protocol");
    let at = eff.clock().await;
    PeerTrack::new(eff).record_idle_close(peer, at).await;
    if let Err(err) = Network::new(eff).reset(params.conn_id).await {
        error!(protocols::manager::peer::CLOSE_FAILED, peer, error = err.to_string());
    }
    teardown(state, params, eff).await
}

async fn register_responders<MempoolState>(
    mut s: Established<MempoolState>,
    params: &Params<MempoolState>,
    eff: &Effects<ConnectionMessage>,
) -> Established<MempoolState>
where
    MempoolState: SerializableMempoolState,
{
    let Params { peer, conn_id, era_history, mempool_stage, config, .. } = params;
    let died = ConnectionMessage::ChildDied(ChildId::Responder);
    let _ = register_keepalive(Role::Responder, *peer, *conn_id, s.muxer.clone(), eff, died).await;
    let _ = tx_submission::register_tx_submission::<MempoolState>(
        Role::Responder,
        *peer,
        *conn_id,
        s.muxer.clone(),
        eff,
        TxOrigin::Remote(*peer),
        mempool_stage.clone(),
        config.tx_submission_params,
        era_history.clone(),
        ConnectionMessage::ChildDied(ChildId::Responder),
    )
    .await;
    let store = Store::new(eff.clone());
    let upstream = store.get_best_chain_tip().await;
    s.chainsync_responder = Some(
        register_chainsync_responder(
            &s.muxer,
            upstream,
            *peer,
            *conn_id,
            eff,
            ConnectionMessage::ChildDied(ChildId::Responder),
            eff.me(),
        )
        .await,
    );
    s.blockfetch_responder = Some(
        register_blockfetch_responder(
            &s.muxer,
            *peer,
            *conn_id,
            eff,
            ConnectionMessage::ChildDied(ChildId::Responder),
            eff.me(),
        )
        .await,
    );
    if s.version_data.is_advertisable() {
        let own_address = own_share_address(params, eff).await;
        s.peer_sharing_responder = Some(
            register_peer_sharing_responder(
                &s.muxer,
                *peer,
                *conn_id,
                own_address,
                eff,
                ConnectionMessage::ChildDied(ChildId::Responder),
                eff.me(),
            )
            .await,
        );
    }
    s
}

/// Address to put in a share reply for this bearer: the connected socket's IP and the listen port.
///
/// The socket port is ephemeral on an outbound bearer, so it is not used. An unspecified
/// address (a wildcard bind that never became a concrete source) is not shared, nor is an IP of
/// the other address family than the listener's (e.g. the IPv6 source of an outbound bearer while
/// listening on `0.0.0.0`), since nothing listens there. No listener means this node has nothing to
/// advertise.
async fn own_share_address<MempoolState>(
    params: &Params<MempoolState>,
    eff: &Effects<ConnectionMessage>,
) -> Option<std::net::SocketAddr> {
    let listen = params.listen_addr?;
    let local = Network::new(eff).local_addr(params.conn_id).await.ok()?;
    share_address(local, listen)
}

fn share_address(local: std::net::SocketAddr, listen: std::net::SocketAddr) -> Option<std::net::SocketAddr> {
    // An IPv4-mapped source belongs to a dual-stack `[::]` listener, which serves it; advertise it as IPv4.
    if local.ip().is_unspecified() || local.is_ipv4() != listen.is_ipv4() {
        None
    } else {
        Some(std::net::SocketAddr::new(local.ip().to_canonical(), listen.port()))
    }
}

async fn converge_use<MempoolState>(
    mut s: Established<MempoolState>,
    params: &Params<MempoolState>,
    eff: &Effects<ConnectionMessage>,
) -> Established<MempoolState>
where
    MempoolState: SerializableMempoolState,
{
    if !s.stopping.is_empty() {
        return s;
    }
    if s.desired_use < s.actual_use {
        begin_stop(s, params, eff).await
    } else if s.desired_use > s.actual_use && (params.role == Role::Initiator || s.duplex) {
        start_initiators(s, params, eff).await
    } else if s.desired_use != s.actual_use {
        s.actual_use = s.desired_use;
        notify_local_use(&s, params, eff).await;
        s
    } else {
        s
    }
}

async fn begin_stop<MempoolState>(
    mut s: Established<MempoolState>,
    params: &Params<MempoolState>,
    eff: &Effects<ConnectionMessage>,
) -> Established<MempoolState> {
    let drop_diffusion = s.actual_use >= MiniProtocolUse::Diffusion && s.desired_use < MiniProtocolUse::Diffusion;
    let drop_maintenance = s.actual_use >= MiniProtocolUse::Maintenance && s.desired_use < MiniProtocolUse::Maintenance;

    if drop_diffusion {
        if let Some(cs) = &s.chainsync_initiator {
            s.stopping.insert(ChildId::ChainSync);
            eff.send(cs, chainsync::InitiatorMessage::Done).await;
        }
        if let Some(bf) = &s.blockfetch_initiator {
            s.stopping.insert(ChildId::BlockFetch);
            eff.send(bf, BlockFetchMessage::Close).await;
        }
        if let Some(tx) = &s.tx_submission_initiator {
            s.stopping.insert(ChildId::TxSubmission);
            eff.send(tx, tx_submission::InitiatorLocalIn::Close).await;
        }
    }
    if drop_maintenance {
        if let Some(ka) = &s.keepalive_initiator {
            s.stopping.insert(ChildId::KeepAlive);
            eff.send(ka, keepalive::InitiatorMessage::Close).await;
        }
        if let Some(ps) = &s.peer_sharing_initiator {
            s.stopping.insert(ChildId::PeerSharing);
            eff.send(ps, PeerSharingMessage::Close).await;
        }
    }

    if s.stopping.is_empty() {
        s.actual_use = s.desired_use;
        notify_local_use(&s, params, eff).await;
        return s;
    }

    let timeout =
        if drop_diffusion { params.config.diffusion_stop_timeout } else { params.config.maintenance_stop_timeout };
    eff.set_dynamic_timeout::<StopTimeout>(timeout, ConnectionMessage::StopTimeout).await;
    s
}

async fn on_expected_stop<MempoolState>(
    mut s: Established<MempoolState>,
    child: ChildId,
    params: &Params<MempoolState>,
    eff: &Effects<ConnectionMessage>,
) -> Established<MempoolState>
where
    MempoolState: SerializableMempoolState,
{
    s.stopping.remove(&child);
    match child {
        ChildId::ChainSync => {
            s.chainsync_initiator = None;
            notify_chainsync_terminated(params, eff).await;
            mux::install_done_trap(
                &s.muxer,
                PROTO_N2N_CHAIN_SYNC.erase(),
                params.peer,
                eff,
                ConnectionMessage::ChildDied(child),
            )
            .await;
        }
        ChildId::BlockFetch => {
            s.blockfetch_initiator = None;
            mux::install_done_trap(
                &s.muxer,
                PROTO_N2N_BLOCK_FETCH.erase(),
                params.peer,
                eff,
                ConnectionMessage::ChildDied(child),
            )
            .await;
        }
        ChildId::TxSubmission => {
            s.tx_submission_initiator = None;
            mux::install_done_trap(
                &s.muxer,
                PROTO_N2N_TX_SUB.erase(),
                params.peer,
                eff,
                ConnectionMessage::ChildDied(child),
            )
            .await;
        }
        ChildId::KeepAlive => {
            s.keepalive_initiator = None;
            mux::install_done_trap(
                &s.muxer,
                PROTO_N2N_KEEP_ALIVE.erase(),
                params.peer,
                eff,
                ConnectionMessage::ChildDied(child),
            )
            .await;
        }
        ChildId::PeerSharing => {
            s.peer_sharing_initiator = None;
            mux::install_done_trap(
                &s.muxer,
                PROTO_N2N_PEER_SHARE.erase(),
                params.peer,
                eff,
                ConnectionMessage::ChildDied(child),
            )
            .await;
        }
        ChildId::Mux | ChildId::Handshake | ChildId::Responder => {}
    }

    if s.stopping.is_empty() {
        eff.clear_named_timeout::<StopTimeout>().await;
        s.actual_use = s.desired_use;
        notify_local_use(&s, params, eff).await;
        if s.desired_use > MiniProtocolUse::None && (params.role == Role::Initiator || s.duplex) {
            return start_initiators(s, params, eff).await;
        }
        sync_inbound_idle(&mut s, params, eff).await;
    }
    s
}

async fn start_initiators<MempoolState>(
    mut s: Established<MempoolState>,
    params: &Params<MempoolState>,
    eff: &Effects<ConnectionMessage>,
) -> Established<MempoolState>
where
    MempoolState: SerializableMempoolState,
{
    let Params { peer, conn_id, config, pipeline, mempool_stage, era_history, .. } = params;
    if s.desired_use >= MiniProtocolUse::Maintenance {
        if s.keepalive_initiator.is_none() {
            s.keepalive_initiator = register_keepalive(
                Role::Initiator,
                *peer,
                *conn_id,
                s.muxer.clone(),
                eff,
                ConnectionMessage::ChildDied(ChildId::KeepAlive),
            )
            .await;
        }
        if s.peer_sharing_initiator.is_none() && s.version_data.is_advertisable() {
            s.peer_sharing_initiator = Some(
                register_peer_sharing_initiator(
                    &s.muxer,
                    *peer,
                    *conn_id,
                    config.share_request_amount,
                    config.share_request_initial_delay,
                    config.share_request_interval,
                    eff,
                    ConnectionMessage::ChildDied(ChildId::PeerSharing),
                )
                .await,
            );
        }
    }
    if s.desired_use == MiniProtocolUse::Diffusion {
        if s.chainsync_initiator.is_none() {
            s.chainsync_initiator = Some(
                register_chainsync_initiator(
                    &s.muxer,
                    *peer,
                    *conn_id,
                    pipeline.clone(),
                    eff,
                    ConnectionMessage::ChildDied(ChildId::ChainSync),
                )
                .await,
            );
        }
        if s.blockfetch_initiator.is_none() {
            s.blockfetch_initiator = Some(
                register_blockfetch_initiator(
                    &s.muxer,
                    *peer,
                    config.blockfetch_pipeline_n,
                    eff,
                    ConnectionMessage::ChildDied(ChildId::BlockFetch),
                )
                .await,
            );
        }
        if s.tx_submission_initiator.is_none() {
            s.tx_submission_initiator = tx_submission::register_tx_submission::<MempoolState>(
                Role::Initiator,
                *peer,
                *conn_id,
                s.muxer.clone(),
                eff,
                TxOrigin::Remote(*peer),
                mempool_stage.clone(),
                config.tx_submission_params,
                era_history.clone(),
                ConnectionMessage::ChildDied(ChildId::TxSubmission),
            )
            .await;
        }
    }
    s.actual_use = s.desired_use;
    notify_local_use(&s, params, eff).await;
    sync_inbound_idle(&mut s, params, eff).await;
    s
}

async fn notify_local_use<MempoolState>(
    s: &Established<MempoolState>,
    params: &Params<MempoolState>,
    eff: &Effects<ConnectionMessage>,
) {
    if s.transient {
        return;
    }
    let at = eff.clock().await;
    info!(
        protocols::manager::peer::LOCAL_USE_APPLIED,
        peer = params.peer,
        conn_id = params.conn_id.as_u64(),
        local_use = s.actual_use.as_str(),
    );
    PeerTrack::new(eff).record_local_use_applied(params.peer, params.conn_id, s.actual_use, at).await;
}

pub(crate) async fn notify_remote_use<M: amaru_pure_stage::SendData>(
    eff: &Effects<M>,
    notify: &Option<StageRef<ConnectionMessage>>,
    remote_use: Option<MiniProtocolUse>,
) {
    if let (Some(stage), Some(_)) = (notify, remote_use) {
        eff.send(stage, ConnectionMessage::RemoteUse).await;
    }
}

pub fn register_deserializers<MempoolState>() -> DeserializerGuards
where
    MempoolState: SerializableMempoolState,
{
    vec![
        register_data_deserializer::<(ConnectionId, StageRef<mux::MuxMessage>, Role)>().boxed(),
        register_data_deserializer::<Connection<MempoolState>>().boxed(),
        register_data_deserializer::<ConnectionMessage>().boxed(),
        register_data_deserializer::<HandshakeAdmission>().boxed(),
    ]
}

#[cfg(test)]
mod tests {
    use amaru_kernel::PREPROD_ERA_HISTORY;
    use amaru_ouroboros::PeerTracking;
    use amaru_pure_stage::{
        Effect, StageGraph,
        simulation::{Blocked, Run, SimulationBuilder, running::OverrideResult},
    };
    use tokio::runtime::Runtime;

    use super::*;
    use crate::protocol_messages::version_data::PeerSharing;

    #[test]
    fn share_address_only_advertises_the_listener_family() {
        let addr = |s: &str| s.parse::<std::net::SocketAddr>().unwrap();
        let v4_listen = addr("0.0.0.0:3001");
        let v6_listen = addr("[::]:3001");
        // The bearer's source IP with the listen port, not the bearer's own port.
        assert_eq!(share_address(addr("203.0.113.7:40000"), v4_listen), Some(addr("203.0.113.7:3001")));
        assert_eq!(share_address(addr("[2001:db8::7]:40000"), v6_listen), Some(addr("[2001:db8::7]:3001")));
        // Nothing listens on an IP of the other family.
        assert_eq!(share_address(addr("[2001:db8::7]:40000"), v4_listen), None);
        assert_eq!(share_address(addr("203.0.113.7:40000"), v6_listen), None);
        assert_eq!(share_address(addr("0.0.0.0:40000"), v4_listen), None);
        // An IPv4 client of a dual-stack listener is advertised as IPv4.
        assert_eq!(share_address(addr("[::ffff:203.0.113.7]:40000"), v6_listen), Some(addr("203.0.113.7:3001")));
    }

    #[test]
    fn test_fetch_blocks_in_initial_state_reschedules() {
        fetch_blocks_in_disconnected_state_reschedules(State::Initial);
    }

    #[test]
    fn test_fetch_blocks_in_handshake_state_reschedules() {
        let handshake_state = State::Handshake { muxer: StageRef::blackhole(), handshake: StageRef::blackhole() };
        fetch_blocks_in_disconnected_state_reschedules(handshake_state);
    }

    #[test]
    fn test_new_tip_in_initial_state_reschedules() {
        new_tip_in_disconnected_state_reschedules(State::Initial);
    }

    #[test]
    fn test_new_tip_in_handshake_state_reschedules() {
        let handshake_state = State::Handshake { muxer: StageRef::blackhole(), handshake: StageRef::blackhole() };
        new_tip_in_disconnected_state_reschedules(handshake_state);
    }

    fn fetch_blocks_in_disconnected_state_reschedules(connection_state: State) {
        assert_message_reschedules_in_disconnected_state(connection_state, |network| {
            let (blocks_output, _rx) = network.output::<Blocks>("blocks_output", 10);
            ConnectionMessage::FetchBlocks { from: Point::Origin, through: Point::Origin, id: 0, cr: blocks_output }
        });
    }

    fn new_tip_in_disconnected_state_reschedules(connection_state: State) {
        assert_message_reschedules_in_disconnected_state(connection_state, |_| {
            ConnectionMessage::new_tip(Point::Origin)
        });
    }

    fn assert_message_reschedules_in_disconnected_state(
        connection_state: State,
        make_msg: impl FnOnce(&mut SimulationBuilder) -> ConnectionMessage,
    ) {
        let mut network = SimulationBuilder::default();

        let connection_stage = network.stage("connection", stage);
        let connection_stage = network.wire_up(connection_stage, test_connection(connection_state.clone()));

        let msg = make_msg(&mut network);
        network.preload(&connection_stage, [msg]).unwrap();

        let rt = Runtime::new().unwrap();
        let mut running = network.run(rt.handle());
        let start_time = running.now();

        let stage_name = connection_stage.name().clone();
        running.breakpoint(
            "schedule",
            move |eff| matches!(eff, Effect::Schedule { at_stage, .. } if *at_stage == stage_name),
        );

        running.run(Run::skip_wakeups()).assert_breakpoint("schedule");

        let reconnect_delay = ManagerConfig::default().reconnect_delay;
        {
            let hit = running.breakpoint_effect();
            let Effect::Schedule { id, .. } = hit.effect() else {
                panic!("Expected Schedule effect, got {:?}", hit.effect());
            };
            let delay = id.time().checked_since(start_time).unwrap();
            assert!(delay >= reconnect_delay);
        }

        running.clear_breakpoint("schedule");
        running.run(Run::default()).assert_sleeping();

        // Verify state remains the same
        let state = running.get_state(&connection_stage).unwrap();
        assert_eq!(state.state, connection_state);
    }

    #[test]
    fn mux_is_created_with_the_burst_mailbox() {
        let mut network = SimulationBuilder::default();
        let connection = network.stage("connection", stage);
        let connection = network.wire_up(connection, test_connection(State::Initial));
        let rt = Runtime::new().unwrap();
        let mut running = network.run(rt.handle());
        running.breakpoint(
            "mux-wire",
            |eff| matches!(eff, Effect::WireStage { name, .. } if name.as_str().starts_with("mux")),
        );
        running.enqueue_msg(&connection, [ConnectionMessage::Initialize]);
        running.run(Run::default()).assert_breakpoint("mux-wire");
        let hit = running.breakpoint_effect();
        let Effect::WireStage { mailbox_size, .. } = hit.effect() else {
            panic!("expected the mux to be wired");
        };
        assert_eq!(mux::MUX_MAILBOX_SIZE, 24);
        assert_eq!(*mailbox_size, mux::MUX_MAILBOX_SIZE);
    }

    #[test]
    fn transient_inbound_offers_initiator_only() {
        let mut network = SimulationBuilder::default();
        let connection = network.stage("connection", stage::<()>);
        let connection = network.wire_up(
            connection,
            Connection::new(
                Peer::for_test(3009),
                ConnectionId::initial(),
                Role::Responder,
                true,
                ManagerConfig::default(),
                NetworkMagic::PREPROD,
                StageRef::blackhole(),
                Arc::new(PREPROD_ERA_HISTORY.clone()),
                StageRef::blackhole(),
                StageRef::blackhole(),
                None,
            ),
        );
        let rt = Runtime::new().unwrap();
        let mut running = network.run(rt.handle());
        running.breakpoint(
            "handshake-wire",
            |eff| matches!(eff, Effect::WireStage { name, .. } if name.as_str().starts_with("handshake")),
        );
        running.enqueue_msg(&connection, [ConnectionMessage::Initialize]);
        running.run(Run::default()).assert_breakpoint("handshake-wire");
        let hit = running.breakpoint_effect();
        let Effect::WireStage { initial_state, .. } = hit.effect() else {
            panic!("expected the handshake stage to be wired");
        };
        let responder =
            initial_state.cast_ref::<crate::handshake::HandshakeResponder>().expect("handshake responder state");
        assert!(responder.offers_initiator_only());
    }

    /// An established duplex bearer promoted to maintenance starts keep-alive and, when the
    /// peer is advertisable, the peer-sharing initiator. That holds for an inbound bearer as
    /// well as an outbound one. Block-fetch and tx-submission stay off until diffusion.
    #[test]
    fn maintenance_starts_peer_sharing_on_an_advertisable_bearer() {
        for role in [Role::Initiator, Role::Responder] {
            let established = promote(role, true, MiniProtocolUse::Maintenance);
            assert!(established.keepalive_initiator.is_some(), "{role:?} keep-alive");
            assert!(established.peer_sharing_initiator.is_some(), "{role:?} peer-sharing");
            assert!(established.chainsync_initiator.is_none(), "{role:?} chain-sync");
            assert!(established.blockfetch_initiator.is_none(), "{role:?} block-fetch");
            assert!(established.tx_submission_initiator.is_none(), "{role:?} tx-submission");
            assert_eq!(established.actual_use, MiniProtocolUse::Maintenance);
        }
    }

    #[test]
    fn maintenance_skips_peer_sharing_when_the_peer_is_not_advertisable() {
        let established = promote(Role::Responder, false, MiniProtocolUse::Maintenance);
        assert!(established.keepalive_initiator.is_some());
        assert!(established.peer_sharing_initiator.is_none());
        assert_eq!(established.actual_use, MiniProtocolUse::Maintenance);
    }

    #[test]
    fn inbound_idle_closes_a_quiescent_responder() {
        let mut network = SimulationBuilder::default();
        let recorder = std::sync::Arc::new(crate::peer_tracking::InMemoryPeerTracking::new());
        network.resources().put::<amaru_ouroboros::PeerTrackingResource>(recorder.clone());
        let connection = network.stage("connection", stage);
        let connection = network.wire_up(connection, established_connection(Role::Responder, false));
        network.preload(&connection, [ConnectionMessage::InboundIdle]).unwrap();
        let rt = Runtime::new().unwrap();
        let mut running = network.run(rt.handle());
        running.override_external_effect::<crate::network_effects::ResetEffect>(usize::MAX, |_| {
            OverrideResult::handled(Ok(()))
        });
        running.run(Run::skip_wakeups()).assert_terminated(connection.name());
        assert_eq!(recorder.idle_closes().len(), 1);
    }

    #[test]
    fn an_active_responder_ignores_inbound_idle() {
        let mut network = SimulationBuilder::default();
        let rt = Runtime::new().unwrap();
        let recorder = std::sync::Arc::new(crate::peer_tracking::InMemoryPeerTracking::new());
        note_chainsync(&recorder, &rt, true);
        network.resources().put::<amaru_ouroboros::PeerTrackingResource>(recorder);
        let connection = network.stage("connection", stage);
        let connection = network.wire_up(connection, established_connection(Role::Responder, false));
        network.preload(&connection, [ConnectionMessage::RemoteUse, ConnectionMessage::InboundIdle]).unwrap();
        let mut running = network.run(rt.handle());
        match running.run(Run::skip_wakeups()) {
            Blocked::Idle | Blocked::Sleeping { .. } => {}
            blocked @ (Blocked::Deadlock(_)
            | Blocked::Breakpoint(_)
            | Blocked::Busy { .. }
            | Blocked::Terminated(_)) => panic!("idle must not close an active responder: {blocked:?}"),
        }
        let state = running.get_state(&connection).expect("still running");
        assert!(matches!(state.state, State::Established(_)));
    }

    #[test]
    fn the_last_finished_responder_rearms_inbound_idle() {
        let mut network = SimulationBuilder::default();
        let rt = Runtime::new().unwrap();
        let recorder = std::sync::Arc::new(crate::peer_tracking::InMemoryPeerTracking::new());
        note_chainsync(&recorder, &rt, true);
        network.resources().put::<amaru_ouroboros::PeerTrackingResource>(recorder.clone());
        let connection = network.stage("connection", stage);
        let connection = network.wire_up(connection, established_connection(Role::Responder, false));
        network.preload(&connection, [ConnectionMessage::RemoteUse]).unwrap();
        let mut running = network.run(rt.handle());
        running.run(Run::default()).assert_idle();
        note_chainsync(&recorder, &rt, false);
        running.enqueue_msg(&connection, [ConnectionMessage::RemoteUse]);
        running.run(Run::default()).assert_sleeping();
    }

    /// Record the test bearer's chain-sync bit, or clear it.
    fn note_chainsync(recorder: &crate::peer_tracking::InMemoryPeerTracking, rt: &Runtime, active: bool) {
        let peer = Peer::for_test(3009);
        let conn_id = ConnectionId::initial();
        let at = amaru_ouroboros::ObservedAt::new(std::time::Duration::ZERO, std::time::Duration::ZERO);
        if active {
            rt.block_on(recorder.record_connection_established(
                amaru_ouroboros::ConnectionRecord {
                    peer,
                    conn_id,
                    direction: amaru_ouroboros::ConnectionDirection::Inbound,
                    full_duplex: false,
                    advertisable: false,
                    local_use: MiniProtocolUse::None,
                    remote_initiators: amaru_ouroboros::RemoteInitiators::default(),
                    established_at: at,
                },
                at,
            ));
        }
        rt.block_on(recorder.record_remote_use(peer, conn_id, amaru_ouroboros::RemoteProtocol::ChainSync, active, at));
    }

    /// A bearer above the soft limit still moves its own use, and does not write that use
    /// to peer tracking. A bearer below the limit does.
    #[test]
    fn applied_local_use_is_recorded_only_below_the_soft_limit() {
        assert_eq!(applied_local_use(false), vec![MiniProtocolUse::Maintenance]);
        assert!(applied_local_use(true).is_empty());
    }

    fn applied_local_use(transient: bool) -> Vec<MiniProtocolUse> {
        let tracking = std::sync::Arc::new(crate::peer_tracking::InMemoryPeerTracking::new());
        let mut network = SimulationBuilder::default();
        network.resources().put::<amaru_ouroboros::PeerTrackingResource>(tracking.clone());
        let connection = network.stage("connection", stage);
        let connection = network.wire_up(connection, bearer(Role::Responder, false, false, transient));
        network.preload(&connection, [ConnectionMessage::SetLocalUse(MiniProtocolUse::Maintenance)]).unwrap();
        let rt = Runtime::new().unwrap();
        let mut running = network.run(rt.handle());
        match running.run(Run::default()) {
            Blocked::Idle | Blocked::Sleeping { .. } => {}
            blocked @ (Blocked::Deadlock(_)
            | Blocked::Breakpoint(_)
            | Blocked::Busy { .. }
            | Blocked::Terminated(_)) => {
                panic!("local use did not settle: {blocked:?}");
            }
        }
        let state = running.get_state(&connection).expect("connection still running").state.clone();
        let State::Established(established) = state else {
            panic!("connection left the established state");
        };
        assert_eq!(established.actual_use, MiniProtocolUse::Maintenance);
        assert_eq!(established.transient, transient);
        tracking.local_uses().into_iter().map(|(_, _, local_use, _)| local_use).collect()
    }

    #[test]
    fn demotion_to_maintenance_reports_the_end_of_chainsync() {
        let mut network = SimulationBuilder::default();
        network.resources().put::<amaru_ouroboros::PeerTrackingResource>(std::sync::Arc::new(
            crate::peer_tracking::InMemoryPeerTracking::new(),
        ));
        let (pipeline, mut sent) = network.output::<ChainSyncInitiatorMsg>("pipeline", 10);

        let mut demoted = established_connection(Role::Initiator, false);
        demoted.params.pipeline = pipeline;
        let State::Established(established) = &mut demoted.state else {
            panic!("expected an established connection");
        };
        established.desired_use = MiniProtocolUse::Diffusion;
        established.actual_use = MiniProtocolUse::Diffusion;
        established.chainsync_initiator = Some(StageRef::blackhole());
        let (peer, conn_id) = (demoted.params.peer, demoted.params.conn_id);

        let connection = network.stage("connection", stage);
        let connection = network.wire_up(connection, demoted);
        network
            .preload(
                &connection,
                [
                    ConnectionMessage::SetLocalUse(MiniProtocolUse::Maintenance),
                    ConnectionMessage::ChildDied(ChildId::ChainSync),
                ],
            )
            .unwrap();
        let rt = Runtime::new().unwrap();
        let mut running = network.run(rt.handle());
        running.run(Run::skip_wakeups());

        let state = running.get_state(&connection).expect("a demoted connection stays open");
        let State::Established(established) = &state.state else {
            panic!("connection left the established state");
        };
        assert_eq!(established.actual_use, MiniProtocolUse::Maintenance);

        let sent: Vec<_> = sent.drain().map(|msg| (msg.peer, msg.conn_id, msg.msg)).collect();
        assert_eq!(sent, vec![(peer, conn_id, InitiatorResult::Terminated)]);
    }

    fn promote(role: Role, advertisable: bool, desired: MiniProtocolUse) -> Established {
        let mut network = SimulationBuilder::default();
        network.resources().put::<amaru_ouroboros::PeerTrackingResource>(std::sync::Arc::new(
            crate::peer_tracking::InMemoryPeerTracking::new(),
        ));
        let connection = network.stage("connection", stage);
        let connection = network.wire_up(connection, established_connection(role, advertisable));
        network.preload(&connection, [ConnectionMessage::SetLocalUse(desired)]).unwrap();
        let rt = Runtime::new().unwrap();
        let mut running = network.run(rt.handle());
        match running.run(Run::default()) {
            Blocked::Idle | Blocked::Sleeping { .. } => {}
            blocked @ (Blocked::Deadlock(_)
            | Blocked::Breakpoint(_)
            | Blocked::Busy { .. }
            | Blocked::Terminated(_)) => {
                panic!("promotion did not settle: {blocked:?}");
            }
        }
        let state = running.get_state(&connection).expect("connection still running").state.clone();
        let State::Established(established) = state else {
            panic!("connection left the established state");
        };
        established
    }

    fn established_connection(role: Role, advertisable: bool) -> Connection {
        bearer(role, advertisable, true, false)
    }

    fn bearer(role: Role, advertisable: bool, duplex: bool, transient: bool) -> Connection {
        let version_data = VersionData::new(
            NetworkMagic::PREPROD,
            false,
            if advertisable { PeerSharing::Enabled } else { PeerSharing::Disabled },
            false,
        );
        Connection {
            params: Params {
                peer: Peer::for_test(3009),
                conn_id: ConnectionId::initial(),
                role,
                initiator_only: false,
                config: ManagerConfig::default(),
                magic: NetworkMagic::PREPROD,
                pipeline: StageRef::blackhole(),
                era_history: Arc::new(PREPROD_ERA_HISTORY.clone()),
                mempool_stage: StageRef::blackhole(),
                manager: StageRef::blackhole(),
                listen_addr: None,
                mempool_state: std::marker::PhantomData,
            },
            state: State::Established(Established {
                desired_use: MiniProtocolUse::None,
                actual_use: MiniProtocolUse::None,
                transient,
                duplex,
                version_number: VersionNumber::new(14),
                version_data,
                muxer: StageRef::blackhole(),
                handshake: StageRef::blackhole(),
                keepalive_initiator: None,
                tx_submission_initiator: None,
                chainsync_initiator: None,
                blockfetch_initiator: None,
                peer_sharing_initiator: None,
                chainsync_responder: None,
                blockfetch_responder: None,
                peer_sharing_responder: None,
                stopping: BTreeSet::new(),
                mempool_state: std::marker::PhantomData,
            }),
        }
    }

    // HELPERS

    fn test_connection(state: State) -> Connection {
        Connection {
            params: Params {
                peer: Peer::for_test(3009),
                conn_id: ConnectionId::initial(),
                role: Role::Initiator,
                initiator_only: false,
                config: ManagerConfig::default(),
                magic: NetworkMagic::PREPROD,
                pipeline: StageRef::blackhole(),
                era_history: Arc::new(PREPROD_ERA_HISTORY.clone()),
                mempool_stage: StageRef::blackhole(),
                manager: StageRef::blackhole(),
                listen_addr: None,
                mempool_state: std::marker::PhantomData,
            },
            state,
        }
    }
}
