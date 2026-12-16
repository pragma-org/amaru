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
use amaru_ouroboros_traits::has_stake_distribution::PoolSummaries;

use crate::{
    epoch_transition::{Computed, Rewards},
    observers::SnapshotObserver,
    state::{
        MIN_LEDGER_SNAPSHOTS, StateError,
        tasks::{
            background_task::{BackgroundTask, Cancellable, Runnable},
            compute_rewards::ComputeRewards,
            compute_stake_distribution::ComputeStakeDistribution,
        },
    },
    store::HistoricalStores,
    summary::stake_distribution::StakeDistribution,
};

/// The most recent snapshot of the ledger, and the stake distribution and rewards
/// computation using that snapshot.
///
/// The computation of rewards and stake distribution for epoch `e - 1` starts in epoch `e`, as
/// soon as the snapshot of `e - 1` exists, and the boundary from `e` to `e + 1` joins it.
/// Once joined, its immutable outputs remain cached in `background_task` for reuse across any
/// rollbacks until the transition into `e + 1` is flushed to disk via [`Self::finalize`].
pub(super) struct LatestSnapshot<HS>
where
    HS: HistoricalStores,
{
    network: NetworkName,
    global_parameters: Arc<GlobalParameters>,
    era_history: Arc<EraHistory>,
    snapshots: Arc<HS>,
    /// The epoch of the most recent snapshot.
    snapshot_epoch: Epoch,
    background_task: BackgroundTask<(Arc<StakeDistribution>, Option<Rewards<Computed>>)>,
    /// Callback invoked whenever a new stake distribution's pool summaries are available.
    on_stake_dist_updated: Arc<dyn Fn(PoolSummaries) + Send + Sync>,
    /// Observer of snapshot events.
    observer: SnapshotObserver,
}

/// Only the state of the snapshot and of its tasks: the parameters never change.
impl<HS: HistoricalStores> fmt::Debug for LatestSnapshot<HS> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LatestSnapshot")
            .field("snapshot_epoch", &self.snapshot_epoch)
            .field("tasks", &self.background_task)
            .finish()
    }
}

impl<HS: HistoricalStores> LatestSnapshot<HS> {
    /// Create the latest snapshot from the most recent one of `snapshots`.
    ///
    /// Publishes `initial_stake_distribution`'s pool summaries immediately via
    /// `on_stake_dist_updated`. When restarting mid-transition (e.g. bootstrap or crash at
    /// `SnapshotTaken`, where `ledger_epoch == snapshot_epoch`), seeds the task as ready with
    /// `initial_stake_distribution` for the upcoming transition's ratification; otherwise drops it
    /// immediately so the next epoch's background computation runs without holding two full
    /// distributions in memory.
    #[expect(clippy::too_many_arguments)]
    pub fn new(
        network: NetworkName,
        global_parameters: Arc<GlobalParameters>,
        era_history: Arc<EraHistory>,
        snapshots: Arc<HS>,
        initial_stake_distribution: StakeDistribution,
        ledger_epoch: Epoch,
        observer: SnapshotObserver,
        on_stake_dist_updated: impl Fn(PoolSummaries) + Send + Sync + 'static,
    ) -> Self {
        let on_stake_dist_updated: Arc<dyn Fn(PoolSummaries) + Send + Sync> = Arc::new(on_stake_dist_updated);
        on_stake_dist_updated((&initial_stake_distribution).into());

        let snapshot_epoch = snapshots.most_recent_snapshot();
        let background_task = if ledger_epoch == snapshot_epoch {
            BackgroundTask::ready("stake distribution and rewards", (Arc::new(initial_stake_distribution), None))
        } else {
            BackgroundTask::new("stake distribution and rewards")
        };

        Self {
            snapshot_epoch,
            background_task,
            network,
            global_parameters,
            era_history,
            snapshots,
            on_stake_dist_updated,
            observer,
        }
    }

    /// The epoch of the most recent snapshot.
    pub fn snapshot_epoch(&self) -> Epoch {
        self.snapshot_epoch
    }
}

/// LatestSnapshot tasks management
impl<HS: HistoricalStores> LatestSnapshot<HS> {
    /// Start the stake distribution and rewards computation of the epoch of the ledger.
    ///
    /// This does nothing when the ledger is not in the epoch after this snapshot (e.g. after a
    /// restart in the middle of an epoch transition where the snapshot exists, but the transition
    /// that gives the protocol parameters of the next epoch is not complete yet). In that case
    /// [`Self::finalize`] starts the computation when that transition flushes.
    pub fn start_computations(
        &mut self,
        ledger_epoch: Epoch,
        protocol_parameters: ProtocolParameters,
    ) -> Result<(), StateError> {
        if ledger_epoch == self.computation_epoch() {
            self.spawn_stake_distribution_and_rewards_task(protocol_parameters)?;
        }
        Ok(())
    }

