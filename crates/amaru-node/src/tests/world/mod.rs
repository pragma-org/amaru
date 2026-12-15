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

//! World-based connection provider for deterministic simulation testing.
//!
//! This module implements EDR-011 discrete-event simulation for network effects.
//! [`WorldConnectionProvider`] owns the one physical `(time, sequence)` heap of
//! network events and graph wakes. [`WorldLoop`] is the only popper.
//! The scenario catalogue in [`SCENARIOS.md`](SCENARIOS.md) documents each world
//! scenario's setup, ordering, oracle, invariant, and intended regression.
//!
//! Chain-data tests are split by kind (EDR-011 "World tests"): `generated` for synthetic
//! trees, `real_data` for live-network fragments, and `minting` for chains the nodes forge.

#[cfg(test)]
mod forge;
#[cfg(test)]
mod fragment;
#[cfg(test)]
mod generated;
#[cfg(test)]
mod header_spans;
mod injector;
#[cfg(test)]
mod mempool;
#[cfg(test)]
mod minting;
#[cfg(test)]
mod names;
mod nodes;
#[cfg(test)]
mod real_data;
#[cfg(test)]
mod support;
mod world_connection_provider;
mod world_loop;

pub use injector::{InjectorShared, build_injector, build_injector_peer};
pub use nodes::{build_world_node, build_world_node_with_forge_stages, build_world_node_with_mempool_stage};
pub use world_connection_provider::{
    GraphWakeReason, HONEST_PAYLOAD_DELAY_MAX_NANOS, HONEST_PAYLOAD_DELAY_SLOTS, HeapLogEntry, HeapLogKind,
    LONG_TAIL_PAYLOAD_EVERY, LONG_TAIL_PAYLOAD_MIN_NANOS, NetworkEvent, WIRE_DELAY_MAX_NANOS, WIRE_DELAY_MIN_NANOS,
    WorldConnectionProvider, long_tail_payload_delay_nanos, wire_delay_nanos,
};
pub use world_loop::WorldLoop;

#[cfg(test)]
mod tests;
