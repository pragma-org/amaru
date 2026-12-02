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

use std::collections::BTreeMap;

use amaru_kernel::{
    Epoch, EraHistory, EraHistoryError, Hash, Lovelace, Point, PoolId, Slot, num::CheckedSub, size::VRF_KEY,
};
use thiserror::Error;

pub mod mock_ledger_state;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PoolSummary {
    /// The blake2b-256 hash digest of the pool's VRF public key.
    pub vrf: Hash<VRF_KEY>,
    /// Total stake, in Lovelace, delegated to registered pools.
    pub active_stake: Lovelace,
    /// Stake of the underlying pool. The ratio stake/active_stake gives the pool's relative stake.
    pub stake: Lovelace,
}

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

/// PoolSummaries holds up to two projected maps of `PoolId -> PoolSummary` derived from the
/// ledger's stake distributions (only the small `.pools` data, not the large accounts map).
///
/// This replaces the previous `HasStakeDistribution` trait for header validation. The ledger
/// projects the required values; the struct is cheap to clone and can be passed as a resource
/// or effect input.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct PoolSummaries {
    current_epoch: Epoch,
    current_summaries: BTreeMap<PoolId, PoolSummary>,
    previous_summaries: Option<BTreeMap<PoolId, PoolSummary>>,

    /// The epochs whose stake distribution comes from a candidate snapshot, with the last block of
    /// that epoch on the ledger's chain. Such a distribution is valid only for headers that
    /// descend from that block. The stake distributions of the other epochs are final.
    #[serde(default)]
    current_candidate: Option<Point>,
    #[serde(default)]
    previous_candidate: Option<Point>,
}

impl PoolSummaries {
    pub fn new(epoch: Epoch) -> Self {
        Self {
            current_epoch: epoch,
            current_summaries: Default::default(),
            previous_summaries: Default::default(),
            current_candidate: Default::default(),
            previous_candidate: Default::default(),
        }
    }

    /// Set the pool summary for a given pool in the current epoch
    pub fn set_pool_summary(&mut self, pool_id: PoolId, summary: PoolSummary) {
        self.current_summaries.insert(pool_id, summary);
    }

    /// Set pool summaries for the current epoch
    pub fn set_pool_summaries(&mut self, summaries: BTreeMap<PoolId, PoolSummary>) {
        self.current_summaries = summaries;
    }

    /// Update the summaries with the values of `epoch`, which is either the current epoch or the next one.
    /// For the next epoch, the current summaries become the previous ones.
    ///
    /// If a candidate point is passed we keep track of the fact that the new summaries were computed
    /// off a candidate snapshot whose last block point is `candidate`. Otherwise the new summaries are final.
    pub fn update(&mut self, epoch: Epoch, new_summaries: BTreeMap<PoolId, PoolSummary>, candidate: Option<Point>) {
        if epoch == self.current_epoch {
            self.current_summaries = new_summaries;
        } else {
            assert_eq!(
                epoch,
                self.current_epoch + 1,
                "the summaries of epoch {epoch} must follow the summaries of epoch {}",
                self.current_epoch
            );
            self.current_epoch = epoch;
            self.previous_summaries = Some(std::mem::replace(&mut self.current_summaries, new_summaries));
            self.previous_candidate = self.current_candidate.take();
        }
        self.current_candidate = candidate;
    }

    /// Mark the summaries of the current epoch as computed from a candidate snapshot ending at `last_block`.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn set_candidate(&mut self, last_block: Point) {
        self.current_candidate = Some(last_block);
    }

    /// Return the most recent epoch of the 2 epochs we are tracking
    pub fn max_epoch(&self) -> Epoch {
        self.current_epoch
    }

    /// Return the least recent epoch of the 2 epochs we are tracking
    pub fn min_epoch(&self) -> Option<Epoch> {
        if self.previous_summaries.is_none() { Some(self.current_epoch) } else { Some(self.previous_epoch()) }
    }

    pub fn has_epoch(&self, epoch: &Epoch) -> bool {
        self.current_epoch == *epoch || self.previous_summaries.is_some() && self.previous_epoch() == *epoch
    }

    /// Obtain `pool` from an already selected stake-distribution epoch.
    pub fn get_pool_at_epoch(&self, epoch: Epoch, pool: &PoolId) -> Option<&PoolSummary> {
        if epoch == self.current_epoch {
            self.current_summaries.get(pool)
        } else if epoch == self.previous_epoch() {
            self.previous_summaries.as_ref().and_then(|previous| previous.get(pool))
        } else {
            None
        }
    }

    /// Obtain information about a pool such as its VRF key hash and its stake in order to
    /// validate headers.
    ///
    /// Fail with [`GetPoolError::StakeDistributionNotAvailable`] when the summaries do not hold the
    /// epoch of the stake distribution for `slot`, so that the header can wait for that distribution.
    pub fn get_pool_summary_for_header_verification(
        &self,
        slot: Slot,
        pool: &PoolId,
        era_history: &EraHistory,
    ) -> Result<Option<&PoolSummary>, GetPoolError> {
        let target_epoch = Self::header_verification_epoch(slot, era_history)?;
        match target_epoch {
            Some(epoch) if self.has_epoch(&epoch) => Ok(self.get_pool_at_epoch(epoch, pool)),
            _ => Err(GetPoolError::StakeDistributionNotAvailable(slot, target_epoch)),
        }
    }

    /// Return the epoch and last block point if there is a candidate snapshot created for the `slot` era.
    pub fn candidate_for(&self, slot: Slot, era_history: &EraHistory) -> Result<Option<(Epoch, Point)>, GetPoolError> {
        let Some(target_epoch) = Self::header_verification_epoch(slot, era_history)? else { return Ok(None) };
        self.candidate_at(target_epoch)
    }

    /// Return the epoch and last block point if there is a candidate snapshot created for that epoch
    pub fn candidate_at(&self, target_epoch: Epoch) -> Result<Option<(Epoch, Point)>, GetPoolError> {
        if target_epoch == self.current_epoch {
            Ok(self.current_candidate.map(|point| (target_epoch, point)))
        } else if target_epoch == self.previous_epoch() {
            Ok(self.previous_candidate.map(|point| (target_epoch, point)))
        } else {
            Ok(None)
        }
    }

    /// Return current_epoch - 1
    fn previous_epoch(&self) -> Epoch {
        self.current_epoch.saturating_sub(1)
    }

    /// The epoch of the stake distribution used to verify a header at `slot`: two epochs before
    /// the epoch of `slot`.
    fn header_verification_epoch(slot: Slot, era_history: &EraHistory) -> Result<Option<Epoch>, GetPoolError> {
        Ok(era_history
            .slot_to_epoch_unchecked_horizon(slot)
            .map_err(GetPoolError::SlotToEpochConversionFailure)?
            .checked_sub(Epoch::TWO))
    }
}
