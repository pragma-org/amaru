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
    borrow::BorrowMut,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    str::FromStr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use amaru_kernel::{
    Anchor, CertificatePointer, Constitution, ConstitutionalCommitteeStatus, Epoch, EraHistory, MaxString128,
    NetworkName, PREPROD_DEFAULT_PROTOCOL_PARAMETERS, PREPROD_ERA_HISTORY, PREPROD_GLOBAL_PARAMETERS, Point, Pots,
    ProposalId, ProposalsRoots, ProtocolParameters,
};
use amaru_ledger::{
    LedgerObservers, StakeDistribution,
    epoch_transition::GovernanceActivity,
    state::{
        State, initial_epoch, tasks::compute_stake_distribution::load_initial_stake_distribution,
        volatile::GovernanceActivityReset,
    },
    store::{
        Columns, EpochTransitionProgress, HistoricalStores, ReadStore, Store, StoreError, TransactionalContext,
        columns::{accounts, cc_members, dreps, pools, pots, proposals, recently_unregistered_accounts, utxo, votes},
    },
};
use amaru_ouroboros_traits::has_stake_distribution::PoolSummaries;
use amaru_stores::rocksdb::{RocksDB, RocksDBHistoricalStores, RocksDbConfig};
use anyhow::anyhow;

use crate::{epoch_of, point};

/// A store for the tests of the ledger state.
#[derive(Clone)]
pub struct MockStore {
    pub cfg: RocksDbConfig,

    pub db: Arc<RocksDB>,
    /// The blocks that were persisted after flushing the volatile window.
    stable: Arc<Mutex<Vec<Point>>>,
    /// The tip of the stable store before any flush.
    initial_tip: Arc<Mutex<Point>>,
    /// The persisted epoch-transition progress marker, shared with the transactions.
    progress: Arc<Mutex<Option<EpochTransitionProgress>>>,

    fail_transition_progress: Arc<AtomicBool>,

    /// Pool summaries published by the ledger via `on_stake_dist_updated`.
    pool_summaries: Arc<Mutex<PoolSummaries>>,

    /// Declared last, so that the last clone closes the database before its directory goes. The
    /// ledger state joins its background tasks before it drops its store, so no task uses the
    /// directory either.
    _directory: Arc<RemovedOnDrop>,
}

/// A directory that is removed when this value is dropped.
struct RemovedOnDrop(PathBuf);

impl Drop for RemovedOnDrop {
    #[expect(clippy::panic)]
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0)
            && !thread::panicking()
        {
            panic!("removing {:?}: {error}", self.0);
        }
    }
}

impl Default for MockStore {
    fn default() -> Self {
        Self::new()
    }
}

impl MockStore {
    #[expect(clippy::expect_used)]
    pub fn new() -> Self {
        let ledger_dir = tempfile::tempdir().expect("tempdir creation succeeds").keep();
        let directory = RemovedOnDrop(ledger_dir.clone());
        let cfg = RocksDbConfig::new(ledger_dir);
        let db = RocksDB::empty(&cfg).expect("RocksDB::empty succeeds");
        let stable = Arc::new(Mutex::new(Vec::new()));
        Self {
            cfg,
            db: Arc::new(db),
            stable,
            initial_tip: Arc::new(Mutex::new(Point::Origin)),
            progress: Arc::new(Mutex::new(None)),
            fail_transition_progress: Arc::new(AtomicBool::new(false)),
            pool_summaries: Arc::new(Mutex::new(PoolSummaries::default())),
            _directory: Arc::new(directory),
        }
    }

    /// A store that fails to read its epoch transition progress, once the ledger state exists.
    pub fn failing_transition_progress() -> Self {
        let mock_store = MockStore::new();
        mock_store.fail_transition_progress.store(true, Ordering::SeqCst);
        mock_store
    }

    /// A store whose epoch transition stopped at `EpochEnded` (after rewards were applied, before
    /// the snapshot was taken).
    pub fn interrupted_at_epoch_ended() -> Self {
        MockStore { progress: Arc::new(Mutex::new(Some(EpochTransitionProgress::EpochEnded))), ..MockStore::new() }
    }

    /// A store whose epoch transition stopped at `SnapshotTaken`, as after a restart in the middle of
    /// that transition.
    pub fn interrupted_at_snapshot_taken() -> Self {
        MockStore { progress: Arc::new(Mutex::new(Some(EpochTransitionProgress::SnapshotTaken))), ..MockStore::new() }
    }

    /// The points that were persisted after flushing the volatile window, oldest first. The
    /// initial tip is not one of them.
    #[expect(clippy::expect_used)]
    pub fn stable_points(&self) -> Vec<Point> {
        self.stable.lock().expect("the lock is not poisoned").clone()
    }

