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

//! Static peers given as names, resolved by a [`FakeResolver`] in the world loop.
//!
//! Not `#[tokio::test]`: production graphs `block_on` zero-duration effects.

use std::{collections::BTreeMap, net::SocketAddr, sync::Arc, time::Duration};

use amaru_consensus::stages::peer_selection::PeerSelection;
use amaru_kernel::{Peer, PeerCandidate};
use amaru_ouroboros::{FakeResolver, NON_SRV_PRIORITY, ResolverResource};
use amaru_pure_stage::{register_data_deserializer, trace_buffer::TraceEntry};

use super::{
    HeapLogEntry, HeapLogKind, WorldLoop,
    generated::{SyncRun, generated_node, loopback, peer_at},
};

const DIALER_PORT: u16 = 9400;
const LISTENER_PORT: u16 = 9401;
const SECOND: u64 = 1_000_000_000;
/// Same delay the peer-selection stage uses after a lookup with no address.
const RESOLUTION_BACKOFF: u64 = 30 * SECOND;

#[test]
fn a_hostname_resolves_and_connects() {
    let _guard = register_data_deserializer::<PeerSelection>();
    let run = SyncRun::new("hostname_resolves");
    let listener = loopback(LISTENER_PORT);
    let name = format!("relay.example:{LISTENER_PORT}");
    let mut world = named_world(&run, &[&name]);
    install(&world, 1, &[(name.as_str(), peer_at(listener))]);

    world.run_until_horizon(5 * SECOND);

    assert_eq!(connects_to(&world, listener).len(), 1, "the resolved socket is dialled once");
    assert_eq!(accepts_on(&world, listener), 1, "the listener accepts that dial");
    assert_eq!(bound(&world, &name), Some(peer_at(listener)));
    world.stop();
}

#[test]
fn a_failed_resolution_connects_after_the_backoff() {
    let _guard = register_data_deserializer::<PeerSelection>();
    let run = SyncRun::new("resolution_backoff");
    let listener = loopback(LISTENER_PORT);
    let name = format!("relay.example:{LISTENER_PORT}");
    let mut world = named_world(&run, &[&name]);
    install(&world, 1, &[]);

    world.run_until_horizon(RESOLUTION_BACKOFF - SECOND);
    assert!(connects_to(&world, listener).is_empty(), "a failed lookup does not dial");

    install(&world, 1, &[(name.as_str(), peer_at(listener))]);
    world.run_until_horizon(RESOLUTION_BACKOFF + SECOND);

    let connects = connects_to(&world, listener);
    assert_eq!(connects.len(), 1, "the retry dials once: {connects:?}");
    assert!(
        connects[0].time_nanos >= RESOLUTION_BACKOFF,
        "the retry waits out the backoff, at {}ns",
        connects[0].time_nanos
    );
    assert_eq!(accepts_on(&world, listener), 1);
    assert_eq!(bound(&world, &name), Some(peer_at(listener)));
    world.stop();
}

#[test]
fn two_names_for_one_socket_share_one_connection() {
    let _guard = register_data_deserializer::<PeerSelection>();
    let run = SyncRun::new("two_names_one_socket");
    let listener = loopback(LISTENER_PORT);
    let host = format!("alpha.example:{LISTENER_PORT}");
    let srv = "beta.example";
    let peer = peer_at(listener);
    let mut world = named_world(&run, &[&host, srv]);
    install(&world, 1, &[(host.as_str(), peer), (srv, peer)]);

    world.run_until_horizon(5 * SECOND);

    assert_eq!(connects_to(&world, listener).len(), 1, "two names dial one socket");
    assert_eq!(accepts_on(&world, listener), 1);
    assert_eq!(bound(&world, &host), Some(peer));
    assert_eq!(bound(&world, srv), Some(peer));
    world.stop();
}

fn named_world(run: &SyncRun, names: &[&str]) -> WorldLoop {
    let listener = generated_node(run.seed, 0, loopback(LISTENER_PORT))
        .with_no_upstream_peers()
        .with_target_upstream_peers(0)
        .with_share_request_initial_delay(Duration::from_secs(3600));
    let mut dialer = generated_node(run.seed, 1, loopback(DIALER_PORT))
        .with_no_upstream_peers()
        .with_target_upstream_peers(0)
        .with_share_request_initial_delay(Duration::from_secs(3600));
    for name in names {
        dialer = dialer.with_upstream_name(*name);
    }
    WorldLoop::new(run.provider(), vec![run.spawn_node_graph(listener), run.spawn_node_graph(dialer)])
}

fn install(world: &WorldLoop, graph: usize, answers: &[(&str, Peer)]) {
    let alternatives = answers
        .iter()
        .map(|(name, peer)| (candidate(name), vec![(NON_SRV_PRIORITY, *peer)]))
        .collect::<BTreeMap<_, _>>();
    world.graph(graph).resources().put::<ResolverResource>(Arc::new(FakeResolver::new(alternatives)));
}

fn candidate(name: &str) -> PeerCandidate {
    name.parse().unwrap_or_else(|error| panic!("{name} must be a peer candidate: {error}"))
}

fn connects_to(world: &WorldLoop, target: SocketAddr) -> Vec<HeapLogEntry> {
    world
        .heap_log()
        .into_iter()
        .filter(|entry| matches!(entry.kind, HeapLogKind::ConnectAttempt { target: dial } if dial == target))
        .collect()
}

fn accepts_on(world: &WorldLoop, listener: SocketAddr) -> usize {
    world
        .heap_log()
        .iter()
        .filter(|entry| matches!(entry.kind, HeapLogKind::Accepted { listener: addr, .. } if addr == listener))
        .count()
}

/// Latest socket bound to `name` in the dialer's peer-selection trace.
fn bound(world: &WorldLoop, name: &str) -> Option<Peer> {
    let wanted = candidate(name);
    let mut found = None;
    for (_, entry) in world.graph(1).trace_buffer().lock().iter_entries() {
        let TraceEntry::State { stage, state } = entry else {
            continue;
        };
        if !stage.as_str().starts_with("peer_selection") {
            continue;
        }
        let Ok(state) = state.cast_ref::<PeerSelection>() else {
            continue;
        };
        found = state.bound_peer(&wanted);
    }
    found
}
