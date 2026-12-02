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

use std::sync::Arc;

use amaru_kernel::{Epoch, PoolId};
use amaru_ouroboros_traits::{PoolSummaries, PoolSummary};
use tokio::sync::watch;

/// Read-only stake-distribution snapshots shared by consensus effects.
///
/// Header validation takes an immediate snapshot. Consumers that cannot make
/// progress without a particular epoch, such as leader scheduling, wait for it.
#[derive(Clone, Debug)]
pub struct StakeDistributionSource {
    receiver: watch::Receiver<Arc<PoolSummaries>>,
}

/// Publishes projected stake distributions from the ledger worker.
#[derive(Clone, Debug)]
pub struct StakeDistributionPublisher {
    sender: watch::Sender<Arc<PoolSummaries>>,
}

impl StakeDistributionSource {
    /// Create a source and its ledger-side publisher from the initial snapshot.
    pub fn new(initial: PoolSummaries) -> (StakeDistributionPublisher, Self) {
        let (sender, receiver) = watch::channel(Arc::new(initial));
        (StakeDistributionPublisher { sender }, Self { receiver })
    }

    /// Return the latest complete snapshot without waiting for another update.
    pub fn snapshot(&self) -> Arc<PoolSummaries> {
        self.receiver.borrow().clone()
    }

    /// Wait for `epoch`, then return its summary for `pool`.
    ///
    /// `None` means that the distribution exists but contains no stake for the
    /// pool. A closed publisher also resolves to `None` during shutdown.
    pub async fn wait_for_epoch(&self, epoch: Epoch, pool: PoolId) -> Option<PoolSummary> {
        let mut receiver = self.receiver.clone();
        loop {
            let summaries = receiver.borrow_and_update().clone();
            if summaries.has_epoch(&epoch) {
                return summaries.get_pool_at_epoch(epoch, &pool).cloned();
            }
            if summaries.min_epoch().is_some_and(|min_epoch| epoch < min_epoch) {
                return None;
            }
            if receiver.changed().await.is_err() {
                return None;
            }
        }
    }
}

impl StakeDistributionPublisher {
    /// Replace the complete snapshot with the summaries supplied by the ledger.
    pub fn publish(&self, summaries: PoolSummaries) {
        self.sender.send_replace(Arc::new(summaries));
    }
}

/// Resource name retained for consumers that require stake-distribution data.
pub type ResourcePoolSummaries = StakeDistributionSource;

#[cfg(test)]
mod tests {
    use amaru_kernel::{BlockHeight, Hash, HeaderHash, Lovelace, Point, Slot};

    use super::*;

    #[test]
    fn publication_replaces_the_complete_snapshot() {
        let epoch = Epoch::from(42);
        let pool_id = PoolId::new([0; 28]);

        let mut initial = PoolSummaries::new(epoch);
        initial.set_pool_summary(pool_id, create_pool_summary(10));
        initial.set_candidate(point_1());
        let (publisher, source) = StakeDistributionSource::new(initial);

        let mut new = PoolSummaries::new(epoch);
        new.set_pool_summary(pool_id, create_pool_summary(50));
        new.set_candidate(point_2());

        publisher.publish(new.clone());
        assert_eq!(*source.snapshot(), new);
    }

    #[tokio::test]
    async fn waits_for_the_requested_epoch() {
        let pool = PoolId::new([0; 28]);
        let summary = create_pool_summary(10);
        let (publisher, source) = StakeDistributionSource::new(PoolSummaries::default());

        let epoch = Epoch::from(2);
        let waiting = tokio::spawn(async move { source.wait_for_epoch(epoch, pool).await });

        tokio::task::yield_now().await;
        let mut summaries = PoolSummaries::new(epoch);
        summaries.set_pool_summary(pool, summary);
        publisher.publish(summaries);

        assert_eq!(waiting.await.expect("stake-distribution task"), Some(summary));
    }

    // HELPERS

    fn create_pool_summary(active_stake: Lovelace) -> PoolSummary {
        PoolSummary { vrf: Hash::new([0; 32]), active_stake, stake: 100 }
    }

    fn point_1() -> Point {
        Point::Specific(Slot::from(10), HeaderHash::new([0; 32]), BlockHeight::from(10))
    }

    fn point_2() -> Point {
        Point::Specific(Slot::from(20), HeaderHash::new([2; 32]), BlockHeight::from(20))
    }
}
