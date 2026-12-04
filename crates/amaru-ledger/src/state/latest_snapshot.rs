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

use amaru_kernel::{Epoch, EraHistory, GlobalParameters, NetworkName, ProtocolParameters, Slot};
use amaru_ouroboros_traits::has_stake_distribution::LatestPoolSummaries;

use crate::{
    observers::SnapshotObserver,
    state::{
        MIN_LEDGER_SNAPSHOTS, StateError,
        tasks::{
            background_task::BackgroundTask, compute_rewards::ComputeRewards,
            compute_stake_distribution::ComputeStakeDistribution,
        },
    },
    store::HistoricalStores,
    summary::{rewards::RewardsSummary, stake_distribution::StakeDistribution},
};

/// The most recent snapshot of the ledger, and the stake distribution and rewards
/// computation using that snapshot.
///
/// The computation of rewards and stake distribution for epoch `e - 1` starts in epoch `e`, as
/// soon as the snapshot of `e - 1` exists, and the boundary from `e` to `e + 1` joins it.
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
    /// The protocol parameters of the epoch after the most recent snapshot, used for rewards
    /// computation.
    protocol_parameters: ProtocolParameters,
    background_task: BackgroundTask<(Option<StakeDistribution>, RewardsSummary)>,
    /// Whether the stake distribution and rewards computation of the current epoch is done.
    computed: bool,
    /// Full distribution needed for ratification while its epoch transition can still roll back.
    stake_distribution: Option<Arc<StakeDistribution>>,
    /// The epoch of a header that waits for pool summaries.
    pool_summaries_request: Option<Epoch>,
    /// The pool summaries created from the two most recent stake distributions.
    pool_summaries: LatestPoolSummaries,
    /// Observer of snapshot events.
    observer: SnapshotObserver,
}

/// Only the state of the snapshot and of its tasks: the parameters never change.
impl<HS: HistoricalStores> fmt::Debug for LatestSnapshot<HS> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LatestSnapshot")
            .field("snapshot_epoch", &self.snapshot_epoch)
            .field("tasks", &self.background_task)
            .field("computed", &self.computed)
            .field("pool_summaries_request", &self.pool_summaries_request)
            .finish()
    }
}

impl<HS: HistoricalStores> LatestSnapshot<HS> {
    /// Create the latest snapshot from the most recent one of `snapshots`.
    ///
    /// `pool_summaries` are computed from the snapshot at `epoch - 1` (where `epoch` is the epoch
    /// of the most recent snapshot).
    pub fn new(
        network: NetworkName,
        global_parameters: Arc<GlobalParameters>,
        era_history: Arc<EraHistory>,
        snapshots: Arc<HS>,
        protocol_parameters: ProtocolParameters,
        initial_stake_distribution: StakeDistribution,
        observer: SnapshotObserver,
    ) -> Self {
        let pool_summaries = LatestPoolSummaries::from(&initial_stake_distribution);
        Self {
            snapshot_epoch: snapshots.most_recent_snapshot(),
            protocol_parameters,
            background_task: BackgroundTask::new("stake distribution and rewards"),
            computed: false,
            network,
            global_parameters,
            era_history,
            snapshots,
            stake_distribution: Some(Arc::new(initial_stake_distribution)),
            pool_summaries_request: None,
            pool_summaries,
            observer,
        }
    }

    /// The epoch of the most recent snapshot.
    pub fn snapshot_epoch(&self) -> Epoch {
        self.snapshot_epoch
    }

    /// Return the full distribution of `epoch` for ratification.
    ///
    /// The distribution of epoch `e - 1` is kept until the epoch transition from `e - 1` to `e`
    /// is flushed. At this time the snapshot of `e` is final and `set_final` drops it from memory.
    ///
    /// ```text
    ///            epoch e                   ╎                epoch e+1
    ///  ─────────────────────────────────── ╎ ───────────────────────────────────────
    ///   the computation reads the          ╎   first block       the transition is
    ///   snapshot of e-1, and gives         ╎   of e+1            flushed: snapshot of e
    ///   the distribution of e-1            ╎      │                    │
    ///                                      ╎      ▼                    ▼
    ///   held by the task ──────────────────╎─▶ join_task ────────▶ set_final(e)
    ///                                      ╎   retains it here,     drops it here
    ///                                      ╎   ratification reads it
    ///                                      ╎      └── kept ───────────┘
    /// ```
    pub fn stake_distribution(&self, epoch: Epoch) -> Result<Arc<StakeDistribution>, StateError> {
        self.stake_distribution
            .as_ref()
            .filter(|distribution| distribution.epoch == epoch)
            .cloned()
            .ok_or(StateError::StakeDistributionNotAvailable(epoch))
    }

    /// The pool summaries that the stake distribution computation publishes.
    pub fn pool_summaries(&self) -> LatestPoolSummaries {
        self.pool_summaries.clone()
    }
}

