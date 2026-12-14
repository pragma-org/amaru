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

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs, io,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
};

use ::rocksdb::{self, BlockBasedOptions, Cache, OptimisticTransactionDB, Options, SliceTransform, checkpoint};
use amaru_iter_borrow::{self, IterBorrow, borrowable_proxy::BorrowableProxy};
use amaru_kernel::{
    BlockHeight, BytesExt, CertificatePointer, Constitution, ConstitutionalCommitteeStatus, Credential, Epoch,
    EraHistory, Lovelace, MemoizedTransactionOutput, NetworkPoint, Point, PoolId, Pots, ProposalId, ProposalsRoots,
    ProtocolParameters, RatificationStatus, StakeEntry, TransactionInput, cbor, cbor::Storage,
};
use amaru_ledger::{
    epoch_transition::GovernanceActivity,
    state::volatile::{GovernanceActivityReset, Resettable},
    store::{
        CachePolicy, Columns, EpochTransitionProgress, HistoricalStores, OpenErrorKind, ReadStore, Snapshot, Store,
        StoreError, TransactionalContext, columns as scolumns,
    },
};
use amaru_observability::{debug_span, info_span, trace_record, warn};
use amaru_ouroboros_traits::BaseReadChainStore;
use anyhow::anyhow;
use parking_lot::Mutex;
use rocksdb::{
    DB, DBAccess, DBIteratorWithThreadMode, DBPinnableSlice, Direction, Env, IteratorMode, ReadOptions, Transaction,
    WriteBatchWithTransaction,
};

pub mod ledger;
use ledger::columns::*;

pub mod common;
use common::{PREFIX_LEN, as_key, as_value};

pub mod consensus;

mod transaction;
use transaction::OngoingTransaction;

// Constants
// ----------------------------------------------------------------------------

/// Key where is stored the tip of the database (most recently applied delta)
const KEY_TIP: &str = "@tip";

/// key where is stored the progress of the database
const KEY_PROGRESS: &str = "@progress";

/// Key where is stored the current protocol parameters
const KEY_PROTOCOL_PARAMETERS: &str = "@protocol-parameters";

/// key where is stored the constitutional committee information;
const KEY_CONSTITUTIONAL_COMMITTEE: &str = "@constitutional-committee";

/// key where is stored the constitution
const KEY_CONSTITUTION: &str = "@constitution";

/// key where are stored the proposals roots;
const KEY_PROPOSALS_ROOTS: &str = "@proposals-roots";

/// key where is stored the governance activity (e.g. number of dormant epochs).
const KEY_GOVERNANCE_ACTIVITY: &str = "@governance-activity";

/// Name of the directory containing the live ledger stable database.
const DIR_LIVE_DB: &str = "live";

/// Dedicated LRU block cache for the live ledger DB (reference inputs, proposals, constitutional
/// committee members, and singletons). SST index blocks live in RocksDB's `TableCache`, bounded
/// by [`LEDGER_MAX_OPEN_FILES`].
pub const LEDGER_BLOCK_CACHE_BYTES: usize = 16 * 1024 * 1024;

/// Memtable size per write buffer for the live ledger DB.
pub const LEDGER_WRITE_BUFFER_BYTES: usize = 16 * 1024 * 1024;

/// Maximum active + immutable memtables for the live ledger DB.
pub const LEDGER_MAX_WRITE_BUFFERS: i32 = 2;

/// Bound SST file handles in RocksDB's TableCache for the live ledger DB.
pub const LEDGER_MAX_OPEN_FILES: i32 = 256;

/// Bound SST file handles for read-only historical ledger snapshots and inspection handles.
pub const SNAPSHOT_MAX_OPEN_FILES: i32 = 64;

/// Sequential readahead applied to full-column prefix scans (e.g. stake distribution, rewards).
pub const SCAN_READAHEAD_BYTES: usize = 256 * 1024;

// RocksDB
// ----------------------------------------------------------------------------

/// A handle to the RocksDB ledger store. All values use the storage CBOR encoding.
///
/// Fixed keys:
///
/// | Fixed key                   | Value type                      |
/// | --------------------------- | ------------------------------- |
/// | `@tip`                      | `NetworkPoint`                  |
/// | `@progress`                 | `EpochTransitionProgress`       |
/// | `@protocol-parameters`      | `ProtocolParameters`            |
/// | `@constitutional-committee` | `ConstitutionalCommitteeStatus` |
/// | `@constitution`             | `Constitution`                  |
/// | `@proposals-roots`          | `ProposalsRoots`                |
/// | `@governance-activity`      | `GovernanceActivity`            |
/// | `pots`                      | `Pots`                          |
///
/// Collection keys:
///
/// | Prefix | Key type           | Value type                  |
/// | ------ | ------------------ | --------------------------- |
/// | `utxo` | `TransactionInput` | `MemoizedTransactionOutput` |
/// | `acct` | `Credential`       | `accounts::Row`             |
/// | `pool` | `PoolId`           | `pools::Row`                |
/// | `drep` | `Credential`       | `dreps::Row`                |
/// | `comm` | `Credential`       | `cc_members::Row`           |
/// | `prop` | `ProposalId`       | `proposals::Row`            |
/// | `vote` | `BallotId`         | `Ballot`                    |
/// | `slot` | `Slot`             | `slots::Row`                |
/// | `prup` | `ProposalId`       | `RatificationStatus`        |
/// | `ruac` | `Credential`       | `Epoch`                     |
pub struct RocksDB {
    storage: Storage,

    /// The working directory where we store the various key/value stores.
    dir: PathBuf,

    /// Whether to allow saving data incrementally (i.e. calling multiple times 'save' with the
    /// same point). This is only sound when importing static data, but not when running live.
    incremental_save: bool,

    /// An instance of RocksDB.
    db: OptimisticTransactionDB,

    ongoing_transaction: OngoingTransaction,

    /// Optional chain store used to recover the block height of `@tip`, which is stored as a
    /// [`NetworkPoint`] (slot + hash only).
    // FIXME: once ledger knows DB migrations, store the full `Point` as `NetworkTip`
    chain_store: Mutex<Option<Arc<dyn BaseReadChainStore>>>,
}

#[derive(Clone)]
pub struct RocksDbConfig {
    pub storage: Storage,
    pub dir: PathBuf,
    env: Option<rocksdb::Env>,
}

#[allow(clippy::expect_used)]
// That's fine to crash if we can't even initialize an Env for RocksDB
static ROCKSDB_SHARED_ENV: LazyLock<Env> = LazyLock::new(|| Env::new().expect("failed to create RocksDB Env"));

impl RocksDbConfig {
    pub fn new(dir: PathBuf) -> Self {
        RocksDbConfig { env: None, dir, storage: Storage }
    }

    pub fn with_shared_env(&self) -> RocksDbConfig {
        RocksDbConfig { env: Some(ROCKSDB_SHARED_ENV.clone()), ..self.clone() }
    }
}

impl From<&RocksDbConfig> for Options {
    fn from(config: &RocksDbConfig) -> Self {
        let mut opts = Options::default();
        if let Some(env) = &config.env {
            opts.set_env(env);
        }
        opts
    }
}

impl std::fmt::Display for RocksDbConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.env.is_some() {
            write!(f, "RocksDbConfig {{ dir: {}, env: shared }}", self.dir.display(),)
        } else {
            write!(f, "RocksDbConfig {{ dir: {} }}", self.dir.display(),)
        }
    }
}

impl RocksDB {
    pub fn snapshots(dir: &Path) -> Result<Vec<Epoch>, StoreError> {
        let mut snapshots: Vec<Epoch> = Vec::new();

        with_snapshots(dir, |_, epoch| {
            snapshots.push(epoch);
            Ok(())
        })?;

        snapshots.sort();

        Ok(snapshots)
    }

    pub fn new(config: &RocksDbConfig) -> Result<Self, StoreError> {
        let dir = config.dir.clone();
        assert_sufficient_snapshots(&dir)?;
        let live_dir = dir.join(DIR_LIVE_DB);
        let mut opts = ledger_live_opts(config.into());
        opts.create_if_missing(true);
        OptimisticTransactionDB::open(&opts, &live_dir)
            .map(|db| Self {
                dir,
                storage: config.storage,
                incremental_save: false,
                db,
                ongoing_transaction: OngoingTransaction::new(),
                chain_store: Mutex::new(None),
            })
            .map_err(|err| map_rocksdb_open_error(&live_dir, err))
    }

