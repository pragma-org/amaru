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

//! Peer map owned by the performance worker: claims, quality, reputation, and source pools.

mod claims;
mod connections;
mod peer_mix;
mod quality;
mod record;
mod reputation;
mod retention;
mod select_outbound;
mod select_share;
mod sources;
mod view;

use std::collections::{BTreeMap, BTreeSet};

use amaru_kernel::{HeaderHash, Peer, PeerCandidate};
use amaru_ouroboros::{ConnectionDirection, ConnectionId, PeerResolutions};
use amaru_pure_stage::Instant;
pub use claims::{BlockClaim, ClaimKind, FetchPeerSet, PeerSnapshot, SelectPeersParams};
use claims::{ClaimMeta, ParentInfo};
pub(crate) use connections::instant_of;
pub use connections::{SHARE_REQUEST_WINDOW, ShareRequestRecord};
pub use peer_mix::{
    DEFAULT_MALUS_HALF_LIFE, DEFAULT_PEERS_MIX, MixEntry, PeerMix, PeerMixParseError, PeerSource,
    STATIC_MALUS_HALF_LIFE,
};
pub use quality::{ChurnInput, ChurnRank, PeerScores, rank_churn};
use record::PeerState;
pub use reputation::{
    ADVERSARIAL_IMPULSE, CONNECT_FAIL_IMPULSE, DEFAULT_PEER_MALUS_HALF_LIFE, PeerShareFlags, SHARE_MALUS_THRESHOLD,
    UNINTERESTING_IMPULSE, malus_at,
};
pub use retention::{
    BAN_STUB_GRACE, EVICTION_BATCH, EvictBatch, PEER_RECORD_CAP, PEER_RECORD_RETENTION, PEER_SOCKET_RETENTION,
    SHARED_PEERS_CAP,
};
pub use select_outbound::{
    NEVER_CONNECTED_BONUS, OutboundInputs, OutboundPick, SelectOutboundParams, SelectUsing, select_outbound_from,
};
pub use select_share::SHARE_POLICY_MAX;
pub(crate) use select_share::{ShareCandidate, sample_share_peers, share_reply_seed};
pub use sources::{SharedIngestResult, SourceCounts};
pub use view::{DialOutcome, PeerView, UninterestingMark, ViewConnection};

/// Handshake facts for one socket.
#[derive(Debug, Clone)]
pub(super) struct SocketShare {
    pub(super) advertisable: bool,
    /// Candidate the last handshake of this socket was attributed to.
    pub(super) candidate: PeerCandidate,
}

/// Peer performance map (availability + scores + source pools). Owned by the performance worker.
///
/// Observations of a socket are stored on the attributed candidate: the dial candidate of an
/// outbound bearer, or the socket of an inbound one. A socket with no recorded dial is its own
/// candidate.
#[derive(Debug, Default)]
pub struct PeerPerformance {
    /// header tree link edges
    parents: BTreeMap<HeaderHash, ParentInfo>,
    /// announcements and deliveries by peer, per hash
    direct: BTreeMap<HeaderHash, BTreeMap<PeerCandidate, ClaimMeta>>,
    /// announcements by peer, with EWMA scores and tip claims
    peers: BTreeMap<PeerCandidate, PeerState>,
    /// Admin mix formula (floors, weights, per-source malus half-lives).
    peer_mix: PeerMix,
    static_peers: BTreeSet<PeerCandidate>,
    shared_peers: BTreeSet<PeerCandidate>,
    snapshot_candidates: BTreeSet<PeerCandidate>,
    ledger_candidates: BTreeSet<PeerCandidate>,
    /// Resolutions reader. `None` until [`Self::bind_resolutions`]. This map does not read it.
    resolutions: Option<PeerResolutions>,
    /// Outbound socket to the candidate its dial was for.
    dial_sources: BTreeMap<Peer, PeerCandidate>,
    /// Successful handshake and share willingness, keyed by the socket that connected.
    share_facts: BTreeMap<Peer, SocketShare>,
    /// Established bearers. Absent after close.
    connections: BTreeMap<ConnectionId, connections::LiveConnection>,
    /// Only the latest close for each socket is kept; an earlier close is replaced.
    last_close: BTreeMap<Peer, connections::CloseRecord>,
    /// Latest outbound dial that failed before handshake.
    last_connect_failure: BTreeMap<Peer, amaru_ouroboros::ObservedAt>,
    /// Latest share-reply ingest, including a repeat that added nothing.
    last_shared_at: BTreeMap<PeerCandidate, amaru_ouroboros::ObservedAt>,
    /// Share requests this node has answered. One bounded row per peer.
    share_requests: BTreeMap<PeerCandidate, connections::ShareRequests>,
    /// Latest intersection-not-found mark per socket. Dropped when that bearer is gone.
    uninteresting: BTreeMap<Peer, connections::UninterestingRecord>,
    /// Inbound idle closes. Kept after the bearer is gone.
    idle_closes: BTreeMap<Peer, u64>,
    /// Sockets with no live bearer, and the instant that idle period began.
    retiring: BTreeMap<Peer, Instant>,
    /// Latest observation instant. It only moves forward. See `retention`.
    activity: BTreeMap<PeerCandidate, Instant>,
    /// Oldest activity first. Eviction reads a bounded prefix.
    activity_order: BTreeSet<(Instant, PeerCandidate)>,
    /// Exclusive lower bound of the next record scan. `None` starts at the oldest entry.
    activity_cursor: Option<(Instant, PeerCandidate)>,
    /// When a shared address was first learned. A repeat ingest does not move it.
    shared_learned: BTreeMap<PeerCandidate, Instant>,
    /// Oldest learned instant first.
    shared_order: BTreeSet<(Instant, PeerCandidate)>,
    /// Exclusive lower bound of the next shared-candidate scan.
    shared_cursor: Option<(Instant, PeerCandidate)>,
    /// Hashes each peer claims, so dropping one peer does not scan every hash.
    claim_index: BTreeMap<PeerCandidate, BTreeSet<HeaderHash>>,
    /// Advances on a lifecycle write, a ledger-candidate replacement, a share ingest that adds
    /// candidates, or an intersection-not-found mark.
    generation: u64,
}