/// LatestSnapshot tasks management
impl<HS: HistoricalStores> LatestSnapshot<HS> {
    /// Start the stake distribution and rewards computation of the epoch of the ledger.
    ///
    /// This does nothing when the ledger is not in the epoch after this snapshot.
    /// This happens:
    ///
    ///  - After a restart in the middle of an epoch transition. The snapshot might exist, but the
    ///    transition that gives the protocol parameters of the next epoch was not complete and the
    ///    ledger is not yet in the next epoch.
    ///  - After a failed fork switch, when the restored chain entered a new epoch fewer than k blocks
    ///    ago: its epoch transition is not flushed, so the snapshot of the epoch before does not
    ///    exist.
    ///
    /// In both cases [`Self::finalize`] starts the computation at the flush of that transition.
    pub fn start_computations(&mut self, ledger_epoch: Epoch) -> Result<(), StateError> {
        if ledger_epoch == self.computation_epoch() {
            self.spawn_stake_distribution_and_rewards_task()?;
        }
        Ok(())
    }

    /// Start the stake distribution and rewards computation for the epoch after this snapshot,
    /// unless it runs or an epoch boundary already joined it:
    ///  - Stake distribution computation use the latest snapshot
    ///  - Rewards computation use the latest snapshot and the snapshot two epochs before it.
    fn spawn_stake_distribution_and_rewards_task(&mut self) -> Result<(), StateError> {
        if self.background_task.is_running() || self.computed {
            return Ok(());
        }

        let stake_distribution = ComputeStakeDistribution::new(
            self.snapshots.for_epoch(self.snapshot_epoch)?,
            self.pool_summaries.clone(),
            self.network,
            (*self.era_history).clone(),
            self.observer.clone(),
        );
        let rewards = ComputeRewards::new(
            self.computation_epoch(),
            self.snapshots.for_epoch(self.snapshot_epoch)?,
            self.snapshots.for_epoch(self.snapshot_epoch - 2)?,
            self.network,
            (*self.global_parameters).clone(),
            self.protocol_parameters.clone(),
            (*self.era_history).clone(),
        );
        self.background_task.start(self.computation_epoch(), (stake_distribution, rewards));
        Ok(())
    }

    /// Wait for the computations of `epoch`, at the boundary out of that epoch. Retains the rotated
    /// stake distribution, and returns the computed rewards, if that computation ran.
    ///
    /// Note: there is no need to publish the latest pool summaries here since the task did it
    /// as soon as it was finished.
    pub fn wait_for_computations(&mut self, epoch: Epoch) -> Result<Option<RewardsSummary>, StateError> {
        let result = self.background_task.join(epoch)?;
        if result.is_some() {
            self.computed = true;
        }
        Ok(result.map(|(stake_distribution, rewards)| {
            self.stake_distribution = stake_distribution.map(Arc::new);
            rewards
        }))
    }

    /// Stop the computations and wait for the cancellation to be effective.
    pub fn cancel_computations(&mut self) {
        self.background_task.cancel();
    }

    /// Keep track of a request to get pool summaries in order to verify a header at slot
    /// `slot`. This can force the decision to take a snapshot, see [`Self::must_take_new_snapshot_at`].
    pub fn request_pool_summaries(&mut self, slot: Slot) {
        if let Ok(epoch) = self.era_history.slot_to_epoch_unchecked_horizon(slot) {
            self.pool_summaries_request = self.pool_summaries_request.max(Some(epoch));
        }
    }

    /// Tell the ledger state if a new snapshot must be taken, depending on the ledger tip.
    /// This is the case if:
    ///
    ///  - We are 3·k/f slots or more into the epoch of the tip.
    ///  - When a header of the next epoch waits for its stake distribution, and the ledger tip is
    ///    not yet in the stability window. This would be the case for a very sparse chain and in
    ///    that case we want to force a snapshot in order to be able to validate the headers for the
    ///    next epoch.
    pub fn must_take_new_snapshot_at(&self, tip_slot: Slot) -> bool {
        let Ok(tip_epoch) = self.era_history.slot_to_epoch_unchecked_horizon(tip_slot) else { return false };
        self.era_history.is_stable(tip_slot) || self.pool_summaries_request == Some(tip_epoch + 1)
    }