    pub fn empty(config: &RocksDbConfig) -> Result<RocksDB, StoreError> {
        let dir = config.dir.clone();
        let live_dir = dir.join(DIR_LIVE_DB);
        let mut opts = ledger_live_opts(config.into());
        opts.create_if_missing(true);
        OptimisticTransactionDB::open(&opts, &live_dir)
            .map(|db| Self {
                dir,
                storage: config.storage,
                incremental_save: true,
                db,
                ongoing_transaction: OngoingTransaction::new(),
                chain_store: Mutex::new(None),
            })
            .map_err(|err| map_rocksdb_open_error(&live_dir, err))
    }

    /// Remove all entries from the store; mostly useful for testing.
    pub fn clear(&self) -> Result<(), StoreError> {
        self.with_transaction(|ctx| {
            for (key, _) in self.db.iterator(rocksdb::IteratorMode::Start).flatten() {
                ctx.db.delete(key).map_err(|err| StoreError::Internal(err.into()))?;
            }

            Ok(())
        })
    }

    /// Use `chain_store` to recover the block height of the ledger `@tip` [`NetworkPoint`].
    pub fn set_chain_store(&self, chain_store: Arc<dyn BaseReadChainStore>) {
        *self.chain_store.lock() = Some(chain_store);
    }

    fn transaction_ended(&self) {
        self.ongoing_transaction.set(false);
    }
}

fn map_rocksdb_open_error(path: &Path, error: rocksdb::Error) -> StoreError {
    if is_rocksdb_lock_error(error.as_ref()) {
        StoreError::Open(OpenErrorKind::locked(path, anyhow!(error)))
    } else {
        StoreError::Internal(error.into())
    }
}

fn is_rocksdb_lock_error(message: &str) -> bool {
    let Some((operation, reason)) = message.rsplit_once("LOCK:") else {
        return false;
    };
    if !operation.ends_with('/') && !operation.ends_with('\\') {
        return false;
    }
    let operation = operation.to_ascii_lowercase();
    let reason = reason.trim().to_ascii_lowercase();
    (operation.contains("lock hold by current process") && reason == "no locks available")
        || ((operation.contains("while lock file") || operation.contains("failed to create lock file"))
            && (reason == "resource temporarily unavailable"
                || reason.contains("sharing violation")
                || reason.contains("used by another process")))
}

// RocksDBReadOnly
// ----------------------------------------------------------------------------

/// A version of the RocksDB implementation that holds a read-only connection. Useful for
/// monitoring tools / API that are merely inspecting the database.
pub struct ReadOnlyRocksDB {
    storage: Storage,
    db: DB,
}

impl ReadOnlyRocksDB {
    pub fn new(config: &RocksDbConfig) -> Result<Self, StoreError> {
        let dir = config.dir.clone();
        assert_sufficient_snapshots(&dir)?;
        let live_dir = dir.join(DIR_LIVE_DB);
        fs::metadata(&live_dir).map_err(|err| StoreError::Open(OpenErrorKind::io_with_file(&live_dir, err)))?;
        let opts = snapshot_readonly_opts(config.into());
        rocksdb::DB::open_for_read_only(&opts, &live_dir, false)
            .map(|db| ReadOnlyRocksDB { db, storage: config.storage })
            .map_err(|err| map_rocksdb_open_error(&live_dir, err))
    }
}

// Snapshot
// ----------------------------------------------------------------------------

pub struct RocksDBSnapshot {
    storage: Storage,
    epoch: Epoch,
    db: DB,
}

impl Snapshot for RocksDBSnapshot {
    fn epoch(&'_ self) -> Epoch {
        self.epoch
    }
}

// Store
// ----------------------------------------------------------------------------

impl Store for RocksDB {
    type Transaction<'a> = RocksDBTransactionalContext<'a>;

    fn next_snapshot(&'_ self, epoch: Epoch) -> Result<(), StoreError> {
        info_span!(stores::ledger::epoch::CREATE_SNAPSHOT, epoch).in_scope(|| {
            let path = self.dir.join(epoch.to_string());

            if path.exists() {
                // RocksDB error can't be created externally, so panic instead
                // It might be better to come up with a global error type
                fs::remove_dir_all(&path)
                    .map_err(|_| StoreError::Internal("Unable to remove existing snapshot directory".into()))?;
            }

            checkpoint::Checkpoint::new(&self.db)
                .and_then(|handle| handle.create_checkpoint(path))
                .map_err(|err| StoreError::Internal(err.into()))?;

            Ok(())
        })
    }

    #[expect(clippy::panic)] // Expected
    fn create_transaction(&self) -> RocksDBTransactionalContext<'_> {
        if self.ongoing_transaction.get() {
            // Thats a bug in the code, we should never have two transactions at the same time
            panic!("RocksDB already has an ongoing transaction");
        }
        let transaction = self.db.transaction();
        self.ongoing_transaction.set(true);
        RocksDBTransactionalContext { host: self, db: transaction, storage: self.storage }
    }

    fn save_bootstrap_accounts(
        &self,
        accounts: impl Iterator<Item = (scolumns::accounts::Key, scolumns::accounts::Row)>,
    ) -> Result<(), StoreError> {
        assert!(!self.ongoing_transaction.get(), "RocksDB already has an ongoing transaction");

        let mut batch = WriteBatchWithTransaction::<true>::default();
        for (credential, row) in accounts {
            batch.put(as_key(&accounts::PREFIX, credential), as_value(row));
            batch.delete(as_key(&recently_unregistered_accounts::PREFIX, credential));
        }

        self.db.write(batch).map_err(|err| StoreError::Internal(err.into()))
    }
}

// HistoricalStores
// ----------------------------------------------------------------------------

pub struct RocksDBHistoricalStores {
    max_extra_ledger_snapshots: u64,
    config: RocksDbConfig,
}

impl RocksDBHistoricalStores {
    pub fn for_epoch_with(config: &RocksDbConfig, epoch: Epoch) -> Result<RocksDBSnapshot, StoreError> {
        let base_dir = config.dir.clone();
        let snapshot_dir = base_dir.join(PathBuf::from(format!("{epoch}")));
        let metadata = fs::metadata(&snapshot_dir)
            .map_err(|err| StoreError::Open(OpenErrorKind::io_with_file(&snapshot_dir, err)))?;
        if !metadata.is_dir() {
            return Err(StoreError::Open(OpenErrorKind::io_with_file(
                &snapshot_dir,
                io::Error::new(io::ErrorKind::NotADirectory, "epoch snapshot path is not a directory"),
            )));
        }
        let opts = snapshot_readonly_opts(config.into());
        DB::open_for_read_only(&opts, &snapshot_dir, false)
            .map_err(|err| map_rocksdb_open_error(&snapshot_dir, err))
            .map(|db| RocksDBSnapshot { epoch, db, storage: config.storage })
    }

    pub fn new(config: &RocksDbConfig, max_extra_ledger_snapshots: u64) -> Self {
        RocksDBHistoricalStores { config: config.clone(), max_extra_ledger_snapshots }
    }
}

impl HistoricalStores for RocksDBHistoricalStores {
    type Snapshot = RocksDBSnapshot;

    fn prune(&self, functional_minimum: Epoch) -> Result<(), StoreError> {
        let desired_minimum = functional_minimum.saturating_sub(self.max_extra_ledger_snapshots);

        info_span!(stores::ledger::epoch::PRUNE_OLD_SNAPSHOTS, functional_minimum, desired_minimum,).in_scope(|| {
            with_snapshots(&self.config.dir, |path, epoch| {
                if epoch < desired_minimum {
                    fs::remove_dir_all(&path)
                        .map_err(|err| StoreError::Open(OpenErrorKind::io_with_file(path, err)))?;
                }

                Ok(())
            })
        })
    }

    fn snapshots(&self) -> Result<Vec<Epoch>, StoreError> {
        RocksDB::snapshots(&self.config.dir)
    }

    fn for_epoch(&self, epoch: Epoch) -> Result<Self::Snapshot, StoreError> {
        RocksDBHistoricalStores::for_epoch_with(&self.config, epoch)
    }
}

