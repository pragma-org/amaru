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

use std::collections::BTreeSet;

pub use graph::{Graph, Name, Tau, WithTau, WithoutTau};

use crate::typestate::{MessageLabel, RoleName, RoleTagApi, TypeGraph};

mod graph;
mod project;
#[cfg(test)]
mod tests;

pub fn project_communication(types: &TypeGraph, cfg: &CommunicationProjection) -> Graph {
    assert!(!types.internal.contains(types.initial), "an internal state cannot be initial");
    let mut graph = project::project(types, cfg);
    while project::collapse_tau(&mut graph, &types.internal) > 0 {}
    graph.without_tau()
}

/// Alphabet and send targets for [`project_communication`].
///
/// `targets` are the roles a wire payload may be addressed to.
/// A wire payload addressed to any other role is not a communication step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommunicationProjection {
    pub wire_messages: BTreeSet<&'static str>,
    pub targets: BTreeSet<RoleName>,
}

impl CommunicationProjection {
    /// Wire alphabet and send targets.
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
        }
    }
}