    /// The highest epoch whose pool summaries have been published by the ledger.
    #[expect(clippy::expect_used)]
    pub fn max_published_epoch(&self) -> Epoch {
        self.pool_summaries.lock().expect("the lock is not poisoned").max_epoch()
    }

    /// Whether pool summaries for `epoch` have been published by the ledger.
    #[expect(clippy::expect_used)]
    pub fn has_published_epoch(&self, epoch: Epoch) -> bool {
        self.pool_summaries.lock().expect("the lock is not poisoned").has_epoch(&epoch)
    }

    /// Create a ledger at a given immutable tip
    pub fn make_state_with_tip(&self, tip_slot: u64) -> State<MockStore, RocksDBHistoricalStores> {
        let epoch = epoch_of(tip_slot);
        self.make_state_with_tip_and_snapshots(tip_slot, &[epoch - 3, epoch - 2, epoch - 1])
    }

    /// Create a ledger state from a store that holds `tip` as its stable tip, and the snapshots
    /// of the given epochs.
    ///
    /// The tip, the most recent snapshot and the epoch transition progress give the epoch of the
    /// ledger, as on a start of the node.
    ///
    /// The tip is not one of the `stable` points: these are only the points that a test flushes.
    pub fn make_state_with_tip_and_snapshots(
        &self,
        tip_slot: u64,
        snapshot_epochs: &[Epoch],
    ) -> State<MockStore, RocksDBHistoricalStores> {
        let (epoch, snapshots) = self.seed_tip_and_snapshots(tip_slot, snapshot_epochs);
        let stake_distribution = empty_stake_distribution(&snapshots);
        self.make_state(epoch, snapshots, stake_distribution, LedgerObservers::default())
    }

    /// Create a ledger at a given immutable tip, with observers of its events.
    pub fn make_state_with_tip_and_observers(
        &self,
        tip_slot: u64,
        observers: LedgerObservers,
    ) -> State<MockStore, RocksDBHistoricalStores> {
        let epoch = epoch_of(tip_slot);
        let (epoch, snapshots) = self.seed_tip_and_snapshots(tip_slot, &[epoch - 3, epoch - 2, epoch - 1]);
        let stake_distribution = empty_stake_distribution(&snapshots);
        self.make_state(epoch, snapshots, stake_distribution, observers)
    }

    /// Create a ledger state as [`Self::make_state_with_tip_and_snapshots`] does, with the initial
    /// stake distribution that a start of the node computes from the snapshots.
    #[expect(clippy::expect_used)]
    pub fn make_state_on_start(
        &self,
        tip_slot: u64,
        snapshot_epochs: &[Epoch],
    ) -> State<MockStore, RocksDBHistoricalStores> {
        let (epoch, snapshots) = self.seed_tip_and_snapshots(tip_slot, snapshot_epochs);
        let stake_distribution =
            load_initial_stake_distribution(NetworkName::Preprod, &snapshots, &PREPROD_ERA_HISTORY, false)
                .expect("the stake distributions of the snapshots are computed");
        self.make_state(epoch, snapshots, stake_distribution, LedgerObservers::default())
    }

    /// Create a ledger state that owns a clone of this store.
    #[expect(clippy::expect_used)]
    fn make_state(
        &self,
        epoch: Epoch,
        snapshots: RocksDBHistoricalStores,
        stake_distribution: StakeDistribution,
        observers: LedgerObservers,
    ) -> State<MockStore, RocksDBHistoricalStores> {
        let pool_summaries = self.pool_summaries.clone();
        State::new_with(
            self.clone(),
            snapshots,
            epoch,
            NetworkName::Preprod,
            PREPROD_ERA_HISTORY.clone(),
            PREPROD_GLOBAL_PARAMETERS.clone(),
            PREPROD_DEFAULT_PROTOCOL_PARAMETERS.clone(),
            GovernanceActivity::default(),
            None,
            stake_distribution,
            observers,
            move |mut published| {
                pool_summaries.lock().expect("the lock is not poisoned").append(&mut published);
            },
        )
        .expect("creating mock ledger state succeeds")
    }

    /// Store the tip and the snapshots, then resolve the epoch of the ledger as a start of the
    /// node does.
    #[expect(clippy::expect_used)]
    fn seed_tip_and_snapshots(&self, tip_slot: u64, snapshot_epochs: &[Epoch]) -> (Epoch, RocksDBHistoricalStores) {
        *self.initial_tip.lock().expect("the lock is not poisoned") = point(tip_slot);
        let snapshots = self.seed_store_and_snapshots(snapshot_epochs);
        // A store that fails to read its progress fails only after the start.
        let fail_transition_progress = self.fail_transition_progress.swap(false, Ordering::SeqCst);
        let epoch = initial_epoch(self, &snapshots, &PREPROD_ERA_HISTORY)
            .expect("the store has a tip, a most recent snapshot and a readable transition progress");
        self.fail_transition_progress.store(fail_transition_progress, Ordering::SeqCst);
        (epoch, snapshots)
    }