fn with_snapshots(
    dirname: &Path,
    mut with: impl FnMut(PathBuf, Epoch) -> Result<(), StoreError>,
) -> Result<(), StoreError> {
    let mut dir = fs::read_dir(dirname).map_err(|err| StoreError::Open(OpenErrorKind::io_with_file(dirname, err)))?;

    for entry in dir.by_ref() {
        let entry = entry.map_err(|err| StoreError::Open(OpenErrorKind::io_with_file(dirname, err)))?;
        let path = entry.path();
        if let Ok(epoch) = entry.file_name().to_str().unwrap_or_default().parse::<Epoch>() {
            with(path, epoch)?;
        } else if entry.file_name() != DIR_LIVE_DB {
            let filename = entry.file_name();
            warn!(stores::ledger::snapshots::UNEXPECTED_FILE, filename = filename.to_str().unwrap_or_default());
        }
    }

    Ok(())
}

// ReadStore(s)
// ----------------------------------------------------------------------------

macro_rules! impl_ReadStore {
    // with lifetimes/generics: e.g., for<'a> Foo<'a>
    (for<$($gen:tt),*> $t:ty) => {
        impl_ReadStore_body!{ impl<$($gen,)*> ReadStore for $t }
    };

    // plain type: e.g., Foo
    ($t:ty) => {
        impl_ReadStore_body!{ impl ReadStore for $t }
    };
}

macro_rules! impl_ReadStore_body {
    ($($header:tt)*) => {
        $($header)* {
            fn tip(&self) -> Result<Point, StoreError> {
                let tip = get_or_bail::<NetworkPoint>(
                    &self.storage,
                    |key, opts| self.db.get_pinned_opt(key, opts),
                    KEY_TIP,
                    &read_opts_fill_cache(),
                )?;
                self.resolve_stored_tip(tip)
            }

            fn epoch_transition_progress(&self) -> Result<Option<EpochTransitionProgress>, StoreError> {
                get(
                    &self.storage,
                    |key, opts| self.db.get_pinned_opt(key, opts),
                    KEY_PROGRESS,
                    &read_opts_no_cache(),
                )
            }

            fn protocol_parameters(
                &self,
            ) -> Result<ProtocolParameters, StoreError> {
                get_or_bail(
                    &self.storage,
                    |key, opts| self.db.get_pinned_opt(key, opts),
                    KEY_PROTOCOL_PARAMETERS,
                    &read_opts_fill_cache(),
                )
            }

            fn constitutional_committee(&self) -> Result<ConstitutionalCommitteeStatus, StoreError> {
                get_or_bail(
                    &self.storage,
                    |key, opts| self.db.get_pinned_opt(key, opts),
                    KEY_CONSTITUTIONAL_COMMITTEE,
                    &read_opts_fill_cache(),
                )
            }

            fn constitution(&self) -> Result<Constitution, StoreError> {
                get_or_bail(
                    &self.storage,
                    |key, opts| self.db.get_pinned_opt(key, opts),
                    KEY_CONSTITUTION,
                    &read_opts_fill_cache(),
                )
            }

            fn governance_activity(&self) -> Result<GovernanceActivity, StoreError> {
                Ok(get(
                    &self.storage,
                    |key, opts| self.db.get_pinned_opt(key, opts),
                    KEY_GOVERNANCE_ACTIVITY,
                    &read_opts_fill_cache(),
                )?
                .unwrap_or(GovernanceActivity { consecutive_dormant_epochs: 0 }))
            }

            fn proposals_roots(&self) -> Result<ProposalsRoots, StoreError> {
                get_or_bail(
                    &self.storage,
                    |key, opts| self.db.get_pinned_opt(key, opts),
                    KEY_PROPOSALS_ROOTS,
                    &read_opts_fill_cache(),
                )
            }

            fn pool(&self, pool: &PoolId) -> Result<Option<scolumns::pools::Row>, StoreError> {
                let opts = read_opts_no_cache();
                pools::get(&self.storage, |key| self.db.get_pinned_opt(key, &opts), pool)
            }

            fn account(
                &self,
                credential: &Credential,
            ) -> Result<Option<scolumns::accounts::Row>, StoreError> {
                let opts = read_opts_no_cache();
                accounts::get(&self.storage, |key| self.db.get_pinned_opt(key, &opts), credential)
            }

            fn drep(
                &self,
                credential: &Credential,
            ) -> Result<Option<scolumns::dreps::Row>, StoreError> {
                let opts = read_opts_no_cache();
                dreps::get(&self.storage, |key| self.db.get_pinned_opt(key, &opts), credential)
            }

            fn cc_member(
                &self,
                credential: &Credential,
            ) -> Result<Option<scolumns::cc_members::Row>, StoreError> {
                let opts = read_opts_fill_cache();
                cc_members::get(&self.storage, |key| self.db.get_pinned_opt(key, &opts), credential)
            }

            fn proposal(
                &self,
                id: &ProposalId,
            ) -> Result<Option<scolumns::proposals::Row>, StoreError> {
                let opts = read_opts_fill_cache();
                proposals::get(&self.storage, |key| self.db.get_pinned_opt(key, &opts), id)
            }

            fn utxo(
                &self,
                input: &TransactionInput,
                cache_policy: CachePolicy,
            ) -> Result<Option<MemoizedTransactionOutput>, StoreError> {
                let opts = match cache_policy {
                    CachePolicy::Bypass => read_opts_no_cache(),
                    CachePolicy::Fill => read_opts_fill_cache(),
                };
                utxo::get(&self.storage, |key| self.db.get_pinned_opt(key, &opts), input)
            }

            fn iter_utxos(
                &self,
            ) -> Result<impl Iterator<Item = (scolumns::utxo::Key, scolumns::utxo::Value)>, StoreError>
            {
                iter(
                    &self.storage,
                    |mode, opts| self.db.iterator_opt(mode, opts),
                    utxo::PREFIX,
                )
            }

            fn iter_stake_distribution(&self) -> Result<impl Iterator<Item = StakeEntry>, StoreError> {
                iter_raw::<_, _, StakeEntry>(
                    |mode, opts| self.db.iterator_opt(mode, opts),
                    utxo::PREFIX,
                    |_, value| from_store(value, &self.storage),
                )
            }

            fn pots(&self) -> Result<Pots, StoreError> {
                let opts = read_opts_fill_cache();
                pots::get(&self.storage, |key| self.db.get_pinned_opt(key, &opts))
            }

            fn iter_accounts(
                &self,
            ) -> Result<impl Iterator<Item = (scolumns::accounts::Key, scolumns::accounts::Row)>, StoreError>
            {
                iter(
                    &self.storage,
                    |mode, opts| self.db.iterator_opt(mode, opts),
                    accounts::PREFIX,
                )
            }

            fn iter_recently_unregistered_accounts(
                &self,
            ) -> Result<impl Iterator<Item = scolumns::recently_unregistered_accounts::Key>, StoreError>
            {
                iter::<_, scolumns::recently_unregistered_accounts::Value, _, _>(
                    &self.storage,
                    |mode, opts| self.db.iterator_opt(mode, opts),
                    recently_unregistered_accounts::PREFIX,
                ).map(|iterator| iterator.map(|(k, _)| k))
            }

            fn iter_block_issuers(
                &self,
            ) -> Result<impl Iterator<Item = (scolumns::slots::Key, scolumns::slots::Value)>, StoreError>
            {
                iter(
                    &self.storage,
                    |mode, opts| self.db.iterator_opt(mode, opts),
                    slots::PREFIX,
                )
            }

            fn iter_pools(
                &self,
            ) -> Result<impl Iterator<Item = (scolumns::pools::Key, scolumns::pools::Row)>, StoreError>
            {
                iter(
                    &self.storage,
                    |mode, opts| self.db.iterator_opt(mode, opts),
                    pools::PREFIX,
                )
            }

            fn iter_dreps(
                &self,
            ) -> Result<impl Iterator<Item = (scolumns::dreps::Key, scolumns::dreps::Row)>, StoreError>
            {
                iter(
                    &self.storage,
                    |mode, opts| self.db.iterator_opt(mode, opts),
                    dreps::PREFIX,
                )
            }

            fn iter_proposals(
                &self,
            ) -> Result<
                impl Iterator<Item = (scolumns::proposals::Key, scolumns::proposals::Row)>,
                StoreError,
            > {
                iter(
                    &self.storage,
                    |mode, opts| self.db.iterator_opt(mode, opts),
                    proposals::PREFIX,
                )
            }

            fn iter_recently_pruned_proposals(
                &self,
            ) -> Result<
                impl Iterator<Item = (scolumns::recently_pruned_proposals::Key, scolumns::recently_pruned_proposals::Value)>,
                StoreError,
            > {
                iter(
                    &self.storage,
                    |mode, opts| self.db.iterator_opt(mode, opts),
                    recently_pruned_proposals::PREFIX,
                )
            }

            fn iter_cc_members(
                &self,
            ) -> Result<
                impl Iterator<Item = (scolumns::cc_members::Key, scolumns::cc_members::Row)>,
                StoreError,
            > {
                iter(
                    &self.storage,
                    |mode, opts| self.db.iterator_opt(mode, opts),
                    cc_members::PREFIX,
                )
            }

            fn iter_votes(
                &self,
            ) -> Result<impl Iterator<Item = (scolumns::votes::Key, scolumns::votes::Row)>, StoreError>
            {
                iter(
                    &self.storage,
                    |mode, opts| self.db.iterator_opt(mode, opts),
                    votes::PREFIX,
                )
            }
        }
    }
}

