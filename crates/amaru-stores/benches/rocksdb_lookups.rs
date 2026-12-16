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

#![expect(clippy::expect_used, reason = "benchmark setup failures are fatal")]
#![expect(clippy::unwrap_used, reason = "benchmark setup failures are fatal")]

//! Point-lookup benchmarks for RocksDB SST index-block caching in `amaru-stores`.
//!
//! Seeds a single compacted multi-level database whose monolithic SST index block exceeds
//! RocksDB's 512 KiB default LRU cache shard size, then compares:
//!
//! - Production [`RocksDB`] `ReadStore::utxo` lookups (`CachePolicy::Bypass` vs `CachePolicy::Fill`).
//! - Raw RocksDB reads across `cache_index_and_filter_blocks` (`true` vs `false`), shard count
//!   (default 32×512 KiB shards vs single 16 MiB shard), and `ReadOptions::fill_cache` (`false` vs
//!   `true`).

use std::{
    fmt,
    path::PathBuf,
    sync::{Mutex, OnceLock},
};

use amaru_kernel::TransactionInput;
use amaru_ledger::store::{
    CachePolicy, ReadStore,
    columns::utxo::tests::{any_memoized_transaction_output, any_txin},
};
use amaru_stores::rocksdb::{
    LEDGER_BLOCK_CACHE_BYTES, LEDGER_MAX_OPEN_FILES, RocksDB, RocksDbConfig,
    common::{PREFIX_LEN, as_key, as_value},
    ledger::columns::utxo,
};
use divan::{Bencher, black_box};
use proptest::{
    strategy::{Strategy, ValueTree},
    test_runner::TestRunner,
};
use rocksdb::{BlockBasedOptions, Cache, DB, LruCacheOptions, Options, ReadOptions, SliceTransform, WriteBatch};
use tempfile::TempDir;

fn main() {
    let _cleanup = FixtureCleanup;
    divan::main();
}

/// Drops the shared [`TempDir`] when `main` exits (including on unwind), since Rust does not run
/// `Drop` on `static` items.
struct FixtureCleanup;

impl Drop for FixtureCleanup {
    fn drop(&mut self) {
        if let Some(fixture) = FIXTURE.get()
            && let Ok(mut guard) = fixture.dir.lock()
        {
            drop(guard.take());
        }
    }
}

/// Number of UTxO entries seeded into the compacted fixture.
///
/// Sized to produce a full ~64 MiB bottom-level SST whose monolithic binary-search index block
/// exceeds RocksDB's 512 KiB default LRU shard capacity.
const UTXO_COUNT: usize = 650_000;

/// Pool of distinct realistic CBOR-encoded UTxO values generated via proptest.
const VALUE_POOL_SIZE: usize = 1_024;

/// Number of random keys retained to cycle through during timed lookups.
const SAMPLE_KEYS: usize = 8_192;

/// Keys written per `WriteBatch` while seeding the fixture.
const SEED_BATCH_SIZE: usize = 10_000;

struct Fixture {
    dir: Mutex<Option<TempDir>>,
    root_dir: PathBuf,
    live_dir: PathBuf,
    txins: Vec<TransactionInput>,
    raw_keys: Vec<Vec<u8>>,
}

static FIXTURE: OnceLock<Fixture> = OnceLock::new();

fn fixture() -> &'static Fixture {
    FIXTURE.get_or_init(build_fixture)
}

fn build_fixture() -> Fixture {
    let dir = TempDir::new().expect("create benchmark tempdir");
    let root_dir = dir.path().to_path_buf();
    let live_dir = root_dir.join("live");

    let mut runner = TestRunner::deterministic();
    let txin_strategy = any_txin();
    let output_strategy = any_memoized_transaction_output();

    let encoded_values: Vec<Vec<u8>> =
        (0..VALUE_POOL_SIZE).map(|_| as_value(output_strategy.new_tree(&mut runner).unwrap().current())).collect();

    let mut opts = Options::default();
    opts.create_if_missing(true);
    opts.set_prefix_extractor(SliceTransform::create_fixed_prefix(PREFIX_LEN));
    // Keep all seeded entries in a single compacted SST so its monolithic index block exceeds
    // RocksDB's 512 KiB default LRU cache shard size (matching full 64 MiB mainnet/preprod SSTs).
    opts.set_target_file_size_base(128 * 1024 * 1024);
    let db = DB::open(&opts, &live_dir).expect("open seed db");

    let mut txins = Vec::with_capacity(SAMPLE_KEYS);
    let mut raw_keys = Vec::with_capacity(SAMPLE_KEYS);
    let stride = (UTXO_COUNT / SAMPLE_KEYS).max(1);

    let mut batch = WriteBatch::default();
    for i in 0..UTXO_COUNT {
        let txin = txin_strategy.new_tree(&mut runner).unwrap().current();
        let key = as_key(&utxo::PREFIX, txin);
        batch.put(&key, &encoded_values[i % VALUE_POOL_SIZE]);

        if i % stride == 0 && txins.len() < SAMPLE_KEYS {
            txins.push(txin);
            raw_keys.push(key);
        }

        if (i + 1) % SEED_BATCH_SIZE == 0 {
            db.write(std::mem::take(&mut batch)).expect("write seed batch");
        }
    }
    if !batch.is_empty() {
        db.write(batch).expect("write final seed batch");
    }

    db.flush().expect("flush seed db");
    // Compact out of L0 so index handling matches real L1+ SST files.
    db.compact_range::<&[u8], &[u8]>(None, None);

    let index_mem = db.property_int_value("rocksdb.estimate-table-readers-mem").unwrap().unwrap_or(0);
    assert!(
        index_mem > 512 * 1024,
        "fixture SST index size ({index_mem} B) must exceed 512 KiB default LRU shard capacity"
    );
    drop(db);

    Fixture { dir: Mutex::new(Some(dir)), root_dir, live_dir, txins, raw_keys }
}

