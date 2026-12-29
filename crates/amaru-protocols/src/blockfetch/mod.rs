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

mod initiator;
pub(crate) mod messages;
mod responder;
#[cfg(test)]
mod spec;

use std::time::Duration;

use amaru_pure_stage::{DeserializerGuards, typestate::StateTimeout};
pub use initiator::{
    BLOCKFETCH_PIPELINE_N, BlockFetchMessage, Blocks, MAX_MISSING_BLOCKS_PER_BATCH, blockfetch_pipeline_max_buffer,
    register_blockfetch_initiator,
};
pub use messages::{BatchDone, Block, ClientDone, Message, NoBlocks, RequestRange, StartBatch};
pub use responder::register_blockfetch_responder;

/// Receive timeout while the responder has agency (`StBusy` / `StStreaming`).
///
/// From the Cardano Blueprint networking notes: `StIdle` has no receive timeout;
/// `StBusy` and `StStreaming` wait at most 60 seconds.
pub const BLOCKFETCH_AGENCY_TIMEOUT: Duration = Duration::from_secs(60);

/// Named receive timeout while the block-fetch responder has agency.
pub struct BlockfetchAgencyTimeout;
impl StateTimeout for BlockfetchAgencyTimeout {
    const TIMEOUT: Duration = BLOCKFETCH_AGENCY_TIMEOUT;
}

pub fn register_deserializers() -> DeserializerGuards {
    vec![initiator::register_deserializers(), responder::register_deserializers()].into_iter().flatten().collect()
}