trait ResolveStoredTip {
    fn resolve_stored_tip(&self, tip: NetworkPoint) -> Result<Point, StoreError> {
        Ok(tip.with_height(BlockHeight::from(0)))
    }
}

impl ResolveStoredTip for RocksDB {
    fn resolve_stored_tip(&self, tip: NetworkPoint) -> Result<Point, StoreError> {
        match self.chain_store.lock().as_ref() {
            None => Ok(tip.with_height(BlockHeight::from(0))),
            Some(chain_store) => chain_store.load_point(&tip.hash()).ok_or_else(|| {
                StoreError::Internal(
                    format!("cannot recover block height for ledger tip {tip}: header not found").into(),
                )
            }),
        }
    }
}

impl ResolveStoredTip for RocksDBSnapshot {}
impl ResolveStoredTip for ReadOnlyRocksDB {}

impl ResolveStoredTip for RocksDBTransactionalContext<'_> {
    fn resolve_stored_tip(&self, tip: NetworkPoint) -> Result<Point, StoreError> {
        self.host.resolve_stored_tip(tip)
    }
}

impl_ReadStore!(RocksDB);
impl_ReadStore!(RocksDBSnapshot);
impl_ReadStore!(ReadOnlyRocksDB);
impl_ReadStore!(for<'a> RocksDBTransactionalContext<'a>);

// TransactionalContext
// ----------------------------------------------------------------------------

pub struct RocksDBTransactionalContext<'a> {
    storage: Storage,
    host: &'a RocksDB,
    db: Transaction<'a, OptimisticTransactionDB>,
}

impl Drop for RocksDBTransactionalContext<'_> {
    fn drop(&mut self) {
        // If the context is dropped without an explicit commit/rollback then we clear the host flag
        // so a subsequent create_transaction() call does not panic.
        if self.host.ongoing_transaction.get() {
            warn!(stores::batch::DROPPED_WITHOUT_CLOSE, outcome = "auto_rolled_back");
            self.host.transaction_ended();
        }
    }
}

impl TransactionalContext<'_> for RocksDBTransactionalContext<'_> {
    fn commit(mut self) -> Result<(), StoreError> {
        debug_span!(stores::batch::COMMIT).in_scope(|| {
            let transaction = std::mem::replace(&mut self.db, self.host.db.transaction());
            let res = transaction.commit().map_err(|err| StoreError::Internal(err.into()));
            self.host.transaction_ended();
            res
        })
    }

    fn rollback(mut self) -> Result<(), StoreError> {
        debug_span!(stores::batch::ROLLBACK).in_scope(|| {
            let transaction = std::mem::replace(&mut self.db, self.host.db.transaction());
            let res = transaction.rollback().map_err(|err| StoreError::Internal(err.into()));
            self.host.transaction_ended();
            res
        })
    }

    fn reset_epoch_transition_progress(&self) -> Result<(), StoreError> {
        self.db.delete(KEY_PROGRESS).map_err(|err| StoreError::Internal(err.into()))
    }

    fn try_epoch_transition(
        &self,
        from: Option<EpochTransitionProgress>,
        to: Option<EpochTransitionProgress>,
    ) -> Result<bool, StoreError> {
        debug_span!(
            stores::ledger::epoch::TRY_TRANSITION,
            from = from.map(|s| s.to_string()).unwrap_or_else(|| "None".to_string()),
            to = to.map(|s| s.to_string()).unwrap_or_else(|| "None".to_string()),
        )
        .in_scope(|| {
            if self.epoch_transition_progress()? != from {
                return Ok(false);
            }

            match to {
                None => self.db.delete(KEY_PROGRESS),
                Some(to) => self.db.put(KEY_PROGRESS, as_value(to)),
            }
            .map_err(|err| StoreError::Internal(err.into()))?;

            Ok(true)
        })
    }

    /// Refund a deposit into an account. If the account no longer exists, returns the unrefunded deposit.
    fn refund(&self, credential: &scolumns::accounts::Key, deposit: Lovelace) -> Result<Lovelace, StoreError> {
        accounts::set_rewards(&self.storage, &self.db, credential, |balance| balance + deposit)
    }

    fn set_protocol_parameters(&self, protocol_parameters: &ProtocolParameters) -> Result<(), StoreError> {
        self.db
            .put(KEY_PROTOCOL_PARAMETERS, as_value(protocol_parameters))
            .map_err(|err| StoreError::Internal(err.into()))
    }

    fn update_constitutional_committee(
        &self,
        status: &ConstitutionalCommitteeStatus,
        added: &BTreeMap<Credential, Epoch>,
        removed: &BTreeSet<Credential>,
    ) -> Result<(), StoreError> {
        self.db.put(KEY_CONSTITUTIONAL_COMMITTEE, as_value(status)).map_err(|err| StoreError::Internal(err.into()))?;

        cc_members::upsert(
            &self.storage,
            &self.db,
            removed.iter().map(|cold_credential| (*cold_credential, (Resettable::Unchanged, Resettable::Reset))),
        )?;

        cc_members::upsert(
            &self.storage,
            &self.db,
            added.iter().map(|(cold_credential, valid_until)| {
                (*cold_credential, (Resettable::Unchanged, Resettable::Set(*valid_until)))
            }),
        )?;

        Ok(())
    }

    fn set_proposals_roots(&self, roots: &ProposalsRoots) -> Result<(), StoreError> {
        self.db.put(KEY_PROPOSALS_ROOTS, as_value(roots)).map_err(|err| StoreError::Internal(err.into()))
    }

    fn set_constitution(&self, constitution: &Constitution) -> Result<(), StoreError> {
        self.db.put(KEY_CONSTITUTION, as_value(constitution)).map_err(|err| StoreError::Internal(err.into()))
    }

    fn set_governance_activity(&self, governance_activity: GovernanceActivity) -> Result<(), StoreError> {
        self.db
            .put(KEY_GOVERNANCE_ACTIVITY, as_value(governance_activity))
            .map_err(|err| StoreError::Internal(err.into()))
    }

    fn set_recently_pruned_proposals<'iter>(
        &self,
        proposals: impl IntoIterator<Item = (&'iter ProposalId, RatificationStatus)>,
    ) -> Result<(), StoreError> {
        recently_pruned_proposals::replace_all(&self.storage, &self.db, proposals)
    }

    /// Remove a list of proposals from the database. This is done when enacting proposals that
    /// cause other proposals to become obsolete.
    fn remove_proposals<T>(&self, proposals: &BTreeMap<ProposalId, T>) -> Result<(), StoreError> {
        proposals::remove(&self.storage, &self.db, proposals)
    }

    /// Prune recently unregistered accounts from the database that are no longer required.
    fn prune_recently_unregistered_accounts(&self, epoch: Epoch) -> Result<(), StoreError> {
        recently_unregistered_accounts::prune(&self.storage, &self.db, epoch)
    }

