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

use std::collections::{BTreeMap, BTreeSet};

use parking_lot::Mutex;

use crate::Name;

/// A single blocked-enqueue edge: `from` cannot enqueue into `to`'s mailbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitEdge {
    pub from: Name,
    pub to: Name,
}

/// The cross-mailbox waits-for graph shared by every mailbox of one stage graph.
///
/// A stage is recorded here while it is suspended enqueueing into a full mailbox, and dropped the
/// moment that mailbox grants it a slot (via the mailbox's own waiter queue, which calls
/// [`resolve`](WaitsFor::resolve) on the granted sender before the dequeuing stage runs on). A
/// cycle found when a wait is registered is therefore a genuine deadlock, never a transient.
#[derive(Default)]
pub struct WaitsFor {
    inner: Mutex<Graph>,
}

#[derive(Default)]
struct Graph {
    /// The mailbox each blocked stage is waiting to enqueue into.
    blocked_on: BTreeMap<Name, Name>,
    /// The typetag name of the message each blocked stage is trying to send.
    msg_types: BTreeMap<Name, &'static str>,
}

impl WaitsFor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record that `from` is blocked enqueueing `msg_type` into `to`.
    ///
    /// Returns the cycle of blocked edges when this wait closes one, in which case the caller must
    /// treat it as a deadlock. The edge is still recorded so the report can show the whole cycle.
    pub fn register(&self, from: &Name, to: &Name, msg_type: &'static str) -> Option<Vec<WaitEdge>> {
        let mut graph = self.inner.lock();
        graph.blocked_on.insert(from.clone(), to.clone());
        graph.msg_types.insert(from.clone(), msg_type);

        let mut cycle = vec![WaitEdge { from: from.clone(), to: to.clone() }];
        let mut visited = BTreeSet::new();
        let mut current = to;
        loop {
            let Some(next) = graph.blocked_on.get(current) else { break None };
            cycle.push(WaitEdge { from: current.clone(), to: next.clone() });
            if next == from {
                break Some(cycle);
            }
            // A pre-existing cycle that does not pass through `from` is reachable while a detected
            // deadlock's edges linger for reporting; stop instead of walking it forever.
            if !visited.insert(current) {
                break None;
            }
            current = next;
        }
    }

    /// Remove `from`'s wait once its enqueue has been granted or abandoned.
    pub fn resolve(&self, from: &Name) {
        let mut graph = self.inner.lock();
        graph.msg_types.remove(from);
        graph.blocked_on.remove(from);
    }

    /// The message type name the given stage is trying to send, if it is currently blocked.
    pub fn msg_type_of(&self, from: &Name) -> Option<&'static str> {
        self.inner.lock().msg_types.get(from).copied()
    }

    /// Every blocked edge currently in the graph, for deadlock reporting.
    pub fn edges(&self) -> Vec<WaitEdge> {
        let graph = self.inner.lock();
        graph.blocked_on.iter().map(|(from, to)| WaitEdge { from: from.clone(), to: to.clone() }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(s: &str) -> Name {
        Name::from(s)
    }

    #[test]
    fn registers_and_resolves_a_wait() {
        let graph = WaitsFor::new();
        assert_eq!(graph.register(&name("a"), &name("b"), "Ping"), None);
        assert_eq!(graph.edges(), vec![WaitEdge { from: name("a"), to: name("b") }]);
        assert_eq!(graph.msg_type_of(&name("a")), Some("Ping"));
        graph.resolve(&name("a"));
        assert!(graph.edges().is_empty());
        assert_eq!(graph.msg_type_of(&name("a")), None);
    }

    #[test]
    fn resolving_a_granted_waiter_prevents_a_false_cycle() {
        let graph = WaitsFor::new();
        assert_eq!(graph.register(&name("a"), &name("b"), ""), None);
        graph.resolve(&name("a"));
        assert_eq!(graph.register(&name("b"), &name("a"), ""), None);
    }

    #[test]
    fn flags_a_two_stage_cycle_on_the_closing_edge() {
        let graph = WaitsFor::new();
        assert_eq!(graph.register(&name("a"), &name("b"), ""), None);
        let cycle = graph.register(&name("b"), &name("a"), "").expect("b->a closes the cycle");
        assert_eq!(
            cycle,
            vec![WaitEdge { from: name("b"), to: name("a") }, WaitEdge { from: name("a"), to: name("b") },]
        );
    }

    #[test]
    fn flags_a_three_stage_cycle_only_when_closed() {
        let graph = WaitsFor::new();
        assert_eq!(graph.register(&name("a"), &name("b"), ""), None);
        assert_eq!(graph.register(&name("b"), &name("c"), ""), None);
        let cycle = graph.register(&name("c"), &name("a"), "").expect("c->a closes the cycle");
        assert_eq!(cycle.len(), 3);
        assert_eq!(cycle[0], WaitEdge { from: name("c"), to: name("a") });
    }

    #[test]
    fn a_wait_into_an_existing_cycle_is_not_itself_a_cycle() {
        let graph = WaitsFor::new();
        graph.register(&name("a"), &name("b"), "");
        graph.register(&name("b"), &name("a"), "");
        assert_eq!(graph.register(&name("c"), &name("a"), ""), None);
    }
}
