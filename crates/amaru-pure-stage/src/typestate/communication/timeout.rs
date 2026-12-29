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

//! Resolve edge timeout actions into one duration per communication state.

#![allow(clippy::expect_used, clippy::panic)]

use std::{any::TypeId, collections::BTreeMap, time::Duration};

use super::graph::{Graph, TimeoutMarks, WithoutTau};
use crate::{Cfsm, CfsmState, Vertex};

/// Check that timeout actions are consistent, then build the communication [`Cfsm`].
pub fn into_cfsm(graph: Graph<WithoutTau>) -> Cfsm {
    let incoming = incoming_edges(&graph);
    let reachable = graph.reachable();
    let mut states = BTreeMap::new();
    for vertex in graph.vertices() {
        let timeout = reachable
            .contains(&vertex)
            .then(|| state_timeout(&graph, vertex, incoming.get(&vertex).map(Vec::as_slice).unwrap_or(&[])))
            .flatten();
        states.insert(
            vertex,
            CfsmState {
                transitions: graph.outgoing(vertex).map(|(label, edge)| (label, edge.to)).collect(),
                timeout,
                name: graph.name(vertex).diagnostic(),
            },
        );
    }
    Cfsm { initial: graph.initial_vertex(), states }
}

fn incoming_edges(graph: &Graph<WithoutTau>) -> BTreeMap<Vertex, Vec<(Vertex, TimeoutMarks)>> {
    let mut incoming: BTreeMap<Vertex, Vec<(Vertex, TimeoutMarks)>> = BTreeMap::new();
    for from in graph.vertices() {
        for (_, edge) in graph.outgoing(from) {
            incoming.entry(edge.to).or_default().push((from, edge.timeouts.clone()));
        }
    }
    incoming
}

fn state_timeout(graph: &Graph<WithoutTau>, state: Vertex, incoming: &[(Vertex, TimeoutMarks)]) -> Option<Duration> {
    let mut names = BTreeMap::<TypeId, &'static str>::new();
    for (_, marks) in incoming {
        for (id, name, _) in marks.armed() {
            names.insert(id, name);
        }
    }
    for (_, edge) in graph.outgoing(state) {
        for (id, name) in edge.timeouts.cancelled() {
            names.entry(id).or_insert(name);
        }
    }

    let mut duration = None;
    for (id, name) in names {
        if let Some(next) = timeout_of(graph, state, incoming, id, name) {
            duration = Some(agree_duration(duration, next, graph, state));
        }
    }
    duration
}

/// Duration of `id` when this state waits with that timeout.
///
/// Every entry from another state must arm it, or none may. Every exit to another
/// state must cancel it, or none may. A self-loop may re-arm or leave the timer
/// alone, but may not only cancel it. A state with no entry from elsewhere is
/// timed when a self-loop arms the timeout.
fn timeout_of(
    graph: &Graph<WithoutTau>,
    state: Vertex,
    incoming: &[(Vertex, TimeoutMarks)],
    id: TypeId,
    name: &str,
) -> Option<Duration> {
    let mut duration = None;
    let mut entries = Vec::new();
    let mut self_armed = false;

    for (from, marks) in incoming {
        if let Some(armed) = marks.duration(id) {
            duration = Some(agree_arm(duration, armed, name));
        }
        if *from == state {
            assert!(
                !marks.cancels(id) || marks.arms(id),
                "self-loop on {} cancels timeout {name} without resetting it",
                graph.name(state)
            );
            self_armed |= marks.arms(id);
        } else {
            entries.push(marks.arms(id));
        }
    }

    let exits: Vec<bool> =
        graph.outgoing(state).filter(|(_, edge)| edge.to != state).map(|(_, edge)| edge.timeouts.cancels(id)).collect();

    let timed = all_or_none(&entries, graph, state, name, "incoming", "set") || (entries.is_empty() && self_armed);
    let cleared = all_or_none(&exits, graph, state, name, "outgoing", "clear");
    if timed {
        assert!(
            cleared || exits.is_empty(),
            "timed state {} must clear {name} on every outgoing transition",
            graph.name(state)
        );
        duration
    } else {
        assert!(!cleared, "state {} clears timeout {name} without being timed by it", graph.name(state));
        None
    }
}

fn agree_arm(prev: Option<Duration>, next: Duration, name: &str) -> Duration {
    if let Some(prev) = prev {
        assert_eq!(prev, next, "timeout {name} is armed with conflicting durations {prev:?} and {next:?}");
    }
    next
}

fn agree_duration(prev: Option<Duration>, next: Duration, graph: &Graph<WithoutTau>, state: Vertex) -> Duration {
    if let Some(prev) = prev {
        assert_eq!(prev, next, "state {} is timed by conflicting durations {prev:?} and {next:?}", graph.name(state));
    }
    next
}

fn all_or_none(flags: &[bool], graph: &Graph<WithoutTau>, state: Vertex, name: &str, side: &str, action: &str) -> bool {
    if flags.is_empty() {
        return false;
    }
    let yes = flags.iter().filter(|flag| **flag).count();
    assert!(
        yes == 0 || yes == flags.len(),
        "{side} transitions of {} must all {action} timeout {name}, or none may",
        graph.name(state)
    );
    yes == flags.len()
}