    fn save(
        &self,
        era_history: &EraHistory,
        protocol_parameters: &ProtocolParameters,
        GovernanceActivity { consecutive_dormant_epochs }: GovernanceActivity,
        governance_activity_reset: Option<GovernanceActivityReset>,
        point: &Point,
        issuer: Option<&scolumns::pools::Key>,
        add: Columns<
            impl Iterator<Item = (scolumns::utxo::Key, scolumns::utxo::Value)>,
            impl Iterator<Item = scolumns::pools::Value>,
            impl Iterator<Item = (scolumns::accounts::Key, scolumns::accounts::Value)>,
            impl Iterator<Item = (scolumns::dreps::Key, scolumns::dreps::Value)>,
            impl Iterator<Item = (scolumns::cc_members::Key, scolumns::cc_members::Value)>,
            impl Iterator<Item = (scolumns::proposals::Key, scolumns::proposals::Value)>,
            impl Iterator<Item = (scolumns::votes::Key, scolumns::votes::Value)>,
        >,
        remove: Columns<
            impl Iterator<Item = scolumns::utxo::Key>,
            impl Iterator<Item = (scolumns::pools::Key, Epoch)>,
            impl Iterator<Item = scolumns::accounts::Key>,
            impl Iterator<Item = (scolumns::dreps::Key, CertificatePointer)>,
            impl Iterator<Item = scolumns::cc_members::Key>,
            impl Iterator<Item = ()>,
            impl Iterator<Item = ()>,
        >,
        withdrawals: impl Iterator<Item = scolumns::accounts::Key>,
    ) -> Result<(), StoreError> {
        match (point, self.tip().ok()) {
            (Point::Specific(new, _, _), Some(Point::Specific(current, _, _)))
                if *new <= current && !self.host.incremental_save =>
            {
                // Skip saving - point is not newer than current tip
            }
            _ => {
                let tip = point.slot_or_default();
                self.db
                    .put(KEY_TIP, as_value(NetworkPoint::from(point)))
                    .map_err(|err| StoreError::Internal(err.into()))?;

                let current_epoch =
                    era_history.slot_to_epoch(tip, tip).map_err(|err| StoreError::Internal(err.into()))?;

                if let Some(issuer) = issuer {
                    slots::put(&self.db, &tip, scolumns::slots::Row::new(*issuer))?;
                }

                let drep_validity_on_update =
                    current_epoch + u64::from(protocol_parameters.drep_expiry) - consecutive_dormant_epochs as u64;

                utxo::add(&self.db, add.utxo)?;
                pools::add(&self.db, add.pools)?;
                dreps::add(&self.storage, &self.db, drep_validity_on_update, add.dreps)?;
                cc_members::upsert(&self.storage, &self.db, add.cc_members)?;
                accounts::add(&self.storage, &self.db, add.accounts)?;
                proposals::add(&self.db, add.proposals)?;

                let voting_dreps = votes::add(&self.db, add.votes)?;

                // Reset validity period of voting dreps.
                if !voting_dreps.is_empty() && !self.host.incremental_save {
                    dreps::set_valid_until(&self.storage, &self.db, voting_dreps, drep_validity_on_update)?;
                }

                accounts::reset_many(&self.storage, &self.db, withdrawals)?;

                utxo::remove(&self.db, remove.utxo)?;
                pools::remove(&self.db, remove.pools)?;
                accounts::remove(&self.db, remove.accounts, current_epoch)?;
                dreps::remove(&self.db, remove.dreps)?;

                // NOTE: Credit drep expiry extension AFTER adding new dreps.
                //
                // The ongoing dormant epoch counter is subtracted from freshly registered DReps, so
                // it's important that they are credited the missing expiry back through this loop
                // as well.
                if let Some(GovernanceActivityReset::Reset) = governance_activity_reset
                    && consecutive_dormant_epochs > 0
                {
                    self.with_dreps(|iterator| {
                        for (_, mut entry) in iterator {
                            if let Some(row) = entry.borrow_mut() {
                                let actual_expiry = row.valid_until + consecutive_dormant_epochs as u64;
                                if actual_expiry >= current_epoch {
                                    row.valid_until = actual_expiry;
                                }
                            }
                        }
                    })?;

                    self.set_governance_activity(GovernanceActivity { consecutive_dormant_epochs: 0 })?;
                }
            }
        }

        Ok(())
    }

    fn with_pots<'db>(
        &self,
        mut with: impl FnMut(Box<dyn std::borrow::BorrowMut<scolumns::pots::Row> + '_>),
    ) -> Result<(), StoreError> {
        let mut err = None;
        let opts = read_opts_fill_cache();
        let proxy = Box::new(BorrowableProxy::new(
            pots::get(&self.storage, |key| self.db.get_pinned_opt(key, &opts))?,
            |pots| {
                let put = pots::put(&self.db, pots);
                if let Err(e) = put {
                    err = Some(e);
                }
            },
        ));

        with(proxy);

        match err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    fn with_utxo(&self, with: impl FnMut(scolumns::utxo::Iter<'_, '_>)) -> Result<(), StoreError> {
        with_prefix_iterator(&self.storage, &self.db, utxo::PREFIX, "utxo", with)
    }

    fn with_pools(&self, with: impl FnMut(scolumns::pools::Iter<'_, '_>)) -> Result<(), StoreError> {
        with_prefix_iterator(&self.storage, &self.db, pools::PREFIX, "pools", with)
    }

    fn with_accounts(&self, with: impl FnMut(scolumns::accounts::Iter<'_, '_>)) -> Result<(), StoreError> {
        with_prefix_iterator(&self.storage, &self.db, accounts::PREFIX, "accounts", with)
    }

    fn with_block_issuers(&self, with: impl FnMut(scolumns::slots::Iter<'_, '_>)) -> Result<(), StoreError> {
        with_prefix_iterator(&self.storage, &self.db, slots::PREFIX, "slots", with)
    }

    fn with_dreps(&self, with: impl FnMut(scolumns::dreps::Iter<'_, '_>)) -> Result<(), StoreError> {
        with_prefix_iterator(&self.storage, &self.db, dreps::PREFIX, "dreps", with)
    }

    fn with_cc_members(&self, with: impl FnMut(scolumns::cc_members::Iter<'_, '_>)) -> Result<(), StoreError> {
        with_prefix_iterator(&self.storage, &self.db, cc_members::PREFIX, "cc_members", with)
    }
}

// Helpers
// ----------------------------------------------------------------------------

/// Splits a vector of numbers into groups of continuous numbers.
/// e.g. `[1, 2, 3, 5, 6, 8]` becomes `[[1, 2, 3], [5, 6], [8]]`.
fn split_continuous(input: Vec<u64>) -> Vec<Vec<u64>> {
    input.into_iter().fold(vec![], |mut acc, x| match acc.last() {
        Some(last_group) if last_group.last().is_some_and(|&last| x == last + 1) => {
            let mut new_acc = acc[..acc.len() - 1].to_vec();
            let mut new_group = last_group.clone();
            new_group.push(x);
            new_acc.push(new_group);
            new_acc
        }
        _ => {
            acc.push(vec![x]);
            acc
        }
    })
}

fn assert_sufficient_snapshots(dir: &Path) -> Result<(), StoreError> {
    debug_span!(stores::ledger::snapshots::VALIDATE).in_scope(|| {
        let snapshots = RocksDB::snapshots(dir)?;
        let snapshots_ranges = split_continuous(snapshots.iter().map(|e| u64::from(*e)).collect());
        let snapshot_count = snapshots.len() as u64;
        let continuous_ranges = snapshots_ranges.len() as u64;

        trace_record!(stores::ledger::snapshots::VALIDATE, snapshot_count, continuous_ranges);

        if snapshots_ranges.is_empty() || (snapshots_ranges.len() != 1 && snapshots_ranges[0].len() < 2) {
            return Err(StoreError::Open(OpenErrorKind::NoStableSnapshot));
        }
        Ok(())
    })
}

/// Configure RocksDB options for the live read-write ledger DB.
///
/// SST index blocks are deliberately kept outside the LRU block cache
/// (`cache_index_and_filter_blocks = false`) and held in RocksDB's `TableCache` (bounded by
/// [`LEDGER_MAX_OPEN_FILES`]):
///
/// 1. Point reads using `ReadOptions::fill_cache(false)` (`CachePolicy::Bypass`) also prevent
///    RocksDB from caching missed index blocks in the block cache, forcing every L1+ lookup to
///    re-read and decompress the entire SST index block.
/// 2. RocksDB's default LRU sharding splits a 16 MiB cache into 32 × 512 KiB shards, which is
///    smaller than a monolithic 64 MiB SST index block (~550–600 KiB uncompressed), causing
///    immediate eviction even on `fill_cache(true)` reads.
fn ledger_live_opts(mut opts: Options) -> Options {
    opts.set_prefix_extractor(SliceTransform::create_fixed_prefix(PREFIX_LEN));
    opts.set_write_buffer_size(LEDGER_WRITE_BUFFER_BYTES);
    opts.set_max_write_buffer_number(LEDGER_MAX_WRITE_BUFFERS);
    opts.set_max_open_files(LEDGER_MAX_OPEN_FILES);

    let cache = Cache::new_lru_cache(LEDGER_BLOCK_CACHE_BYTES);
    let mut block_opts = BlockBasedOptions::default();
    block_opts.set_block_cache(&cache);
    block_opts.set_cache_index_and_filter_blocks(false);
    opts.set_block_based_table_factory(&block_opts);
    opts
}

/// Configure RocksDB options for read-only historical ledger snapshots and inspection handles.
///
/// Snapshots perform one-shot sequential scans asynchronously, so a block cache adds pure memory
/// overhead and `max_open_files` is kept tight to prevent SST index blocks from accumulating.
fn snapshot_readonly_opts(mut opts: Options) -> Options {
    opts.set_prefix_extractor(SliceTransform::create_fixed_prefix(PREFIX_LEN));
    opts.set_max_open_files(SNAPSHOT_MAX_OPEN_FILES);

    let mut block_opts = BlockBasedOptions::default();
    block_opts.disable_cache();
    opts.set_block_based_table_factory(&block_opts);
    opts
}

fn read_opts_no_cache() -> ReadOptions {
    let mut opts = ReadOptions::default();
    opts.fill_cache(false);
    opts
}

fn read_opts_fill_cache() -> ReadOptions {
    let mut opts = ReadOptions::default();
    opts.fill_cache(true);
    opts
}

fn get_or_bail<'a, T>(
    storage: &Storage,
    db_get: impl Fn(&str, &ReadOptions) -> Result<Option<DBPinnableSlice<'a>>, rocksdb::Error>,
    key: &str,
    opts: &ReadOptions,
) -> Result<T, StoreError>
where
    T: std::fmt::Debug + for<'d> cbor::decode::Decode<'d, Storage> + 'static,
{
    get(storage, db_get, key, opts)?.ok_or(StoreError::missing::<T>(key))
}

