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

use std::{fmt, sync::Arc};

use amaru_kernel::{Epoch, EraHistory, GlobalParameters, NetworkName, ProtocolParameters};
use amaru_ouroboros_traits::has_stake_distribution::LatestPoolSummaries;

use crate::{
    observers::LedgerObservers,
    state::{
        StateError,
        tasks::{
            background_task::BackgroundTask,
            compute_rewards::ComputeRewards,
            compute_stake_distribution::{ComputeStakeDistribution, compute_stake_distribution},
        },
    },
    store::HistoricalStores,
    summary::{rewards::RewardsSummary, stake_distribution::StakeDistribution},
};

/// The most recent final snapshot of the ledger, and the stake distribution and rewards
/// computation that reads it.
///
/// The computation of rewards and stake distribution for epoch `e - 1` starts 3·k/f slots into
/// epoch `e`, and the boundary from `e` to `e + 1` joins it.
pub(super) struct LatestSnapshot {
    network: NetworkName,
    global_parameters: Arc<GlobalParameters>,
    era_history: Arc<EraHistory>,
    /// The epoch of the most recent snapshot.
    epoch: Epoch,
    tasks: BackgroundTask<(Option<StakeDistribution>, RewardsSummary)>,
    /// Whether the stake distribution and rewards computation of the current epoch is done.
    computed: bool,
    /// Full distribution needed for ratification while its epoch transition can still roll back.
    stake_distribution: Option<Arc<StakeDistribution>>,
    /// The pool summaries created from the two most recent stake distributions.
    ///
    /// In epoch `e`, they are the distributions of epochs `e - 3` and `e - 2`, and used to validate
    /// the headers of epochs `e - 1` and `e`. The background task updates them as soon as it
    /// computes the next distribution.
    pool_summaries: LatestPoolSummaries,
    /// Observers of ledger events.
    observers: LedgerObservers,
}

/// Only the state of the snapshot and of its tasks: the parameters never change.
impl fmt::Debug for LatestSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LatestSnapshot")
            .field("epoch", &self.epoch)
            .field("tasks", &self.tasks)
            .field("computed", &self.computed)
            .finish()
    }
}

impl LatestSnapshot {
    /// Create the final snapshot of `epoch`, retaining only the initial distribution's pool summaries.
    pub fn new(
        epoch: Epoch,
        network: NetworkName,
        global_parameters: Arc<GlobalParameters>,
        era_history: Arc<EraHistory>,
        pool_summaries: LatestPoolSummaries,
        observers: LedgerObservers,
    ) -> Self {
        Self {
            epoch,
            tasks: BackgroundTask::new("stake distribution and rewards"),
            computed: false,
            network,
            global_parameters,
            era_history,
            stake_distribution: None,
            pool_summaries,
            observers,
        }
    }

    /// The epoch of the most recent snapshot.
    pub fn epoch(&self) -> Epoch {
        self.epoch
    }

    /// Return the full distribution for ratification. After bootstrap or a restart during an
    /// epoch transition, only the pool summaries remain, so reconstruct it from the final snapshot.
    pub fn stake_distribution(
        &mut self,
        epoch: Epoch,
        snapshots: &impl HistoricalStores,
    ) -> Result<Arc<StakeDistribution>, StateError> {
        if let Some(distribution) = &self.stake_distribution
            && distribution.epoch == epoch
        {
            return Ok(distribution.clone());
        }
        let distribution = compute_stake_distribution(
            &snapshots.for_epoch(epoch)?,
            self.network,
            &self.era_history,
            self.observers.on_ledger_snapshot.as_deref(),
            |_| {},
        )?;
        Ok(self.install_stake_distribution(distribution))
    }

    #[cfg(any(test, feature = "test-utils"))]
    pub fn retained_stake_distribution(&self) -> Option<std::sync::Weak<StakeDistribution>> {
        self.stake_distribution.as_ref().map(Arc::downgrade)
    }

    /// Retain the full distribution for ratification, and add its compact projection to the latest
    /// pool summaries.
    fn install_stake_distribution(&mut self, distribution: StakeDistribution) -> Arc<StakeDistribution> {
        let (epoch, new_summaries) = distribution.get_pool_summaries();
        self.pool_summaries.update(epoch, new_summaries);
        self.retain_stake_distribution(distribution)
    }

    /// Retain the full distribution for ratification, until the next finalization releases it.
    fn retain_stake_distribution(&mut self, distribution: StakeDistribution) -> Arc<StakeDistribution> {
        let distribution = Arc::new(distribution);
        self.stake_distribution = Some(distribution.clone());
        distribution
    }
}

/// LatestSnapshot tasks management
impl LatestSnapshot {
    /// Start the stake distribution and rewards computation for the epoch after this snapshot,
    /// unless it runs or an epoch boundary already joined it. Rewards use this snapshot and the
    /// snapshot two epochs before it.
    pub fn spawn_stake_distribution_and_rewards_task(
        &mut self,
        snapshots: Arc<impl HistoricalStores>,
        protocol_parameters: &ProtocolParameters,
        observers: &LedgerObservers,
    ) -> Result<(), StateError> {
        if self.tasks.is_running() || self.computed {
            return Ok(());
        }

        let stake_distribution = ComputeStakeDistribution::new(
            snapshots.for_epoch(self.epoch)?,
            self.pool_summaries.clone(),
            self.network,
            (*self.era_history).clone(),
            observers.on_ledger_snapshot.clone(),
        );
        let rewards = ComputeRewards::new(
            self.current_epoch(),
            snapshots.for_epoch(self.epoch)?,
            snapshots.for_epoch(self.epoch - 2)?,
            self.network,
            (*self.global_parameters).clone(),
            protocol_parameters.clone(),
            (*self.era_history).clone(),
        );
        self.tasks.start(self.current_epoch(), (stake_distribution, rewards));
        Ok(())
    }

