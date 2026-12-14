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

//! Socket↔name mapping.
//!
//! The forward row is an ordered `(priority, address)` list, kept in the
//! order it was recorded. The inverse row is the set of candidates that
//! currently list that address. An empty record does not clear a previous
//! success: lookup failure and an empty answer are not distinguished.
//!
//! [`ResolutionsWriter`] updates the table. [`PeerResolutions`] reads it.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use amaru_kernel::{Peer, PeerCandidate};
use parking_lot::Mutex;

#[derive(Debug, Default)]
struct Table {
    forward: BTreeMap<PeerCandidate, Vec<(u16, Peer)>>,
    inverse: BTreeMap<Peer, BTreeSet<PeerCandidate>>,
}

impl Table {
    fn record(&mut self, candidate: PeerCandidate, alternatives: Vec<(u16, Peer)>) {
        if alternatives.is_empty() {
            return;
        }
        let new_peers: BTreeSet<Peer> = alternatives.iter().map(|(_, peer)| *peer).collect();
        let old_peers: BTreeSet<Peer> = self
            .forward
            .insert(candidate.clone(), alternatives)
            .map(|previous| previous.into_iter().map(|(_, peer)| peer).collect())
            .unwrap_or_default();
        for peer in old_peers.difference(&new_peers) {
            let remove_peer = {
                let Some(names) = self.inverse.get_mut(peer) else {
                    continue;
                };
                names.remove(&candidate);
                names.is_empty()
            };
            if remove_peer {
                self.inverse.remove(peer);
            }
        }
        for peer in new_peers.difference(&old_peers) {
            self.inverse.entry(*peer).or_default().insert(candidate.clone());
        }
    }
}

/// Read side of the socket↔name mapping.
///
/// [`alternatives`](Self::alternatives) and [`names_of`](Self::names_of) copy
/// under the lock and return owned values.
#[derive(Clone, Debug)]
pub struct PeerResolutions {
    table: Arc<Mutex<Table>>,
}

/// Updates the mapping created with it.
#[derive(Debug)]
pub struct ResolutionsWriter {
    table: Arc<Mutex<Table>>,
}

impl PeerResolutions {
    /// A fresh table, split into its writer and its reader.
    pub fn new() -> (ResolutionsWriter, Self) {
        let table = Arc::new(Mutex::new(Table::default()));
        (ResolutionsWriter { table: Arc::clone(&table) }, Self { table })
    }

    /// Ordered alternatives from the last successful resolution, or empty.
    pub fn alternatives(&self, candidate: &PeerCandidate) -> Vec<(u16, Peer)> {
        self.table.lock().forward.get(candidate).cloned().unwrap_or_default()
    }

    /// Candidates whose latest successful resolution lists `peer`.
    pub fn names_of(&self, peer: &Peer) -> BTreeSet<PeerCandidate> {
        self.table.lock().inverse.get(peer).cloned().unwrap_or_default()
    }
}

impl ResolutionsWriter {
    /// Replace `candidate`'s alternatives and update the inverse.
    ///
    /// An empty `alternatives` leaves the previous row in place. A non-empty
    /// list is stored as given: priorities are not re-sorted, and duplicate
    /// addresses are kept. The inverse is the set difference of the addresses.
    pub fn record(&self, candidate: PeerCandidate, alternatives: Vec<(u16, Peer)>) {
        self.table.lock().record(candidate, alternatives);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use amaru_kernel::{DnsName, Peer, PeerCandidate};

    use super::{PeerResolutions, ResolutionsWriter};

    fn host(name: &str, port: u16) -> PeerCandidate {
        PeerCandidate::host(DnsName::new(name).unwrap(), port)
    }

    fn srv(name: &str) -> PeerCandidate {
        PeerCandidate::srv(DnsName::new(name).unwrap())
    }

    fn peers(ports: &[u16]) -> Vec<Peer> {
        ports.iter().copied().map(Peer::for_test).collect()
    }

    fn record(writer: &ResolutionsWriter, candidate: PeerCandidate, ports_in_order: &[(u16, u16)]) {
        let alternatives = ports_in_order.iter().map(|(priority, port)| (*priority, Peer::for_test(*port))).collect();
        writer.record(candidate, alternatives);
    }

    #[test]
    fn replace_diffs_the_inverse_and_keeps_resolver_order() {
        let (writer, reader) = PeerResolutions::new();
        let relay = host("relay.example", 3001);
        let other = srv("pool.example");
        let [first, second, third] = peers(&[4001, 4002, 4003]).try_into().unwrap();

        record(&writer, relay.clone(), &[(2, 4002), (1, 4001)]);
        record(&writer, other.clone(), &[(0, 4002)]);

        assert_eq!(reader.alternatives(&relay), vec![(2, second), (1, first)]);
        assert_eq!(reader.names_of(&first), BTreeSet::from([relay.clone()]));
        assert_eq!(reader.names_of(&second), BTreeSet::from([relay.clone(), other.clone()]));
        assert!(reader.names_of(&third).is_empty());

        record(&writer, relay.clone(), &[(5, 4003)]);

        assert_eq!(reader.alternatives(&relay), vec![(5, third)]);
        assert!(reader.names_of(&first).is_empty());
        assert_eq!(reader.names_of(&second), BTreeSet::from([other.clone()]));
        assert_eq!(reader.names_of(&third), BTreeSet::from([relay.clone()]));

        record(&writer, relay.clone(), &[(1, 4001), (2, 4002)]);
        record(&writer, relay.clone(), &[(9, 4002), (8, 4001)]);
        assert_eq!(reader.alternatives(&relay), vec![(9, second), (8, first)]);
        assert_eq!(reader.names_of(&first), BTreeSet::from([relay.clone()]));
        assert_eq!(reader.names_of(&second), BTreeSet::from([relay.clone(), other]));
        assert!(reader.names_of(&third).is_empty());
    }

    #[test]
    fn empty_resolution_keeps_the_previous_alternatives() {
        let (writer, reader) = PeerResolutions::new();
        let relay = host("relay.example", 3001);
        let peer = Peer::for_test(4001);

        writer.record(relay.clone(), Vec::new());
        assert!(reader.alternatives(&relay).is_empty());
        assert!(reader.names_of(&peer).is_empty());

        writer.record(relay.clone(), vec![(0, peer), (0, peer)]);
        writer.record(relay.clone(), Vec::new());

        assert_eq!(reader.alternatives(&relay), vec![(0, peer), (0, peer)]);
        assert_eq!(reader.names_of(&peer), BTreeSet::from([relay]));
    }
}
