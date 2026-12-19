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

use crate::typestate::{RoleName, TypeGraph};

mod communication;
mod graph;
#[cfg(test)]
mod tests;

pub fn project_communication(types: &TypeGraph, cfg: &NetworkProjection) -> Graph {
    assert!(!types.internal.contains(types.initial), "an internal state cannot be initial");
    let mut graph = communication::project(types, cfg);
    while communication::collapse_tau(&mut graph, &types.internal) > 0 {}
    graph.without_tau()
}

/// Alphabet, send targets, and orientation for [`project_network`].
///
/// `role` is which side of the session this graph is. Sends belong to `role`;
/// receives belong to the other side.
///
/// `targets` are the roles a wire payload or a wire `Call` response may be addressed to.
/// Any other role is [`NetworkProjectError::NotATarget`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkProjection {
    pub wire_messages: BTreeSet<&'static str>,
    pub targets: BTreeSet<RoleName>,
}