impl PeerPerformance {
    pub(super) fn bump_generation(&mut self) {
        self.generation = self.generation.saturating_add(1);
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn new() -> Self {
        Self::default()
    }

    /// Bootstrap candidate pools and the admin mix.
    ///
    /// All four sources are [`PeerCandidate`] sets. Host/SRV names stay in the pool.
    pub fn with_sources(
        static_peers: BTreeSet<PeerCandidate>,
        snapshot_candidates: BTreeSet<PeerCandidate>,
        ledger_candidates: BTreeSet<PeerCandidate>,
        peer_mix: PeerMix,
    ) -> Self {
        Self { static_peers, snapshot_candidates, ledger_candidates, peer_mix, ..Self::default() }
    }

    /// Store the resolutions reader. This map does not consult it.
    pub(crate) fn bind_resolutions(&mut self, resolutions: PeerResolutions) {
        self.resolutions = Some(resolutions);
    }

    /// Candidate that owns observations of `peer`.
    ///
    /// Inbound yields the socket. Otherwise the recorded dial candidate, or the socket when no
    /// dial is recorded. A connection-scoped event uses that bearer's direction. With no
    /// connection id, the socket is inbound when any live bearer of it is inbound.
    pub(super) fn attribute_peer(&self, peer: Peer, conn_id: Option<ConnectionId>) -> PeerCandidate {
        let inbound = match conn_id.and_then(|id| self.connections.get(&id)) {
            Some(live) => live.record.direction == ConnectionDirection::Inbound,
            None => self
                .connections
                .values()
                .any(|live| live.record.peer == peer && live.record.direction == ConnectionDirection::Inbound),
        };
        if inbound {
            // NOTE: an inbound socket may also be looked up in the resolution map in the future, in case the remote socket uses the listen port.
            // NOTE: direction wins over dial_sources so that the owner of a DNS name or ledger pool registration cannot steal observations by adding some socket address.
            return PeerCandidate::Socket(peer);
        }
        self.dial_sources.get(&peer).cloned().unwrap_or(PeerCandidate::Socket(peer))
    }

    /// Attributed candidate for `peer`. A name is returned unchanged.
    pub(super) fn observation_candidate(&self, peer: &PeerCandidate) -> PeerCandidate {
        match peer.as_peer() {
            Some(socket) => self.attribute_peer(socket, None),
            None => peer.clone(),
        }
    }

    /// Socket of `candidate`. A name yields the live bearer attributed to it, or `None`.
    pub(super) fn socket_of(&self, candidate: &PeerCandidate) -> Option<Peer> {
        if let Some(peer) = candidate.as_peer() {
            return Some(peer);
        }
        self.connections.values().find_map(|live| {
            (self.attribute_peer(live.record.peer, Some(live.record.conn_id)) == *candidate).then_some(live.record.peer)
        })
    }

    pub(super) fn socket_is_live(&self, peer: Peer) -> bool {
        self.connections.values().any(|live| live.record.peer == peer)
    }

    /// Remember that `peer` has no live bearer. A later idle sweep uses this instant.
    pub(super) fn note_socket_idle(&mut self, peer: Peer, at: Instant) {
        if !self.socket_is_live(peer) {
            self.retiring.insert(peer, at);
        }
    }

    /// A live bearer or a new dial cancels retirement of `peer`.
    pub(super) fn clear_socket_retirement(&mut self, peer: Peer) {
        self.retiring.remove(&peer);
    }

    /// True while `peer` is live, or its last connection ended less than [`PEER_SOCKET_RETENTION`] ago.
    pub(super) fn socket_share_window_open(&self, peer: Peer, now: Instant) -> bool {
        self.retiring.get(&peer).is_none_or(|at| now.saturating_since(*at) < PEER_SOCKET_RETENTION)
    }
}