    /// Seed the store with the rows some initial snapshot.
    #[expect(clippy::expect_used)]
    fn seed_store_and_snapshots(&self, snapshot_epochs: &[Epoch]) -> RocksDBHistoricalStores {
        // Seed the rows that snapshot readers bail on when absent: the stake summary reads the
        // protocol parameters and the ratification context reads the constitutional committee.
        self.db
            .with_transaction(|tx| {
                tx.set_protocol_parameters(&PREPROD_DEFAULT_PROTOCOL_PARAMETERS)?;
                tx.update_constitutional_committee(
                    &ConstitutionalCommitteeStatus::NoConfidence,
                    &BTreeMap::new(),
                    &BTreeSet::new(),
                )
            })
            .expect("seeding the store succeeds");
        // Initialize the snapshots
        for snapshot_epoch in snapshot_epochs {
            self.db.next_snapshot(*snapshot_epoch).expect("snapshot creation succeeds");
        }
        RocksDBHistoricalStores::new(&self.cfg, 0)
    }
}

/// An empty stake distribution for the epoch before the most recent snapshot.
fn empty_stake_distribution(snapshots: &RocksDBHistoricalStores) -> StakeDistribution {
    StakeDistribution { epoch: snapshots.most_recent_snapshot().saturating_sub(1), ..Default::default() }
}

impl ReadStore for MockStore {
    /// The tip of the stable store: the last point flushed out of the volatile window, or the
    /// initial tip before any flush.
    #[expect(clippy::unwrap_used)]
    fn tip(&self) -> amaru_ledger::store::Result<Point> {
        Ok(self.stable.lock().unwrap().last().copied().unwrap_or_else(|| *self.initial_tip.lock().unwrap()))
    }

    fn proposals_roots(&self) -> amaru_ledger::store::Result<ProposalsRoots> {
        Ok(ProposalsRoots::default())
    }

    fn pots(&self) -> amaru_ledger::store::Result<Pots> {
        Ok(Pots::default())
    }

    #[expect(clippy::unwrap_used)]
    fn epoch_transition_progress(&self) -> amaru_ledger::store::Result<Option<EpochTransitionProgress>> {
        if self.fail_transition_progress.load(Ordering::SeqCst) {
            Err(StoreError::Internal(anyhow!("failed transition progress!").into()))
        } else {
            Ok(*self.progress.lock().unwrap())
        }
    }

    fn iter_pools(&self) -> amaru_ledger::store::Result<impl Iterator<Item = (pools::Key, pools::Row)>> {
        Ok(std::iter::empty())
    }

    fn iter_recently_unregistered_accounts(
        &self,
    ) -> amaru_ledger::store::Result<impl Iterator<Item = recently_unregistered_accounts::Key>> {
        Ok(std::iter::empty())
    }

    fn iter_proposals(&self) -> amaru_ledger::store::Result<impl Iterator<Item = (proposals::Key, proposals::Row)>> {
        Ok(std::iter::empty())
    }

    fn governance_activity(&self) -> amaru_ledger::store::Result<GovernanceActivity> {
        Ok(GovernanceActivity::default())
    }
}

impl Store for MockStore {
    type Transaction<'a> = MockTransaction<'a>;

    fn next_snapshot(&self, epoch: Epoch) -> amaru_ledger::store::Result<()> {
        self.db.next_snapshot(epoch)
    }

    fn create_transaction(&self) -> MockTransaction<'_> {
        MockTransaction { flushed: &self.stable, progress: &self.progress }
    }
}

/// Records the points written to the stable store instead of writing them, which keeps the test on
/// the ledger's flush behaviour rather than RocksDB's (covered by its own tests).
pub struct MockTransaction<'a> {
    flushed: &'a Mutex<Vec<Point>>,
    progress: &'a Mutex<Option<EpochTransitionProgress>>,
}

impl ReadStore for MockTransaction<'_> {
    fn governance_activity(&self) -> amaru_ledger::store::Result<GovernanceActivity> {
        Ok(GovernanceActivity::default())
    }

    /// A bootstrapped ledger always has a constitution; these tests never propose one, so any
    /// anchor will do and there is no guardrails script to enforce.
    #[expect(clippy::expect_used)]
    fn constitution(&self) -> amaru_ledger::store::Result<Constitution> {
        Ok(Constitution {
            anchor: Anchor {
                url: MaxString128::from_str("https://example.com").expect("valid anchor URL"),
                content_hash: [0; 32].into(),
            },
            guardrail_script: None,
        })
    }
}

