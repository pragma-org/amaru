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

use std::{collections::BTreeMap, sync::Arc};

use amaru_kernel::{Epoch, EraHistory, Hash, Lovelace, PoolId, Slot, num::CheckedSub, size::VRF_KEY};
use parking_lot::Mutex;
use tokio::sync::watch;

use crate::has_stake_distribution::GetPoolError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PoolSummary {
    /// The blake2b-256 hash digest of the pool's VRF public key.
    pub vrf: Hash<VRF_KEY>,
    /// Total stake, in Lovelace, delegated to registered pools.
    pub active_stake: Lovelace,
    /// Stake of the underlying pool. The ratio stake/active_stake gives the pool's relative stake.
    pub stake: Lovelace,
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
}

impl PoolSummaries {
    pub fn new(epoch: Epoch) -> Self {
        Self { current_epoch: epoch, current_summaries: Default::default(), previous_summaries: Default::default() }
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
    pub fn update(&mut self, epoch: Epoch, new_summaries: BTreeMap<PoolId, PoolSummary>) {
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
        }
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

/// The pool summaries of the two most recent stake distributions, shared by the ledger, which
/// updates them, and by consensus, which reads them.
///
/// No method lets the lock guard escape: each one locks, reads or updates, and releases the lock
/// before it returns. A caller can then wait for the background task, or notify a stage, without
/// any risk to block on this lock.
///
/// The most recent epoch is also published on a [`watch`] channel. A consumer that waits for the
/// distribution of an epoch subscribes to it, instead of polling the summaries.
#[derive(Clone, Debug)]
pub struct LatestPoolSummaries {
    summaries: Arc<Mutex<PoolSummaries>>,
    max_epoch: watch::Sender<Epoch>,
}

impl LatestPoolSummaries {
    pub fn new(summaries: PoolSummaries) -> Self {
        let max_epoch = watch::Sender::new(summaries.max_epoch());
        Self { summaries: Arc::new(Mutex::new(summaries)), max_epoch }
    }

    /// Install the summaries of `epoch`, and notify the subscribers when the most recent epoch
    /// changes. The lock is released before the notification.
    pub fn update(&self, epoch: Epoch, new_summaries: BTreeMap<PoolId, PoolSummary>) {
        let max_epoch = {
            let mut summaries = self.summaries.lock();
            summaries.update(epoch, new_summaries);
            summaries.max_epoch()
        };
        self.max_epoch.send_if_modified(|current| {
            let modified = *current != max_epoch;
            *current = max_epoch;
            modified
        });
    }

    /// The most recent epoch with a distribution.
    pub fn max_epoch(&self) -> Epoch {
        *self.max_epoch.borrow()
    }

    /// A copy of the current summaries, for header validation.
    pub fn snapshot(&self) -> Arc<PoolSummaries> {
        Arc::new(self.summaries.lock().clone())
    }

    /// A receiver that wakes each time the most recent epoch changes.
    pub fn subscribe(&self) -> PoolSummaryUpdates {
        PoolSummaryUpdates { receiver: self.max_epoch.subscribe() }
    }

    /// Wait for the distribution of `epoch`, then return its summary for `pool`.
    ///
    /// `None` means that the distribution exists but contains no stake for the pool, or that
    /// `epoch` is older than the retained distributions.
    pub async fn wait_for_epoch(&self, epoch: Epoch, pool: PoolId) -> Option<PoolSummary> {
        let mut max_epoch = self.subscribe();
        loop {
            max_epoch.current_epoch();
            {
                let summaries = self.summaries.lock();
                if summaries.has_epoch(&epoch) {
                    return summaries.get_pool_at_epoch(epoch, &pool).cloned();
                }
                if summaries.min_epoch().is_some_and(|min_epoch| epoch < min_epoch) {
                    return None;
                }
            }
            // `self` holds the sender, so the channel cannot close while this method runs.
            let _ = max_epoch.changed_epoch().await;
        }
    }
}

impl Default for LatestPoolSummaries {
    fn default() -> Self {
        LatestPoolSummaries::new(PoolSummaries::default())
    }
}

/// The updates of the most recent epoch of [`LatestPoolSummaries`], for a consumer that waits for
/// the distribution of an epoch.
#[derive(Debug)]
pub struct PoolSummaryUpdates {
    receiver: watch::Receiver<Epoch>,
}

impl PoolSummaryUpdates {
    /// Return the current epoch and mark it as seen.
    pub fn current_epoch(&mut self) -> Epoch {
        *self.receiver.borrow_and_update()
    }

    /// Wait for a new epoch. Return `None` when the sender closes.
    pub async fn changed_epoch(&mut self) -> Option<Epoch> {
        self.receiver.changed().await.ok()?;
        Some(self.current_epoch())
    }
}

#[cfg(test)]
mod tests {
    use amaru_kernel::Hash;

    use super::*;

    #[test]
    fn an_update_is_visible_through_every_handle() {
        let epoch = Epoch::from(42);
        let ledger = LatestPoolSummaries::new(PoolSummaries::new(epoch - 1));
        let consensus = ledger.clone();

        let pool = PoolId::new([0; 28]);
        let summary = pool_summary();
        ledger.update(epoch, BTreeMap::from([(pool, summary)]));

        assert_eq!(consensus.max_epoch(), epoch);
        assert_eq!(consensus.snapshot().get_pool_at_epoch(epoch, &pool), Some(&summary));
    }

    #[tokio::test]
    async fn subscribers_are_notified_only_when_the_most_recent_epoch_changes() {
        let epoch = Epoch::from(42);
        let summaries = LatestPoolSummaries::new(PoolSummaries::new(epoch - 1));
        let mut max_epoch = summaries.subscribe();

        summaries.update(epoch - 1, BTreeMap::new());
        let notified = tokio::select! {
            biased;
            _ = max_epoch.changed_epoch() => true,
            _ = std::future::ready(()) => false,
        };
        assert!(!notified, "the same epoch does not notify");

        summaries.update(epoch, BTreeMap::new());
        assert_eq!(max_epoch.changed_epoch().await, Some(epoch), "a new epoch notifies");
        assert_eq!(max_epoch.current_epoch(), epoch);
    }

    #[tokio::test]
    async fn waiting_for_an_epoch_returns_once_the_ledger_installs_it() {
        let epoch = Epoch::from(42);
        let summaries = LatestPoolSummaries::new(PoolSummaries::new(epoch - 1));
        let pool = PoolId::new([0; 28]);
        let summary = pool_summary();

        let waiting = tokio::spawn({
            let summaries = summaries.clone();
            async move { summaries.wait_for_epoch(epoch, pool).await }
        });
        tokio::task::yield_now().await;
        summaries.update(epoch, BTreeMap::from([(pool, summary)]));

        assert_eq!(waiting.await.ok().flatten(), Some(summary));
        assert_eq!(summaries.wait_for_epoch(epoch - 2, pool).await, None, "an older epoch is not retained");
    }

    // HELPERS

    fn pool_summary() -> PoolSummary {
        PoolSummary { vrf: Hash::new([1; 32]), active_stake: 3, stake: 2 }
    }
}
