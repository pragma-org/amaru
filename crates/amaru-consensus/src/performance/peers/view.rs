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

//! Cheap copy of the population facts peer selection reconciles against.

use std::collections::BTreeMap;

use amaru_kernel::Peer;
use amaru_ouroboros::{CloseReason, ConnectionDirection, ConnectionId, MiniProtocolUse, ObservedAt, RemoteInitiators};

use super::{PeerPerformance, row_peer};

/// One live bearer, with the local use the connection task has applied.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ViewConnection {
    pub peer: Peer,
    pub conn_id: ConnectionId,
    pub direction: ConnectionDirection,
    pub full_duplex: bool,
    pub advertisable: bool,
    pub local_use: MiniProtocolUse,
    pub remote_initiators: RemoteInitiators,
    pub remote_use: MiniProtocolUse,
}

/// One intersection-not-found mark recorded after `since`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UninterestingMark {
    pub peer: Peer,
    pub conn_id: ConnectionId,
}

/// Latest close of one peer. A closed connection is not a connect failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DialOutcome {
    Closed {
        at: ObservedAt,
        reason: CloseReason,
        conn_id: ConnectionId,
        /// The bearer had reported no chain intersection before this close.
        uninteresting: bool,
    },
}

/// Population snapshot. `None` from a query means the generation has not moved.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PeerView {
    pub generation: u64,
    pub connections: Vec<ViewConnection>,
    pub connect_failures: BTreeMap<Peer, ObservedAt>,
    /// Latest close of each peer. The caller applies a close only when it is at or after the dial.
    pub closes: BTreeMap<Peer, DialOutcome>,
    /// Marks whose generation is newer than the `since` the caller passed.
    pub uninteresting: Vec<UninterestingMark>,
    /// Inbound idle closes newer than `since`. The bearer may already be gone.
    #[serde(default)]
    pub idle_closes: Vec<Peer>,
}

impl PeerPerformance {
    /// Copy live bearers, dial failures, the latest close of each peer, and intersection-not-found
    /// marks newer than `since_generation`.
    ///
    /// Returns `None` when nothing this view carries has changed, so the caller can skip a round.
    /// Bearers are already ordered by [`ConnectionId`].
    pub fn query_peer_view(&self, since_generation: u64) -> Option<PeerView> {
        if since_generation >= self.generation {
            return None;
        }
        let mut connections = Vec::with_capacity(self.connections.len());
        for live in self.connections.values() {
            let record = &live.record;
            connections.push(ViewConnection {
                peer: record.peer,
                conn_id: record.conn_id,
                direction: record.direction,
                full_duplex: record.full_duplex,
                advertisable: record.advertisable,
                local_use: record.local_use,
                remote_initiators: record.remote_initiators,
                remote_use: record.remote_initiators.derived(),
            });
        }
        let closes = self
            .last_close
            .iter()
            .map(|(peer, close)| {
                (
                    row_peer(peer),
                    DialOutcome::Closed {
                        at: close.at,
                        reason: close.reason,
                        conn_id: close.conn_id,
                        uninteresting: close.uninteresting,
                    },
                )
            })
            .collect();
        let mut uninteresting = Vec::new();
        for (peer, mark) in &self.uninteresting {
            if mark.generation > since_generation {
                uninteresting.push(UninterestingMark { peer: row_peer(peer), conn_id: mark.conn_id });
            }
        }
        let mut idle_closes = Vec::new();
        for (peer, generation) in &self.idle_closes {
            if *generation > since_generation {
                idle_closes.push(row_peer(peer));
            }
        }
        let connect_failures = self.last_connect_failure.iter().map(|(peer, at)| (row_peer(peer), *at)).collect();
        Some(PeerView {
            generation: self.generation,
            connections,
            connect_failures,
            closes,
            uninteresting,
            idle_closes,
        })
    }
}
