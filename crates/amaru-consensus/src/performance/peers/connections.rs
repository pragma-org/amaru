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

//! Live bearers and the other population facts the peer-tracking methods record.
//!
//! Claim clearing on the last close uses the existing availability clear: scores (including the
//! keep-alive summary), reputation, and the share-request row stay; tips go. An adversarial mark
//! clears scores and that share-request row.

use std::{collections::BTreeSet, net::SocketAddr, time::Duration};

use amaru_kernel::{Peer, PeerCandidate};
use amaru_ouroboros::{CloseReason, ConnectionId, ConnectionRecord, MiniProtocolUse, ObservedAt, RemoteProtocol};
use amaru_pure_stage::Instant;

use super::{PEER_RECORD_CAP, PeerPerformance};

#[derive(Debug)]
pub(super) struct LiveConnection {
    pub(super) record: ConnectionRecord,
    pub(super) use_applied_at: Option<ObservedAt>,
}

#[derive(Debug)]
pub(super) struct CloseRecord {
    pub(super) conn_id: ConnectionId,
    pub(super) reason: CloseReason,
    pub(super) at: ObservedAt,
    /// The bearer had an intersection-not-found mark for this connection when it closed.
    pub(super) uninteresting: bool,
}

/// Width of one share-request rate window. Two windows are kept: the current one and the previous.
pub const SHARE_REQUEST_WINDOW: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub(super) struct ShareRequests {
    pub(super) count: u32,
    pub(super) last_amount: u8,
    pub(super) last_at: ObservedAt,
    pub(super) window_start: ObservedAt,
    pub(super) current_window: u32,
    pub(super) previous_window: u32,
}

/// Copy of one peer's served share requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShareRequestRecord {
    pub count: u32,
    pub last_amount: u8,
    pub last_at: ObservedAt,
    pub window_start: ObservedAt,
    pub current_window: u32,
    pub previous_window: u32,
}

/// Latest intersection-not-found mark for one peer.
#[derive(Debug)]
pub(super) struct UninterestingRecord {
    pub(super) conn_id: ConnectionId,
    pub(super) generation: u64,
}

pub(crate) fn instant_of(at: ObservedAt) -> Instant {
    Instant::at_offset(at.elapsed, at.global_epoch_offset)
}

fn roll_share_window(entry: &mut ShareRequests, at: ObservedAt) {
    let elapsed = at.elapsed.saturating_sub(entry.window_start.elapsed);
    if elapsed < SHARE_REQUEST_WINDOW {
        entry.current_window = entry.current_window.saturating_add(1);
        return;
    }
    let windows = u32::try_from(elapsed.as_nanos() / SHARE_REQUEST_WINDOW.as_nanos()).unwrap_or(u32::MAX);
    entry.previous_window = if windows == 1 { entry.current_window } else { 0 };
    entry.current_window = 1;
    let advance = SHARE_REQUEST_WINDOW.saturating_mul(windows);
    entry.window_start =
        ObservedAt::new(entry.window_start.elapsed.saturating_add(advance), entry.window_start.global_epoch_offset);
}

impl PeerPerformance {
    pub fn record_connection_established(&mut self, conn: ConnectionRecord, at: ObservedAt) {
        let socket = conn.peer;
        let conn_id = conn.conn_id;
        let advertisable = conn.advertisable;
        self.connections.insert(conn_id, LiveConnection { record: conn, use_applied_at: None });
        self.clear_socket_retirement(socket);
        let peer = self.attribute_peer(socket, Some(conn_id));
        self.share_facts.insert(socket, super::SocketShare { advertisable, candidate: peer.clone() });
        self.record_advertisability(&peer, advertisable, instant_of(at));
        self.note_activity(&peer, instant_of(at));
        self.bump_generation();
    }

