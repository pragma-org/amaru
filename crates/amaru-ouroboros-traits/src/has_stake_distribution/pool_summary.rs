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

use amaru_kernel::{Hash, Lovelace, size::VRF_KEY};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PoolSummary {
    /// The blake2b-256 hash digest of the pool's VRF public key.
    pub vrf: Hash<VRF_KEY>,
    /// Total stake, in Lovelace, delegated to registered pools.
    pub active_stake: Lovelace,
    /// Stake of the underlying pool. The ratio stake/active_stake gives the pool's relative stake.
    pub stake: Lovelace,
}