    /// Start the stake distribution and rewards computation for the epoch after this snapshot:
    ///  - Stake distribution computation uses the latest snapshot
    ///  - Rewards computation uses the latest snapshot and the snapshot two epochs before it.
    ///
    /// Precondition: the background task must be idle (either at startup or right after
    /// [`Self::set_final`] cleared the previous epoch's task).
    fn spawn_stake_distribution_and_rewards_task(
        &mut self,
        protocol_parameters: ProtocolParameters,
    ) -> Result<(), StateError> {
        debug_assert!(
            self.background_task.is_idle(),
            "invariant violation: starting a background computation while one is still active: {self:?}"
        );

        let previous_epoch_snapshot = Arc::new(self.snapshots.for_epoch(self.snapshot_epoch)?);
        let stake_distribution = ComputeStakeDistribution::new(
            previous_epoch_snapshot.clone(),
            self.on_stake_dist_updated.clone(),
            self.network,
            (*self.era_history).clone(),
            self.observer.clone(),
        );
        let rewards = ComputeRewards::new(
            self.computation_epoch(),
            previous_epoch_snapshot,
            self.snapshots.for_epoch(self.snapshot_epoch - 2)?,
            self.network,
            (*self.global_parameters).clone(),
            protocol_parameters,
            (*self.era_history).clone(),
        );
        self.background_task.start(move |cancellable: Cancellable| {
            let stake_distribution = stake_distribution.run(cancellable.clone())?;
            let rewards = rewards.run(cancellable)?;
            Ok((Arc::new(stake_distribution), Some(rewards)))
        });
        Ok(())
    }

    /// Wait for the running background computation (if any), cache its immutable results in the
    /// task, and return clones of the rotated stake distribution and computed rewards.
    ///
    /// Subsequent calls before [`Self::finalize`] (e.g. after rolling back across the boundary or
    /// recovering from a failed fork switch) reuse the cached values without re-running the
    /// background computation.
    pub fn wait_for_computations(&mut self) -> Result<(Arc<StakeDistribution>, Option<Rewards<Computed>>), StateError> {
        self.background_task.join()?.cloned().ok_or(StateError::StakeDistributionNotAvailable(self.snapshot_epoch))
    }

    /// Stop the computations and wait for the cancellation to be effective.
    pub fn cancel_computations(&mut self) {
        self.background_task.cancel();
    }
}

/// LatestSnapshot lifecycle
impl<HS: HistoricalStores> LatestSnapshot<HS> {
    /// Take the final snapshot of `epoch`, once the stable store holds it, then start the stake
    /// distribution and rewards computation that reads it. A rollback can no longer change that
    /// snapshot.
    ///
    /// `protocol_parameters` are the parameters of the epoch after `epoch`, as the flushed
    /// transition left them.
    pub fn finalize(&mut self, epoch: Epoch, protocol_parameters: ProtocolParameters) -> Result<(), StateError> {
        self.set_final(epoch)?;
        self.spawn_stake_distribution_and_rewards_task(protocol_parameters)
    }

    /// Make the snapshot of `epoch` the latest one, now that the epoch transition into `epoch`
    /// has become stable, and drop the previous epoch's cached transition inputs.
    fn set_final(&mut self, epoch: Epoch) -> Result<(), StateError> {
        self.background_task.clear();
        self.snapshot_epoch = epoch;

        // A new snapshot has been taken, prune the snapshots that aren't necessary anymore.
        self.snapshots.prune(self.computation_epoch() - MIN_LEDGER_SNAPSHOTS)?;
        Ok(())
    }