    #[cfg(test)]
    fn set_stake_distribution(&mut self, distribution: StakeDistribution) {
        self.stake_distribution = Some(Arc::new(distribution));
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
    pub fn finalize(&mut self, epoch: Epoch, protocol_parameters: &ProtocolParameters) -> Result<(), StateError> {
        self.set_final(epoch, protocol_parameters)?;
        self.spawn_stake_distribution_and_rewards_task()
    }

    /// Make the snapshot of `epoch` the latest one, now that the epoch transition into `epoch`
    /// has become stable.
    fn set_final(&mut self, epoch: Epoch, protocol_parameters: &ProtocolParameters) -> Result<(), StateError> {
        // set the new protocol parameters after the epoch transition.
        self.protocol_parameters = protocol_parameters.clone();

        // drop the stake distribution for epoch `epoch - 1` since that distribution was only used
        // for the ratifications needed to go from `epoch - 1` into `epoch`.
        if self.stake_distribution.as_ref().is_some_and(|distribution| distribution.epoch < epoch) {
            self.stake_distribution = None;
        }

        // set the new snapshot epoch, the computations for the new epoch have not started yet
        if self.snapshot_epoch != epoch {
            debug_assert!(
                !self.background_task.is_running(),
                "no computation runs at the finalization of {epoch}: {self:?}"
            );
            self.snapshot_epoch = epoch;
            self.computed = false;
        }

        // A new snapshot has been taken, prune the snapshots that aren't necessary anymore.
        self.snapshots.prune(self.computation_epoch() - MIN_LEDGER_SNAPSHOTS)?;

        // The consensus validates headers in order, so a request is for the first header that
        // needs a stake distribution not computed yet: this snapshot gives that distribution.
        self.pool_summaries_request = None;
        Ok(())
    }

    /// Record the state of the snapshot before a rollback, so that a failed fork switch can
    /// restore it with [`Self::recover`].
    pub fn roll_back(&self) -> BeforeRollback {
        BeforeRollback { snapshot_epoch: self.snapshot_epoch, computed: self.computed }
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
        self.snapshot_epoch > before.snapshot_epoch
    }

    /// The epoch after this snapshot: the stake distribution and rewards computation that reads
    /// the snapshot runs during that epoch.
    fn computation_epoch(&self) -> Epoch {
        self.snapshot_epoch + 1
    }
}

/// The latest snapshot as a rollback found it, held until the fork switch ends.
#[derive(Debug)]
pub(super) struct BeforeRollback {
    /// The epoch of the most recent snapshot, before the rollback.
    snapshot_epoch: Epoch,
    /// Whether the computation was done, before the rollback.
    computed: bool,
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use amaru_kernel::{PREPROD_DEFAULT_PROTOCOL_PARAMETERS, PREPROD_ERA_HISTORY, PREPROD_GLOBAL_PARAMETERS};

    use super::*;
    use crate::store::{ReadStore, Snapshot, StoreError};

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

        // If we start the computations now, we should observe them as running.
        latest.start_computations(E).unwrap();
        assert!(latest.background_task.is_running(), "the computation of E reads the snapshot of E-1");

        latest.cancel_computations();
    }

    #[test]
    fn after_an_interrupted_epoch_transition_the_computation_starts_at_the_flush() {
        // The snapshot of E-1 exists, but the transition into E is not complete: the ledger is
        // still in E-1, the epoch of the snapshot.
        let mut latest = latest_snapshot(E);

        // In that case the node starts the computations an epoch which is not yet E
        latest.start_computations(E - 1).unwrap();
        // So the computation for epoch E should not start
        assert!(!latest.background_task.is_running(), "the protocol parameters of E are not known");
        // And the stake distribution for E - 2 should still be available to allow the transition
        // E-1 -> E to be executed
        assert!(latest.stake_distribution(E - 2).is_ok(), "the E-1 -> E transition ratifies with this distribution");

        // The first block of E computes the transition again, and its flush ends the epoch E - 1.
        latest.finalize(E - 1, &PREPROD_DEFAULT_PROTOCOL_PARAMETERS).unwrap();

        // The latest snapshot epoch is still E - 1
        assert_eq!(latest.snapshot_epoch(), E - 1);

        // But now computation for epoch E can start and it will use the protocol parameters for E
        // that were passed to `finalize`.
        assert!(latest.background_task.is_running(), "the computation of E starts with the parameters of E");
        latest.cancel_computations();
    }

    #[test]
    fn a_slot_past_the_stability_window_forces_a_snapshot() {
        let latest = latest_snapshot(E);
        assert!(!latest.must_take_new_snapshot_at(first_slot_of(E)), "the tip is before the stability window");
        assert!(latest.must_take_new_snapshot_at(stable_slot_of(E)), "the tip is 3·k/f slots or more into its epoch");
    }

    #[test]
    fn a_request_for_the_next_epoch_forces_the_creation_of_a_new_snapshot() {
        // The tip entered E, and the transition E-1 -> E is not yet flushed: the latest snapshot is E-2.
        let mut latest = latest_snapshot(E - 1);
        let tip = first_slot_of(E);
        assert!(!latest.must_take_new_snapshot_at(tip), "not in stability window yet");

        // A header of E+1 needs the stake distribution of E-1.
        latest.request_pool_summaries(first_slot_of(E + 1));

        // In this case we must take a snapshot even if the ledger tip hasn't moved because the
        // header slot proves that we are way past the stability window and we are going to require
        // a snapshot of E - 1 to validate the header, even if that snapshot is not fully stable.
        assert!(latest.must_take_new_snapshot_at(tip));
    }

