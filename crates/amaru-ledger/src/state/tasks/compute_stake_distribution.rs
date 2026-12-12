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

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use amaru_kernel::{Epoch, EraHistory, NetworkName};
use amaru_observability::{info, info_span};
use amaru_ouroboros_traits::has_stake_distribution::PoolSummaries;
use num::CheckedSub;

use crate::{
    StakeDistribution, StakeSummary,
    observers::SnapshotObserver,
    state::{
        StateError,
        tasks::background_task::{Cancellable, Runnable},
    },
    store::{HistoricalStores, Snapshot},
    summary::governance::GovernanceSummary,
};

/// Compute, during epoch `e`, the stake distribution to be used for epoch `e + 1` using a snapshot
/// of epoch `e - 1`.
pub(crate) struct ComputeStakeDistribution<PreviousSnapshot> {
    /// Snapshot of the previous epoch; source of the rotated stake distribution as well as the
    /// block issuers and pots for the rewards calculation.
    previous_epoch_snapshot: PreviousSnapshot,
    /// Callback invoked with the computed pool summaries to publish them to consumers.
    on_stake_dist_updated: Arc<dyn Fn(PoolSummaries) + Send + Sync>,
    network: NetworkName,
    era_history: EraHistory,
    observer: SnapshotObserver,
}

impl<PreviousSnapshot> ComputeStakeDistribution<PreviousSnapshot> {
    pub fn new(
        previous_epoch_snapshot: PreviousSnapshot,
        on_stake_dist_updated: Arc<dyn Fn(PoolSummaries) + Send + Sync>,
        network: NetworkName,
        era_history: EraHistory,
        observer: SnapshotObserver,
    ) -> Self {
        Self { previous_epoch_snapshot, on_stake_dist_updated, network, era_history, observer }
    }
}

impl<PreviousSnapshot: Snapshot> Runnable<Option<StakeDistribution>> for ComputeStakeDistribution<PreviousSnapshot> {
    /// Compute the stake distribution from the previous epoch and publish its pool summaries via
    /// the callback, which wakes consumers waiting for its epoch.
    fn run(self, cancellable: Cancellable) -> Result<Option<StakeDistribution>, StateError> {
        cancellable.check_cancelled()?;
        let distribution = compute_stake_distribution(
            &self.previous_epoch_snapshot,
            self.network,
            &self.era_history,
            self.observer.clone(),
            |_| {},
        )?;
        cancellable.check_cancelled()?;

        (self.on_stake_dist_updated)((&distribution).into());

        info!(ledger::stake_distribution::ROTATE, new_stake_distribution = self.previous_epoch_snapshot.epoch());
        Ok(Some(distribution))
    }
}

/// Compute a new stake distribution, retrieved from the new `StakeSummary`.
pub(in crate::state) fn compute_stake_distribution(
    snapshot: &impl Snapshot,
    network: NetworkName,
    era_history: &EraHistory,
    observer: SnapshotObserver,
    notify_progress: impl FnMut(f64),
) -> Result<StakeDistribution, StateError> {
    info_span!(ledger::stake_distribution::COMPUTE, epoch = snapshot.epoch(),).in_scope(|| {
        let summary =
            StakeSummary::new(snapshot, GovernanceSummary::new(snapshot, era_history)?, network, notify_progress)
                .map_err(StateError::Storage)?;

        // Opt-in: show the full summary (incl. accounts) by reference before we only
        // retain the slim in-memory distribution. Observer clones individual fields if needed.
        observer.notify(&summary);
        Ok(summary.stake_distribution)
    })
}

// Initialize the stake distribution that is needed by the consensus layer to validate the leader
// schedule.
#[expect(clippy::expect_used)]
pub fn load_initial_stake_distribution<HS>(
    network: NetworkName,
    snapshots: &HS,
    era_history: &EraHistory,
    emit_progress_ticks: bool,
) -> Result<StakeDistribution, StateError>
where
    HS: HistoricalStores + Send,
{
    let latest_epoch = snapshots.most_recent_snapshot();
    let epoch_for_leader_schedule = latest_epoch.checked_sub(Epoch::ONE).expect("latest epoch must be > 0");

    info!(ledger::stake_distribution::INITIAL_BEGIN, epoch = epoch_for_leader_schedule);
    let snapshot = snapshots.for_epoch(epoch_for_leader_schedule)?;

    let epoch = snapshot.epoch();
    let mut printed = Instant::now();
    let stake_distribution =
        compute_stake_distribution(&snapshot, network, era_history, SnapshotObserver::default(), |progress| {
            let now = Instant::now();
            if emit_progress_ticks && now.saturating_duration_since(printed) > Duration::from_millis(100) {
                printed = now;
                info!(ledger::stake_distribution::INITIAL_PROGRESS, epoch, progress);
            }
        })?;
    info!(ledger::stake_distribution::INITIAL_READY, epoch = epoch);

    Ok(stake_distribution)
}