#[derive(Clone, Copy)]
enum RawVariant {
    /// `cache_index = true`, default 32×512 KiB shards, `fill_cache = false` (pre-fix `Bypass` on `main`).
    MainBypass,
    /// `cache_index = true`, default 32×512 KiB shards, `fill_cache = true` (pre-fix `Fill` / shard cliff on `main`).
    MainFill,
    /// `cache_index = true`, single 16 MiB shard, `fill_cache = false` (isolates `fill_cache(false)` miss storm).
    SingleShardBypass,
    /// `cache_index = true`, single 16 MiB shard, `fill_cache = true` (isolates 512 KiB shard eviction).
    SingleShardFill,
    /// `cache_index = false` (TableCache), `fill_cache = false` (fixed `Bypass`).
    FixBypass,
    /// `cache_index = false` (TableCache), `fill_cache = true` (fixed `Fill`).
    FixFill,
}

impl fmt::Display for RawVariant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MainBypass => f.write_str("main_cache_idx_bypass"),
            Self::MainFill => f.write_str("main_cache_idx_fill"),
            Self::SingleShardBypass => f.write_str("single_shard_cache_idx_bypass"),
            Self::SingleShardFill => f.write_str("single_shard_cache_idx_fill"),
            Self::FixBypass => f.write_str("fix_table_cache_bypass"),
            Self::FixFill => f.write_str("fix_table_cache_fill"),
        }
    }
}

impl RawVariant {
    fn open_ro(self, path: &std::path::Path) -> (DB, ReadOptions) {
        let mut opts = Options::default();
        opts.set_prefix_extractor(SliceTransform::create_fixed_prefix(PREFIX_LEN));
        opts.set_max_open_files(LEDGER_MAX_OPEN_FILES);

        let cache = match self {
            Self::SingleShardBypass | Self::SingleShardFill => {
                let mut lru = LruCacheOptions::default();
                lru.set_capacity(LEDGER_BLOCK_CACHE_BYTES);
                lru.set_num_shard_bits(0);
                Cache::new_lru_cache_opts(&lru)
            }
            Self::MainBypass | Self::MainFill | Self::FixBypass | Self::FixFill => {
                Cache::new_lru_cache(LEDGER_BLOCK_CACHE_BYTES)
            }
        };

        let mut block_opts = BlockBasedOptions::default();
        block_opts.set_block_cache(&cache);
        let cache_index = !matches!(self, Self::FixBypass | Self::FixFill);
        block_opts.set_cache_index_and_filter_blocks(cache_index);
        if cache_index {
            block_opts.set_pin_l0_filter_and_index_blocks_in_cache(true);
        }
        opts.set_block_based_table_factory(&block_opts);

        let mut ro = ReadOptions::default();
        ro.fill_cache(matches!(self, Self::MainFill | Self::SingleShardFill | Self::FixFill));

        let db = DB::open_for_read_only(&opts, path, false).expect("open benchmark db read-only");
        (db, ro)
    }
}

/// Benchmarks raw RocksDB point lookups across the pre-fix (`main`) and fixed index-block configs.
#[divan::bench(
    sample_count = 200,
    sample_size = 16,
    args = [
        RawVariant::MainBypass,
        RawVariant::MainFill,
        RawVariant::SingleShardBypass,
        RawVariant::SingleShardFill,
        RawVariant::FixBypass,
        RawVariant::FixFill,
    ]
)]
fn raw_point_lookup(bencher: Bencher<'_, '_>, variant: RawVariant) {
    let fixture = fixture();
    let (db, ro) = variant.open_ro(&fixture.live_dir);
    let mut idx = 0usize;

    bencher.bench_local(|| {
        let key = &fixture.raw_keys[idx % fixture.raw_keys.len()];
        idx = idx.wrapping_add(1);
        let val = db.get_pinned_opt(black_box(key), &ro).expect("rocksdb get");
        black_box(val.expect("key exists").len())
    });
}

/// Benchmarks Amaru's live [`RocksDB`] `ReadStore::utxo` (including CBOR key encode + output decode).
#[divan::bench(sample_count = 200, sample_size = 16, args = [CachePolicy::Bypass, CachePolicy::Fill])]
fn live_store_utxo(bencher: Bencher<'_, '_>, policy: CachePolicy) {
    let fixture = fixture();
    let cfg = RocksDbConfig::new(fixture.root_dir.clone());
    let store = RocksDB::empty(&cfg).expect("open live RocksDB store");
    let mut idx = 0usize;

    bencher.bench_local(|| {
        let txin = &fixture.txins[idx % fixture.txins.len()];
        idx = idx.wrapping_add(1);
        black_box(store.utxo(black_box(txin), policy).expect("utxo lookup").is_some())
    });
}