impl<'a> TransactionalContext<'a> for MockTransaction<'a> {
    fn commit(self) -> amaru_ledger::store::Result<()> {
        Ok(())
    }

    #[expect(clippy::unwrap_used)]
    fn reset_epoch_transition_progress(&self) -> amaru_ledger::store::Result<()> {
        *self.progress.lock().unwrap() = None;
        Ok(())
    }

    #[expect(clippy::unwrap_used)]
    fn try_epoch_transition(
        &self,
        from: Option<EpochTransitionProgress>,
        to: Option<EpochTransitionProgress>,
    ) -> amaru_ledger::store::Result<bool> {
        let mut progress = self.progress.lock().unwrap();
        if *progress == from {
            *progress = to;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn set_recently_pruned_proposals<'iter>(
        &self,
        _proposals: impl IntoIterator<Item = (&'iter amaru_kernel::ProposalId, amaru_kernel::RatificationStatus)>,
    ) -> amaru_ledger::store::Result<()> {
        Ok(())
    }

    fn prune_recently_unregistered_accounts(&self, _epoch: Epoch) -> amaru_ledger::store::Result<()> {
        Ok(())
    }

    fn set_proposals_roots(&self, _roots: &ProposalsRoots) -> amaru_ledger::store::Result<()> {
        Ok(())
    }

    fn set_protocol_parameters(&self, _protocol_parameters: &ProtocolParameters) -> amaru_ledger::store::Result<()> {
        Ok(())
    }

    fn set_governance_activity(&self, _dormant_epochs: GovernanceActivity) -> amaru_ledger::store::Result<()> {
        Ok(())
    }

    fn with_accounts(&self, _with: impl FnMut(accounts::Iter<'_, '_>)) -> amaru_ledger::store::Result<()> {
        Ok(())
    }

    fn with_pools(&self, _with: impl FnMut(pools::Iter<'_, '_>)) -> amaru_ledger::store::Result<()> {
        Ok(())
    }

    fn with_utxo(&self, _with: impl FnMut(utxo::Iter<'_, '_>)) -> amaru_ledger::store::Result<()> {
        Ok(())
    }

    fn with_dreps(&self, _with: impl FnMut(dreps::Iter<'_, '_>)) -> amaru_ledger::store::Result<()> {
        Ok(())
    }

    fn with_cc_members(&self, _with: impl FnMut(cc_members::Iter<'_, '_>)) -> amaru_ledger::store::Result<()> {
        Ok(())
    }

    fn remove_proposals<T>(&self, _proposals: &BTreeMap<ProposalId, T>) -> amaru_ledger::store::Result<()> {
        Ok(())
    }

    fn set_constitution(&self, _constitution: &amaru_kernel::Constitution) -> amaru_ledger::store::Result<()> {
        Ok(())
    }

    fn update_constitutional_committee(
        &self,
        _status: &ConstitutionalCommitteeStatus,
        _added: &BTreeMap<amaru_kernel::Credential, Epoch>,
        _removed: &BTreeSet<amaru_kernel::Credential>,
    ) -> amaru_ledger::store::Result<()> {
        Ok(())
    }

    fn with_block_issuers(
        &self,
        _with: impl FnMut(amaru_ledger::store::columns::slots::Iter<'_, '_>),
    ) -> amaru_ledger::store::Result<()> {
        Ok(())
    }

    fn with_pots(&self, _with: impl FnMut(Box<dyn BorrowMut<pots::Row> + '_>)) -> amaru_ledger::store::Result<()> {
        Ok(())
    }

    #[expect(clippy::unwrap_used)]
    fn save(
        &self,
        _era_history: &EraHistory,
        _protocol_parameters: &ProtocolParameters,
        _governance_activity: GovernanceActivity,
        _governance_activity_reset: Option<GovernanceActivityReset>,
        point: &Point,
        _issuer: Option<&pools::Key>,
        _add: Columns<
            impl Iterator<Item = (utxo::Key, utxo::Value)>,
            impl Iterator<Item = pools::Value>,
            impl Iterator<Item = (accounts::Key, accounts::Value)>,
            impl Iterator<Item = (dreps::Key, dreps::Value)>,
            impl Iterator<Item = (cc_members::Key, cc_members::Value)>,
            impl Iterator<Item = (proposals::Key, proposals::Value)>,
            impl Iterator<Item = (votes::Key, votes::Value)>,
        >,
        _remove: Columns<
            impl Iterator<Item = utxo::Key>,
            impl Iterator<Item = (pools::Key, Epoch)>,
            impl Iterator<Item = accounts::Key>,
            impl Iterator<Item = (dreps::Key, CertificatePointer)>,
            impl Iterator<Item = cc_members::Key>,
            impl Iterator<Item = ()>,
            impl Iterator<Item = ()>,
        >,
        _withdrawals: impl Iterator<Item = accounts::Key>,
    ) -> amaru_ledger::store::Result<()> {
        self.flushed.lock().unwrap().push(*point);
        Ok(())
    }
}