    /// Wait for the computation of `epoch`, at the boundary out of that epoch. Retains the rotated
    /// stake distribution, and returns the computed rewards, if that computation ran. The task
    /// already added the rotated distribution to the latest pool summaries.
    pub fn join_task(&mut self, epoch: Epoch) -> Result<Option<RewardsSummary>, StateError> {
        let result = self.tasks.join(epoch)?;
        if result.is_some() {
            self.computed = true;
        }
        Ok(result.map(|(stake_distribution, rewards)| {
            if let Some(distribution) = stake_distribution {
                self.retain_stake_distribution(distribution);
            }
            rewards
        }))
    }

    /// Stop the computation and wait for it.
    pub fn cancel_tasks(&mut self) {
        self.tasks.cancel();
    }
}

/// LatestSnapshot lifecycle
impl LatestSnapshot {
    /// Take the final snapshot of `epoch`, once the stable store holds it:
    ///
    ///  - Final(epoch) -> Final(epoch): the transition out of `epoch` resumes after a restart, and
    ///    the stable store took the snapshot of `epoch` before that restart.
    ///  - Final(epoch - 1) -> Final(epoch): the new final snapshot becomes the latest one.
    ///
    /// Release older full distributions: the transition that used them for ratification is now
    /// stable. A distribution of `epoch` remains available for the next transition.
    pub fn finalize(&mut self, epoch: Epoch) {
        if self.stake_distribution.as_ref().is_some_and(|distribution| distribution.epoch < epoch) {
            self.stake_distribution = None;
        }
        if self.epoch != epoch {
            debug_assert!(!self.tasks.is_running(), "no computation runs at the finalization of {epoch}: {self:?}");
            self.epoch = epoch;
            self.computed = false;
        }
    }

    /// Record the state of the snapshot before a rollback, so that a failed fork switch can
    /// restore it with [`Self::recover`].
    pub fn roll_back(&self) -> BeforeRollback {
        BeforeRollback { epoch: self.epoch, computed: self.computed }
    }

    /// End a failed fork switch, once the volatile state of the old chain is back. A replay that
    /// crossed an epoch boundary joined the computation, but the old chain did not cross that
    /// boundary: it needs the computation again.
    pub fn recover(&mut self, before: &BeforeRollback) {
        self.computed = before.computed;
    }

    /// True when the replay flushed an epoch transition to the stable store. The state before the
    /// rollback cannot be restored over it.
    pub fn is_finalized_since(&self, before: &BeforeRollback) -> bool {
        self.epoch > before.epoch
    }

    /// The epoch of the computation that reads this snapshot.
    fn current_epoch(&self) -> Epoch {
        self.epoch + 1
    }
}

/// The latest snapshot as a rollback found it, held until the fork switch ends.
#[derive(Debug)]
pub(super) struct BeforeRollback {
    /// The epoch of the most recent snapshot, before the rollback.
    epoch: Epoch,
    /// Whether the computation was done, before the rollback.
    computed: bool,
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use amaru_kernel::{Hash, PREPROD_ERA_HISTORY, PREPROD_GLOBAL_PARAMETERS, PoolId};
    use amaru_ouroboros_traits::PoolSummary;

    use super::*;

    #[test]
    fn installing_a_new_distribution_keeps_only_its_epoch_and_predecessor() {
        let epoch = Epoch::from(42);
        let mut latest = latest_snapshot(epoch);
        latest.install_stake_distribution(StakeDistribution { epoch: epoch - 1, ..Default::default() });

        let pool = PoolId::new([0; 28]);
        let previous = PoolSummary { vrf: Hash::new([1; 32]), active_stake: 3, stake: 2 };
        latest.pool_summaries.update(epoch - 1, BTreeMap::from([(pool, previous)]));
        latest.install_stake_distribution(StakeDistribution { epoch, ..Default::default() });

        let summaries = latest.pool_summaries.snapshot();
        assert_eq!(summaries.min_epoch(), Some(epoch - 1));
        assert_eq!(summaries.max_epoch(), epoch);
        assert_eq!(summaries.get_pool_at_epoch(epoch - 1, &pool), Some(&previous));
        assert!(!summaries.has_epoch(&(epoch - 2)));
    }

    #[test]
    fn finalizing_a_snapshot_releases_the_older_full_distributions() {
        let epoch = Epoch::from(42);
        let mut latest = latest_snapshot(epoch - 1);
        latest.install_stake_distribution(StakeDistribution { epoch: epoch - 2, ..Default::default() });
        latest.install_stake_distribution(StakeDistribution { epoch: epoch - 1, ..Default::default() });

        latest.finalize(epoch - 1);
        assert!(latest.retained_stake_distribution().is_some(), "the distribution of the snapshot epoch stays");

        latest.finalize(epoch);
        assert_eq!(latest.epoch(), epoch);
        assert!(latest.retained_stake_distribution().is_none(), "an older distribution is released");
    }

    // HELPERS

    fn latest_snapshot(epoch: Epoch) -> LatestSnapshot {
        let stake_distribution = StakeDistribution { epoch: epoch - 2, ..Default::default() };

        LatestSnapshot::new(
            epoch,
            NetworkName::Preprod,
            Arc::new(PREPROD_GLOBAL_PARAMETERS.clone()),
            Arc::new(PREPROD_ERA_HISTORY.clone()),
            LatestPoolSummaries::from(stake_distribution),
            LedgerObservers::default(),
        )
    }
}
