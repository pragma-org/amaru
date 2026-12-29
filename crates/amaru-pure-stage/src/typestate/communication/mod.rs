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

//! Communication projection of a typestate graph.
//!

use std::{
    any::TypeId,
    collections::{BTreeMap, BTreeSet},
};

pub use graph::{Graph, Name, Tau, WithTau, WithoutTau};

use crate::typestate::{MessageLabel, RoleName, RoleTagApi, StateTimeoutApi, TypeGraph};

mod graph;
mod project;
#[cfg(test)]
mod tests;
mod timeout;

pub fn project_communication(types: &TypeGraph, cfg: &CommunicationProjection) -> crate::Cfsm {
    assert!(!types.internal.contains(types.initial), "an internal state cannot be initial");
    let mut graph = project::project(types, cfg);
    while project::collapse_tau(&mut graph, &types.internal) > 0 {}
    graph.without_tau().into_cfsm()
}

/// Alphabet and send targets for [`project_communication`].
///
/// `targets` are the roles a wire payload may be addressed to.
/// A wire payload addressed to any other role is not a communication step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommunicationProjection {
    pub wire_messages: BTreeSet<&'static str>,
    pub targets: BTreeSet<RoleName>,
    /// Named timeouts that conformance checks, keyed by type identity.
    /// The value is the diagnostic label. Other timeouts are ignored.
    pub timeout_names: BTreeMap<TypeId, &'static str>,
}

impl CommunicationProjection {
    /// Wire alphabet and send targets. No timeout names are checked until [`Self::with_timeouts`].
    ///
    /// Pass message labels and role tags, for example `[Ping::LABEL, Pong::LABEL]` and `[&Peer]`.
    /// The projected graph still records those names as strings.
    pub fn new<const W: usize, const T: usize>(
        wire_messages: [&dyn MessageLabel; W],
        targets: [&dyn RoleTagApi; T],
    ) -> Self {
        Self {
            wire_messages: wire_messages.iter().map(|message| message.label()).collect(),
            targets: targets.iter().map(|target| target.name()).collect(),
            timeout_names: BTreeMap::new(),
        }
    }

    /// Check the listed named timeouts. Timeouts omitted here are ignored.
    ///
    /// Pass references to the [`StateTimeout`](crate::typestate::StateTimeout) values, for example
    /// `[&RecvTimeout]`. Mixed timeout types can share one list.
    /// Identity is the timeout type; the last path segment is kept only as a diagnostic label.
    pub fn with_timeouts<const N: usize>(mut self, timeouts: [&dyn StateTimeoutApi; N]) -> Self {
        self.timeout_names = timeouts.iter().map(|timeout| (timeout.type_id(), timeout.name())).collect();
        self
    }
}