    /// Forget a bearer this map recorded for `peer`.
    ///
    /// A name, an unknown id, or a different peer than the one stored under that id, changes
    /// nothing. The last remaining bearer of the attributed candidate clears claims.
    pub fn record_connection_closed(
        &mut self,
        peer: &PeerCandidate,
        conn_id: ConnectionId,
        reason: CloseReason,
        at: ObservedAt,
    ) {
        let Some(live) = self.connections.get(&conn_id) else {
            return;
        };
        let Some(socket) = peer.as_peer() else {
            return;
        };
        if live.record.peer != socket {
            return;
        }
        let candidate = self.attribute_peer(socket, Some(conn_id));
        // Captured before the mark is dropped with the bearer. The next view would otherwise
        // look like an ordinary close, and selection would dial the peer again immediately.
        let uninteresting = self.uninteresting.get(&socket).is_some_and(|mark| mark.conn_id == conn_id);
        self.connections.remove(&conn_id);
        self.last_close.insert(socket, CloseRecord { conn_id, reason, at, uninteresting });
        self.note_activity(&candidate, instant_of(at));
        let still_live = self
            .connections
            .values()
            .any(|live| self.attribute_peer(live.record.peer, Some(live.record.conn_id)) == candidate);
        if !still_live {
            self.clear_availability(&candidate);
        }
        self.drop_uninteresting_if_bearer_gone(socket);
        self.note_socket_idle(socket, instant_of(at));
        self.bump_generation();
    }

    /// Record a failed outbound dial of `peer`. A name changes nothing.
    pub fn record_connect_failed(&mut self, peer: &PeerCandidate, at: ObservedAt) {
        let Some(socket) = peer.as_peer() else {
            return;
        };
        let candidate = self.attribute_peer(socket, None);
        self.last_connect_failure.insert(socket, at);
        // `record_connection_failure` bumps the generation.
        self.record_connection_failure(&candidate, instant_of(at));
        self.note_socket_idle(socket, instant_of(at));
    }

    /// Record the local use applied on `conn_id`. A name, an unknown id, or a mismatched peer
    /// changes nothing.
    pub fn record_local_use_applied(
        &mut self,
        peer: &PeerCandidate,
        conn_id: ConnectionId,
        local_use: MiniProtocolUse,
        at: ObservedAt,
    ) {
        let Some(socket) = peer.as_peer() else {
            return;
        };
        {
            let Some(live) = self.connections.get_mut(&conn_id) else {
                return;
            };
            if live.record.peer != socket {
                return;
            }
            live.record.local_use = local_use;
            live.use_applied_at = Some(at);
        }
        let candidate = self.attribute_peer(socket, Some(conn_id));
        self.note_activity(&candidate, instant_of(at));
        self.bump_generation();
    }

    /// Derived remote temperature. Unknown bearers are [`MiniProtocolUse::None`].
    pub fn remote_use(&self, conn_id: ConnectionId) -> MiniProtocolUse {
        self.connections
            .get(&conn_id)
            .map(|live| live.record.remote_initiators.derived())
            .unwrap_or(MiniProtocolUse::None)
    }

    /// Bearers the manager may ask for blocks: applied local use is diffusion.
    pub fn may_initiate(&self) -> BTreeSet<ConnectionId> {
        self.connections
            .iter()
            .filter(|(_, live)| live.record.local_use == MiniProtocolUse::Diffusion)
            .map(|(conn_id, _)| *conn_id)
            .collect()
    }

    /// Returns the new derived temperature when it changed.
    ///
    /// A bit flip that leaves the temperature in place refreshes activity and does not move
    /// the generation. A name, an unknown id, or a mismatched peer returns `None` and changes
    /// nothing.
    pub fn record_remote_use(
        &mut self,
        peer: &PeerCandidate,
        conn_id: ConnectionId,
        protocol: RemoteProtocol,
        active: bool,
        at: ObservedAt,
    ) -> Option<MiniProtocolUse> {
        let socket = peer.as_peer()?;
        let (prev, next) = {
            let live = self.connections.get_mut(&conn_id)?;
            if live.record.peer != socket {
                return None;
            }
            let prev = live.record.remote_initiators.derived();
            if !live.record.remote_initiators.set(protocol, active) {
                return None;
            }
            (prev, live.record.remote_initiators.derived())
        };
        let candidate = self.attribute_peer(socket, Some(conn_id));
        self.note_activity(&candidate, instant_of(at));
        if prev != next {
            self.bump_generation();
        }
        (prev != next).then_some(next)
    }

    pub fn record_keepalive_sample(&mut self, peer: &PeerCandidate, rtt: Duration, at: ObservedAt) {
        let candidate = self.observation_candidate(peer);
        self.record_keepalive_rtt(&candidate, rtt, instant_of(at));
    }

