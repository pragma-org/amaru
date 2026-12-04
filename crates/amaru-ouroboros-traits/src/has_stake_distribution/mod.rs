// Copyright 2024 PRAGMA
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

use amaru_kernel::{Epoch, EraHistoryError, Slot};
use thiserror::Error;

pub mod mock_ledger_state;

mod pool_summaries;
mod pool_summary;

pub use pool_summaries::*;
pub use pool_summary::*;

#[derive(Debug, Error, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GetPoolError {
    #[error("slot to epoch conversion failed {0}.")]
    SlotToEpochConversionFailure(#[from] EraHistoryError),
    #[error(
        "no leader stake distribution available for pool at slot {0}{hint}",
        hint = match .1 {
            Some(epoch) => format!(" at epoch {epoch}"),
            None => "; too old".to_string(),
        }
    )]
    StakeDistributionNotAvailable(Slot, Option<Epoch>),
}