    #[test]
    fn a_stake_distribution_request_forces_a_snapshot_when_the_tip_is_in_the_epoch_before_the_header() {
        // This case tests a particularly sparse chain where no blocks might arrive
        // for almost two epochs.
        let mut latest = latest_snapshot(E);
        assert!(!latest.must_take_new_snapshot_at(first_slot_of(E)), "there is no request");

        // A header of E+2 waits for its stake distribution.
        latest.request_pool_summaries(first_slot_of(E + 2));
        assert!(!latest.must_take_new_snapshot_at(first_slot_of(E)), "the tip is too early: no snapshot");
        assert!(
            latest.must_take_new_snapshot_at(first_slot_of(E + 1)),
            "now we are in the epoch before the one requested for the header: time to take a snapshot"
        );
    }

    #[test]
    fn the_latest_requested_epoch_remains() {
        let mut latest = latest_snapshot(E);

        latest.request_pool_summaries(first_slot_of(E + 2));
        latest.request_pool_summaries(first_slot_of(E + 1));
        assert!(!latest.must_take_new_snapshot_at(first_slot_of(E)), "the request for E+1 did not replace E+2");
        assert!(latest.must_take_new_snapshot_at(first_slot_of(E + 1)));
    }

    #[test]
    fn a_new_snapshot_clears_the_stake_distribution_request() {
        let mut latest = latest_snapshot(E);
        // A header of E+2 needs the stake distribution of E, which comes from the snapshot of E.
        latest.request_pool_summaries(first_slot_of(E + 2));
        let tip = first_slot_of(E + 1);
        assert!(latest.must_take_new_snapshot_at(tip));

        latest.set_final(E, &PREPROD_DEFAULT_PROTOCOL_PARAMETERS).unwrap();
        assert!(!latest.must_take_new_snapshot_at(tip), "the snapshot gives the distribution for the header");
    }

    #[test]
    fn finalizing_a_snapshot_releases_the_older_full_distributions() {
        let parameters = &PREPROD_DEFAULT_PROTOCOL_PARAMETERS;
        let mut latest = latest_snapshot(E);
        // The computation of E gives the distribution of E-1, for the ratification at the end of E.
        latest.set_stake_distribution(stake_distribution_at(E - 1));

        latest.set_final(E - 1, parameters).unwrap();
        assert!(latest.stake_distribution(E - 1).is_ok(), "the distribution of the snapshot epoch stays");

        latest.set_final(E, parameters).unwrap();
        assert_eq!(latest.snapshot_epoch(), E);
        assert!(latest.stake_distribution(E - 1).is_err(), "an older distribution is released");
    }

    // HELPERS

    /// The epoch of the ledger in these tests, on the preprod network.
    const E: Epoch = Epoch::new(160);

    /// Create the `LatestSnapshot` of a ledger in `ledger_epoch`, as the start of the node does:
    /// the latest snapshot is the snapshot of `ledger_epoch - 1`, and the retained stake
    /// distribution is the distribution of `ledger_epoch - 2`.
    fn latest_snapshot(ledger_epoch: Epoch) -> LatestSnapshot<ConstSnapshots> {
        let snapshots = [ledger_epoch - 3, ledger_epoch - 2, ledger_epoch - 1].map(|epoch| ConstSnapshot { epoch });
        LatestSnapshot::new(
            NetworkName::Preprod,
            Arc::new(PREPROD_GLOBAL_PARAMETERS.clone()),
            Arc::new(PREPROD_ERA_HISTORY.clone()),
            Arc::new(ConstSnapshots(Mutex::new(snapshots.to_vec()))),
            PREPROD_DEFAULT_PROTOCOL_PARAMETERS.clone(),
            stake_distribution_at(ledger_epoch - 2),
            SnapshotObserver::default(),
        )
    }

    fn first_slot_of(epoch: Epoch) -> Slot {
        PREPROD_ERA_HISTORY.epoch_bounds(epoch).unwrap().start
    }

    /// A slot more than 3·k/f slots into `epoch`.
    fn stable_slot_of(epoch: Epoch) -> Slot {
        Slot::from(u64::from(first_slot_of(epoch)) + 200_000)
    }

    fn stake_distribution_at(epoch: Epoch) -> StakeDistribution {
        StakeDistribution { epoch, ..Default::default() }
    }

    struct ConstSnapshots(Mutex<Vec<ConstSnapshot>>);

    #[derive(Clone, Debug)]
    struct ConstSnapshot {
        epoch: Epoch,
    }

    impl ReadStore for ConstSnapshot {}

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