    pub fn record_shared_peers(
        &mut self,
        from: &PeerCandidate,
        addrs: &[SocketAddr],
        at: ObservedAt,
    ) -> super::SharedIngestResult {
        let candidate = self.observation_candidate(from);
        self.last_shared_at.insert(candidate.clone(), at);
        self.note_activity(&candidate, instant_of(at));
        self.ingest_shared_peers(from, addrs, instant_of(at))
    }

    /// Keep one mark per peer, at the generation this write just advanced.
    ///
    /// A name, or a mark whose bearer is already gone, is not stored and does not move the
    /// generation.
    pub fn record_uninteresting(&mut self, peer: &PeerCandidate, conn_id: ConnectionId, at: ObservedAt) {
        let Some(socket) = peer.as_peer() else {
            return;
        };
        let live = self.connections.values().any(|live| live.record.peer == socket && live.record.conn_id == conn_id);
        if !live {
            return;
        }
        let candidate = self.attribute_peer(socket, Some(conn_id));
        self.bump_generation();
        self.uninteresting.insert(socket, UninterestingRecord { conn_id, generation: self.generation });
        self.note_activity(&candidate, instant_of(at));
        self.charge_uninteresting(&candidate, instant_of(at));
    }

    /// Remember an inbound idle close after the bearer is gone.
    ///
    /// Unlike an intersection mark, this stays when the connection record is removed. A name
    /// changes nothing.
    pub fn record_idle_close(&mut self, peer: &PeerCandidate, at: ObservedAt) {
        let Some(socket) = peer.as_peer() else {
            return;
        };
        let candidate = self.attribute_peer(socket, None);
        self.bump_generation();
        self.idle_closes.insert(socket, self.generation);
        self.note_activity(&candidate, instant_of(at));
    }

    fn drop_uninteresting_if_bearer_gone(&mut self, socket: Peer) {
        let Some(mark) = self.uninteresting.get(&socket) else {
            return;
        };
        let conn_id = mark.conn_id;
        let live = self.connections.values().any(|live| live.record.peer == socket && live.record.conn_id == conn_id);
        if !live {
            self.uninteresting.remove(&socket);
        }
    }

    pub fn record_share_request_served(&mut self, requester: &PeerCandidate, amount: u8, at: ObservedAt) {
        let requester = self.observation_candidate(requester);
        if !self.activity.contains_key(&requester) && self.activity.len() >= PEER_RECORD_CAP {
            return;
        }
        self.note_activity(&requester, instant_of(at));
        let entry = self.share_requests.entry(requester).or_insert(ShareRequests {
            count: 0,
            last_amount: amount,
            last_at: at,
            window_start: at,
            current_window: 0,
            previous_window: 0,
        });
        entry.count = entry.count.saturating_add(1);
        entry.last_amount = amount;
        entry.last_at = at;
        roll_share_window(entry, at);
    }

    pub fn connection(&self, conn_id: ConnectionId) -> Option<&ConnectionRecord> {
        self.connections.get(&conn_id).map(|live| &live.record)
    }

    pub fn use_applied_at(&self, conn_id: ConnectionId) -> Option<ObservedAt> {
        self.connections.get(&conn_id).and_then(|live| live.use_applied_at)
    }

    pub fn last_close(&self, peer: &Peer) -> Option<(ConnectionId, CloseReason, ObservedAt)> {
        self.last_close.get(peer).map(|close| (close.conn_id, close.reason, close.at))
    }

    pub fn last_connect_failure(&self, peer: &Peer) -> Option<ObservedAt> {
        self.last_connect_failure.get(peer).copied()
    }

    pub fn last_shared_at(&self, peer: &PeerCandidate) -> Option<ObservedAt> {
        self.last_shared_at.get(peer).copied()
    }

    pub fn share_requests(&self, peer: &PeerCandidate) -> Option<ShareRequestRecord> {
        self.share_requests.get(peer).map(|row| ShareRequestRecord {
            count: row.count,
            last_amount: row.last_amount,
            last_at: row.last_at,
            window_start: row.window_start,
            current_window: row.current_window,
            previous_window: row.previous_window,
        })
    }

    pub fn query_share_peers(&self, requester: &Peer, amount: u8, now: ObservedAt) -> Vec<SocketAddr> {
        self.select_share_peers(requester, amount, instant_of(now))
    }
}