    /// The epoch after this snapshot: the stake distribution and rewards computation that reads
    /// the snapshot runs during that epoch.
    fn computation_epoch(&self) -> Epoch {
        self.snapshot_epoch + 1
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use amaru_kernel::{PREPROD_DEFAULT_PROTOCOL_PARAMETERS, PREPROD_ERA_HISTORY, PREPROD_GLOBAL_PARAMETERS};

    use super::*;
    use crate::{
        epoch_transition::GovernanceActivity,
        store::{ReadStore, Snapshot, StoreError},
    };

    // In each test the ledger is in epoch `E`, and the latest snapshot is the snapshot of `E - 1`:
    //
    //        epoch E-2     ╎     epoch E-1     ╎      epoch E      ╎     epoch E+1
    //   ────────────────── ╎ ───────────────── ╎ ───────────────── ╎ ─────────────────
    //    retained stake    ╎  latest snapshot  ╎  ledger tip, and  ╎
    //    distribution      ╎                   ╎  computation      ╎

    #[test]
    fn the_latest_snapshot_is_the_snapshot_of_the_epoch_before_the_ledger() {
        let latest = latest_snapshot(E);
        assert_eq!(latest.snapshot_epoch(), E - 1);
        assert_eq!(latest.computation_epoch(), E, "the epoch for which a new computation must start");
    }

    #[test]
    fn after_a_usual_start_the_computation_starts_immediately() {
        // The transition into E is complete: the ledger is in the epoch after the snapshot.
        let mut latest = latest_snapshot(E);
        assert!(latest.background_task.is_idle(), "initial distribution is not retained");

        // If we start the computations now, we should observe them as running.
        latest.start_computations(E, PREPROD_DEFAULT_PROTOCOL_PARAMETERS.clone()).unwrap();
        assert!(latest.background_task.is_running(), "the computation of E reads the snapshot of E-1");

        latest.cancel_computations();
    }

    #[test]
    fn after_an_interrupted_epoch_transition_the_computation_starts_at_the_flush() {
        // The snapshot of E-1 exists, but the transition into E is not complete: the ledger is
        // still in E-1, the epoch of the snapshot.
        let mut latest = latest_snapshot_with_ledger_epoch(E, E - 1);

        // In that case the node starts the computations in an epoch which is not yet E
        latest.start_computations(E - 1, PREPROD_DEFAULT_PROTOCOL_PARAMETERS.clone()).unwrap();
        // So the computation for epoch E should not start, and the initial distribution stays ready
        assert!(!latest.background_task.is_running(), "the protocol parameters of E are not known");
        assert!(latest.background_task.is_ready());

        // The first block of E computes the transition again, and its flush ends the epoch E - 1.
        latest.finalize(E - 1, PREPROD_DEFAULT_PROTOCOL_PARAMETERS.clone()).unwrap();

        // The latest snapshot epoch is still E - 1
        assert_eq!(latest.snapshot_epoch(), E - 1);

        // But now computation for epoch E can start and it will use the protocol parameters for E
        // that were passed to `finalize`.
        assert!(latest.background_task.is_running(), "the computation of E starts with the parameters of E");
        latest.cancel_computations();
    }

    #[test]
    fn ready_inputs_are_reused_until_finalized_and_dropped_on_set_final() {
        let mut latest = latest_snapshot_with_ledger_epoch(E, E - 1);

        let (first, first_rewards) = latest.wait_for_computations().unwrap();
        let (second, second_rewards) = latest.wait_for_computations().unwrap();
        assert!(Arc::ptr_eq(&first, &second), "repeated waits before finalize reuse the same Arc");
        assert!(first_rewards.is_none() && second_rewards.is_none());

        latest.set_final(E - 1).unwrap();
        assert!(latest.background_task.is_idle(), "set_final drops previous inputs before spawning");
        assert!(latest.wait_for_computations().is_err());
    }

    // HELPERS

    /// The epoch of the ledger in these tests, on the preprod network.
    const E: Epoch = Epoch::new(160);

    /// Create the `LatestSnapshot` of a ledger in `ledger_epoch`, as the start of the node does:
    /// the latest snapshot is the snapshot of `ledger_epoch - 1`.
    fn latest_snapshot(ledger_epoch: Epoch) -> LatestSnapshot<ConstSnapshots> {
        latest_snapshot_with_ledger_epoch(ledger_epoch, ledger_epoch)
    }

    fn latest_snapshot_with_ledger_epoch(
        snapshot_next_epoch: Epoch,
        ledger_epoch: Epoch,
    ) -> LatestSnapshot<ConstSnapshots> {
        let snapshots = [snapshot_next_epoch - 3, snapshot_next_epoch - 2, snapshot_next_epoch - 1]
            .map(|epoch| ConstSnapshot { epoch });
        LatestSnapshot::new(
            NetworkName::Preprod,
            Arc::new(PREPROD_GLOBAL_PARAMETERS.clone()),
            Arc::new(PREPROD_ERA_HISTORY.clone()),
            Arc::new(ConstSnapshots(Mutex::new(snapshots.to_vec()))),
            StakeDistribution { epoch: snapshot_next_epoch - 2, ..Default::default() },
            ledger_epoch,
            SnapshotObserver::default(),
            |_| {},
        )
    }

    struct ConstSnapshots(Mutex<Vec<ConstSnapshot>>);

    #[derive(Clone, Debug)]
    struct ConstSnapshot {
        epoch: Epoch,
    }

    impl ReadStore for ConstSnapshot {
        /// A background computation starts with querying the governance activity.
        /// We fail here instead of returning a panic so that canceling the computation in a test
        /// like after_a_usual_start_the_computation_starts_immediately works even if the
        /// computations were already started by the background task.
        fn governance_activity(&self) -> Result<GovernanceActivity, StoreError> {
            Err(StoreError::missing::<GovernanceActivity>("governance activity"))
        }
    }

    impl Snapshot for ConstSnapshot {
        fn epoch(&self) -> Epoch {
            self.epoch
        }
    }

    impl HistoricalStores for ConstSnapshots {
        type Snapshot = ConstSnapshot;

        fn snapshots(&self) -> Result<Vec<Epoch>, StoreError> {
            Ok(self.0.lock().unwrap().iter().map(|s| s.epoch).collect())
        }

        fn prune(&self, minimum_epoch: Epoch) -> Result<(), StoreError> {
            self.0.lock().unwrap().retain(|s| s.epoch >= minimum_epoch);
            Ok(())
        }

        fn for_epoch(&self, epoch: Epoch) -> Result<Self::Snapshot, StoreError> {
            self.0
                .lock()
                .unwrap()
                .iter()
                .find(|s| s.epoch == epoch)
                .ok_or(StoreError::missing::<Epoch>("snapshot"))
                .cloned()
        }
    }
}
