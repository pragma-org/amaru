// Copyright 2025 PRAGMA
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

mod ledger_effects;
mod random_effects;
mod stake_distribution;
mod store_effects;

mod resolve;

pub use amaru_protocols::metrics_effects::{Metrics, MetricsOps, RecordMetricsEffect, ResourceMeter};
pub use ledger_effects::{
    Ledger, LedgerOps, RegisteredRelayCandidatesEffect, RequestStakeDistributionEffect,
    ResourceBlockBuilderConstraints, ResourceBlockValidation, ResourceConsensusParameters, ResourceEraHistory,
    ResourceHasStakePools, ResourceTxValidation, SwitchToForkEffect, TipEffect, ValidateBlockEffect,
    ValidateHeaderEffect, ValidateTxEffect, VolatileTipEffect,
};
pub use random_effects::GenerateRandomSeed;
pub use resolve::{ResolvePeerCandidate, ResolvePeerCandidateResult};
pub use stake_distribution::{ResourcePoolSummaries, StakeDistributionPublisher, StakeDistributionSource};
pub use store_effects::{FindBestCandidate, find_best_candidate};

pub use crate::consensus_mode::{ConsensusMode, QueryConsensusModeEffect, UpdateConsensusModeEffect};