fn get<'a, T>(
    storage: &Storage,
    db_get: impl Fn(&str, &ReadOptions) -> Result<Option<DBPinnableSlice<'a>>, rocksdb::Error>,
    key: &str,
    opts: &ReadOptions,
) -> Result<Option<T>, StoreError>
where
    T: std::fmt::Debug + for<'d> cbor::decode::Decode<'d, Storage> + 'static,
{
    (db_get)(key, opts)
        .map_err(|err| StoreError::Internal(err.into()))?
        .map(|b| b.decode_stored_no_leftovers(storage))
        .transpose()
        .map_err(StoreError::Undecodable)
}

fn new_raw_iterator<'db, DB, F>(db_iter_opt: F, prefix: &[u8]) -> rocksdb::DBRawIteratorWithThreadMode<'db, DB>
where
    DB: DBAccess,
    F: FnOnce(IteratorMode<'_>, ReadOptions) -> DBIteratorWithThreadMode<'db, DB>,
{
    let mut opts = ReadOptions::default();
    opts.set_prefix_same_as_start(true);
    opts.fill_cache(false);
    opts.set_readahead_size(SCAN_READAHEAD_BYTES);
    (db_iter_opt)(IteratorMode::From(prefix, Direction::Forward), opts).into()
}

#[expect(clippy::panic)]
fn from_store<T>(bytes: &[u8], storage: &Storage) -> T
where
    T: for<'d> cbor::Decode<'d, Storage>,
{
    bytes.decode_stored_no_leftovers(storage).unwrap_or_else(|e| {
        panic!("unable to decode {} as <{}>: {e:?}", hex::encode(bytes), std::any::type_name::<T>(),)
    })
}

pub fn iter<'a, 'b, K, V, DB, F>(
    storage: &'a Storage,
    db_iter_opt: F,
    prefix: [u8; PREFIX_LEN],
) -> Result<impl Iterator<Item = (K, V)> + 'a, StoreError>
where
    DB: 'a + 'b + DBAccess,
    F: FnOnce(IteratorMode<'_>, ReadOptions) -> DBIteratorWithThreadMode<'b, DB> + 'a,
    'b: 'a,
    K: for<'d> cbor::Decode<'d, Storage> + 'a,
    V: for<'d> cbor::Decode<'d, Storage> + 'a,
{
    iter_raw(db_iter_opt, prefix, move |key, value| {
        let k = from_store::<K>(&key[PREFIX_LEN..], storage);
        let v = from_store::<V>(value, storage);
        (k, v)
    })
}

#[inline]
pub fn iter_raw<'db, DB, F, T>(
    db_iter_opt: F,
    prefix: impl AsRef<[u8]>,
    to_item: impl Fn(&[u8], &[u8]) -> T,
) -> Result<impl Iterator<Item = T>, StoreError>
where
    DB: DBAccess + 'db,
    F: FnOnce(IteratorMode<'_>, ReadOptions) -> DBIteratorWithThreadMode<'db, DB>,
{
    let mut iterator = new_raw_iterator(db_iter_opt, prefix.as_ref());
    Ok(std::iter::from_fn(move || {
        if let Some((key, value)) = iterator.item() {
            let item = to_item(key, value);
            iterator.next();
            return Some(item);
        }

        None
    }))
}

/// An generic column iterator, provided that rows from the column are (de)serialisable.
#[expect(clippy::panic)]
fn with_prefix_iterator<
    K: Clone + fmt::Debug + for<'d> cbor::Decode<'d, Storage> + cbor::Encode<Storage>,
    V: Clone + fmt::Debug + for<'d> cbor::Decode<'d, Storage> + cbor::Encode<Storage>,
    DB,
>(
    storage: &Storage,
    db: &rocksdb::Transaction<'_, DB>,
    prefix: [u8; PREFIX_LEN],
    collection: &'static str,
    mut with: impl FnMut(IterBorrow<'_, '_, K, Option<V>>),
) -> Result<(), StoreError> {
    debug_span!(stores::ledger::ITER_SCAN, db_collection_name = collection).in_scope(|| {
        let mut opts = ReadOptions::default();
        opts.set_prefix_same_as_start(true);
        opts.fill_cache(false);
        opts.set_readahead_size(SCAN_READAHEAD_BYTES);
        let mut iterator = amaru_iter_borrow::new_with::<PREFIX_LEN, _, _, _>(
            db.iterator_opt(IteratorMode::From(&prefix, Direction::Forward), opts).map(|item| {
                // TODO: clarify what kind of errors can come from the database at this point.
                // We are merely iterating over a collection.
                item.unwrap_or_else(|e| panic!("unexpected database error: {e:?}"))
            }),
            *storage,
        );

        with(iterator.as_iter_borrow());

        let rows_scanned = iterator.rows_seen();
        let mut rows_written: u64 = 0;
        let mut rows_deleted: u64 = 0;
        for (k, v) in iterator.into_iter_updates() {
            match v {
                Some(v) => {
                    rows_written += 1;
                    db.put(k, as_value(v))
                }
                None => {
                    rows_deleted += 1;
                    db.delete(k)
                }
            }
            .map_err(|err| StoreError::Internal(err.into()))?;
        }
        trace_record!(stores::ledger::ITER_SCAN, rows_scanned, rows_written, rows_deleted);
        Ok(())
    })
}

/// Look for the successor of a prefix, to construct upper-bound of seek ranges. Returns `None` if
/// the prefix is already all `0xff`.
pub fn prefix_successor(prefix: &[u8]) -> Option<Vec<u8>> {
    let mut next = prefix.to_vec();

    while let Some(byte) = next.pop() {
        if byte != 0xff {
            next.push(byte + 1);
            return Some(next);
        }
    }

    None
}

// Tests
// ----------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use amaru_kernel::PREPROD_ERA_HISTORY;
    use amaru_ledger::store::{OpenErrorKind, Store, StoreError};
    use proptest::test_runner::TestRunner;
    use tempfile::TempDir;

    use super::is_rocksdb_lock_error;
    #[cfg(not(target_os = "windows"))]
    use crate::tests::test_read_proposal;
    use crate::{
        rocksdb::{DIR_LIVE_DB, ReadOnlyRocksDB, RocksDB, RocksDbConfig, split_continuous},
        tests::{
            Fixture, add_test_data_to_store, test_epoch_transition, test_read_account, test_read_drep, test_read_pool,
            test_read_utxo, test_refund_account, test_remove_account, test_remove_drep, test_remove_pool,
            test_remove_utxo, test_slot_updated, test_treasury_withdrawal_debits_pots,
        },
    };

    fn setup_rocksdb_store(runner: &mut TestRunner) -> Result<(RocksDB, Fixture), StoreError> {
        let tmp_dir = TempDir::new().expect("failed to create temp dir");

        let store =
            RocksDB::empty(&RocksDbConfig::new(tmp_dir.path().into())).map_err(|e| StoreError::Internal(e.into()))?;

        let fixture = add_test_data_to_store(&store, &PREPROD_ERA_HISTORY, runner)?;
        Ok((store, fixture))
    }

    #[test]
    fn open_one_writer_and_one_reader() {
        use std::fs::File;

        use tempfile::TempDir;

        let dir = TempDir::new().unwrap();
        let file_path = dir.path().join("0");
        let _fake_snapshot = File::create(&file_path).unwrap();

        let rw_db = RocksDB::new(&RocksDbConfig::new(dir.path().into())).inspect_err(|e| eprintln!("{e:#?}"));
        assert!(matches!(rw_db, Ok(..)));

        let ro_db = ReadOnlyRocksDB::new(&RocksDbConfig::new(dir.path().into())).inspect_err(|e| eprintln!("{e:#?}"));
        assert!(matches!(ro_db, Ok(..)));
    }

    #[test]
    fn read_only_open_does_not_create_missing_live_database() {
        use std::fs::File;

        let dir = TempDir::new().unwrap();
        let _fake_snapshot = File::create(dir.path().join("0")).unwrap();
        let live_dir = dir.path().join(DIR_LIVE_DB);

        let result = ReadOnlyRocksDB::new(&RocksDbConfig::new(dir.path().into()));

        assert!(matches!(
            result,
            Err(StoreError::Open(OpenErrorKind::IO { source, .. })) if source.kind() == std::io::ErrorKind::NotFound
        ));
        assert!(!live_dir.exists());
    }

    #[test]
    fn read_only_open_without_snapshots_returns_no_stable_snapshot() {
        let dir = TempDir::new().unwrap();

        let result = ReadOnlyRocksDB::new(&RocksDbConfig::new(dir.path().into()));

        assert!(matches!(result, Err(StoreError::Open(OpenErrorKind::NoStableSnapshot))));
    }

    #[test]
    fn open_locked_writer_returns_locked_error() {
        let dir = TempDir::new().unwrap();
        let _db = RocksDB::empty(&RocksDbConfig::new(dir.path().into())).expect("first writer opens");

        let result = RocksDB::empty(&RocksDbConfig::new(dir.path().into()));

        assert!(matches!(result, Err(StoreError::Open(OpenErrorKind::Locked { .. }))));
    }

    #[test]
    fn rocksdb_lock_error_requires_contention() {
        assert!(is_rocksdb_lock_error("IO error: While lock file: db/live/LOCK: Resource temporarily unavailable"));
        assert!(is_rocksdb_lock_error(
            "IO error: lock hold by current process, acquire time 123 acquiring thread 456: db/live/LOCK: No locks available"
        ));
        assert!(is_rocksdb_lock_error(
            "IO error: Failed to create lock file: C:\\db\\LOCK: The process cannot access the file because it is being used by another process."
        ));
        assert!(!is_rocksdb_lock_error("IO error: while open a file for lock: db/live/LOCK: Permission denied"));
        assert!(!is_rocksdb_lock_error(
            "IO error: while open a file for lock: db/live/LOCK: Resource temporarily unavailable"
        ));
        assert!(!is_rocksdb_lock_error(
            "IO error: while open a file for lock: db/live/LOCK: No such file or directory"
        ));
        assert!(!is_rocksdb_lock_error("IO error: While lock file: db/live/LOCK: No locks available"));
        assert!(!is_rocksdb_lock_error(
            "IO error: While lock file: db/live/MANIFEST: Resource temporarily unavailable"
        ));
    }

    #[test]
    fn test_rocksdb_read_account() {
        let mut runner = TestRunner::default();
        let (store, fixture) = setup_rocksdb_store(&mut runner).expect("Failed to setup store");
        test_read_account(&store, &fixture);
    }

    #[test]
    fn test_rocksdb_read_pool() {
        let mut runner = TestRunner::default();
        let (store, fixture) = setup_rocksdb_store(&mut runner).expect("Failed to setup store");
        test_read_pool(&store, &fixture);
    }

    #[test]
    fn test_rocksdb_read_drep() {
        let mut runner = TestRunner::default();
        let (store, fixture) = setup_rocksdb_store(&mut runner).expect("Failed to setup store");
        test_read_drep(&store, &fixture);
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn test_rocksdb_read_proposal() {
        let mut runner = TestRunner::default();
        let (store, fixture) = setup_rocksdb_store(&mut runner).expect("Failed to setup store");
        test_read_proposal(&store, &fixture);
    }

    #[test]
    fn test_rocksdb_refund_account() -> Result<(), StoreError> {
        let mut runner = TestRunner::default();
        let (store, fixture) = setup_rocksdb_store(&mut runner)?;
        test_refund_account(&store, &fixture, &mut runner)
    }

    #[test]
    fn test_rocksdb_epoch_transition() -> Result<(), StoreError> {
        let mut runner = TestRunner::default();
        let (store, _) = setup_rocksdb_store(&mut runner)?;
        test_epoch_transition(&store)
    }

    #[test]
    fn test_rocksdb_treasury_withdrawal_debits_pots() -> Result<(), StoreError> {
        let mut runner = TestRunner::default();
        let (store, fixture) = setup_rocksdb_store(&mut runner)?;
        test_treasury_withdrawal_debits_pots(&store, &fixture, &mut runner)
    }

    #[test]
    fn test_rocksdb_slot_updated() -> Result<(), StoreError> {
        let mut runner = TestRunner::default();
        let (store, fixture) = setup_rocksdb_store(&mut runner)?;
        test_slot_updated(&store, &fixture)
    }

    #[test]
    fn test_rocksdb_read_utxo() {
        let mut runner = TestRunner::default();
        let (store, fixture) = setup_rocksdb_store(&mut runner).expect("Failed to setup store");
        test_read_utxo(&store, &fixture);
    }
    #[test]
    fn test_rocksdb_remove_utxo() -> Result<(), StoreError> {
        let mut runner = TestRunner::default();
        let (store, fixture) = setup_rocksdb_store(&mut runner)?;
        test_remove_utxo(&store, &fixture)
    }

    #[test]
    fn test_rocksdb_remove_account() -> Result<(), StoreError> {
        let mut runner = TestRunner::default();
        let (store, fixture) = setup_rocksdb_store(&mut runner)?;
        test_remove_account(&store, &fixture)
    }

    #[test]
    fn test_rocksdb_remove_pool() -> Result<(), StoreError> {
        let mut runner = TestRunner::default();
        let (store, fixture) = setup_rocksdb_store(&mut runner)?;
        test_remove_pool(&store, &fixture)
    }

    #[test]
    fn test_rocksdb_remove_drep() -> Result<(), StoreError> {
        let mut runner = TestRunner::default();
        let (store, fixture) = setup_rocksdb_store(&mut runner)?;
        test_remove_drep(&store, &fixture)
    }

    #[test]
    #[ignore]
    fn test_rocksdb_iterate_cc_members() {
        unimplemented!()
    }

    #[test]
    #[ignore]
    fn test_rocksdb_remove_cc_members() {
        unimplemented!()
    }

    #[test]
    fn dropping_transaction_does_not_leak_ongoing_flag() {
        let tmp_dir = TempDir::new().unwrap();
        let store = RocksDB::empty(&RocksDbConfig::new(tmp_dir.path().into())).unwrap();

        // Open a transaction and drop it without committing or rolling back.
        drop(store.create_transaction());

        // Since the previous transaction is dropped and has been properly cleared, we should be able
        // to create a new one.
        let _ = store.create_transaction();
    }

    /// `with_transaction` rolls back the transaction on `Err`.
    #[test]
    fn with_transaction_rolls_back_on_err() {
        let tmp_dir = TempDir::new().unwrap();
        let store = RocksDB::empty(&RocksDbConfig::new(tmp_dir.path().into())).unwrap();

        let outcome: Result<(), StoreError> = store.with_transaction(|_tx| Err(StoreError::Send));
        assert!(matches!(outcome, Err(StoreError::Send)));

        // The previous transaction is properly closed so we should be able to create a new one.
        let _ = store.create_transaction();
    }

    #[test]
    fn split_all_continuous() {
        let input = vec![1, 2, 3, 4, 5];
        let expected = vec![vec![1, 2, 3, 4, 5]];
        assert_eq!(split_continuous(input), expected);
    }

    #[test]
    fn split_mixed_groups() {
        let input = vec![1, 2, 3, 5, 6, 10];
        let expected = vec![vec![1, 2, 3], vec![5, 6], vec![10]];
        assert_eq!(split_continuous(input), expected);
    }

    #[test]
    fn rejects_trailing_bytes_in_stored_tip() {
        use amaru_kernel::{NetworkPoint, ToStoredCbor};
        use amaru_ledger::store::ReadStore;

        let dir = TempDir::new().unwrap();
        let store = RocksDB::empty(&RocksDbConfig::new(dir.path().into())).unwrap();
        let mut bytes = NetworkPoint::Origin.encode_stored_default();
        bytes.push(0);
        store.db.put(super::KEY_TIP, bytes).unwrap();
        assert!(matches!(store.tip(), Err(StoreError::Undecodable(_))));
    }

    #[test]
    fn storage_reads_legacy_outputs_and_hard_fork_proposals_after_reopening() {
        use amaru_kernel::{
            BytesExt, Epoch, GovernanceAction, Hash, MemoizedTransactionOutput, Proposal, ProposalId, ProposalPointer,
            TransactionInput, Value,
            cbor::{Decoder, DecoderExt},
            protocol_version::{PROTOCOL_VERSION_11, PROTOCOL_VERSION_12},
        };
        use amaru_ledger::store::{CachePolicy, ReadStore, TransactionalContext, columns::proposals::Row};

        use crate::rocksdb::{common::as_value, ledger::columns::proposals};

        let tmp_dir = TempDir::new().unwrap();
        let cfg = RocksDbConfig::new(tmp_dir.path().into());
        let input = TransactionInput { transaction_id: Hash::new([0xab; 32]), index: 0 };
        let id = ProposalId { transaction_id: input.transaction_id, proposal_index: 0 };
        // Frozen Conway key and output with an empty multi-asset bundle.
        let key =
            hex::decode("7574786f825820abababababababababababababababababababababababababababababababab00").unwrap();
        let bytes =
            hex::decode("82581d6100000000000000000000000000000000000000000000000000000000821a000f4240a0").unwrap();
        let output = bytes.decode_versioned_no_leftovers::<MemoizedTransactionOutput>(&PROTOCOL_VERSION_11).unwrap();
        assert_eq!(output.value, Value::Coin(1_000_000));
        assert!(bytes.decode_versioned_no_leftovers::<MemoizedTransactionOutput>(&PROTOCOL_VERSION_12).is_err());

        let proposal = hex::decode(concat!(
            "838282010000018400581de000000000000000000000000000000000000000000000000000000000",
            "8301f6820c0082616158200000000000000000000000000000000000000000000000000000000000000000"
        ))
        .unwrap();
        let row: Row = proposal.decode_stored_default_no_leftovers().unwrap();
        // Only the proposal itself has a protocol encoding. The pointer and expiry belong to the stored row.
        let mut decoder = Decoder::new(&proposal);
        assert_eq!(decoder.array().unwrap(), Some(3));
        assert_eq!(decoder.decode_stored_default::<ProposalPointer>().unwrap(), row.proposed_in);
        assert_eq!(decoder.decode_stored_default::<Epoch>().unwrap(), row.valid_until);
        let proposal_bytes = &proposal[decoder.position()..];
        let action: Proposal = proposal_bytes.decode_versioned_no_leftovers(&PROTOCOL_VERSION_11).unwrap();
        assert_eq!(action, row.proposal);
        assert_eq!(row.proposal.gov_action, GovernanceAction::HardForkInitiation(None, PROTOCOL_VERSION_12));
        {
            let store = RocksDB::empty(&cfg).unwrap();
            let tx = store.create_transaction();
            tx.db.put(key, bytes).unwrap();
            proposals::add(&tx.db, std::iter::once((id, row.clone()))).unwrap();
            tx.commit().unwrap();
        }
        let store = RocksDB::empty(&cfg).unwrap();
        let stored = store.utxo(&input, CachePolicy::Bypass).unwrap().unwrap();
        assert_eq!(stored, output);
        assert!(
            as_value(stored).decode_versioned_no_leftovers::<MemoizedTransactionOutput>(&PROTOCOL_VERSION_12).is_ok()
        );
        assert_eq!(store.proposal(&id).unwrap(), Some(row.clone()));
        assert_eq!(store.iter_proposals().unwrap().collect::<Vec<_>>(), vec![(id, row)]);
    }

    #[test]
    fn utxo_cache_policy_controls_block_cache_fill() {
        use amaru_kernel::{Address, Hash, MemoizedDatum, MemoizedTransactionOutput, TransactionInput, Value};
        use amaru_ledger::store::{CachePolicy, ReadStore, TransactionalContext};

        let tmp_dir = TempDir::new().unwrap();
        let cfg = RocksDbConfig::new(tmp_dir.path().into());
        let input = TransactionInput { transaction_id: Hash::new([0xAB; 32]), index: 0 };
        let output = MemoizedTransactionOutput::new(
            Address::from_bytes(&[0x61; 29]).unwrap(),
            Value::Coin(2_000_000),
            MemoizedDatum::None,
            None,
        );

        {
            let store = RocksDB::empty(&cfg).unwrap();
            let tx = store.create_transaction();
            crate::rocksdb::ledger::columns::utxo::add(&tx.db, std::iter::once((input, output.clone()))).unwrap();
            tx.commit().unwrap();
            store.db.flush().unwrap();
            // Compact out of L0 so SST index handling reflects real multi-level L1+ tables.
            store.db.compact_range::<&[u8], &[u8]>(None, None);
        }

        let store = RocksDB::empty(&cfg).unwrap();
        let usage_before = store.db.property_int_value("rocksdb.block-cache-usage").unwrap().unwrap_or(0);

        // `CachePolicy::Bypass` (`fill_cache = false`) keeps SST index blocks in TableCache
        // and does not populate the LRU data block cache.
        assert!(store.utxo(&input, CachePolicy::Bypass).unwrap().is_some());
        let usage_after_bypass = store.db.property_int_value("rocksdb.block-cache-usage").unwrap().unwrap_or(0);
        assert_eq!(usage_after_bypass, usage_before);
        let table_readers_mem = store.db.property_int_value("rocksdb.estimate-table-readers-mem").unwrap().unwrap_or(0);
        assert!(table_readers_mem > 0, "expected compacted SST index block to reside in TableCache");

        // Repeated `CachePolicy::Bypass` read still does not populate the data block cache.
        assert!(store.utxo(&input, CachePolicy::Bypass).unwrap().is_some());
        let usage_after_second_bypass = store.db.property_int_value("rocksdb.block-cache-usage").unwrap().unwrap_or(0);
        assert_eq!(usage_after_second_bypass, usage_before);

        // Reading with `CachePolicy::Fill` (`fill_cache = true`) inserts the data block into the block cache.
        assert!(store.utxo(&input, CachePolicy::Fill).unwrap().is_some());
        let usage_after_fill = store.db.property_int_value("rocksdb.block-cache-usage").unwrap().unwrap_or(0);
        assert!(
            usage_after_fill > usage_after_second_bypass,
            "expected CachePolicy::Fill to populate block cache ({usage_after_fill} <= {usage_after_second_bypass})"
        );
    }
}
