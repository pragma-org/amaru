// Copyright 2025 PRAGMA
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

use std::path::PathBuf;

use amaru_kernel::{HeaderHash, NetworkPoint, Slot, from_cbor};
use amaru_ouroboros_traits::StoreError;
use rocksdb::{BlockBasedOptions, Cache, DB, Options};

use crate::rocksdb::{RocksDbConfig, is_rocksdb_lock_error};

pub(crate) const CONSENSUS_PREFIX_LEN: usize = 5;

/// Dedicated LRU block cache for the live chain DB (recent headers and tip blocks). SST index
/// blocks live in RocksDB's `TableCache`, bounded by [`CHAIN_MAX_OPEN_FILES`].
pub const CHAIN_BLOCK_CACHE_BYTES: usize = 32 * 1024 * 1024;

/// Memtable size per write buffer for the live chain DB.
///
/// Sized for worst-case block-fetch batches (`MAX_MISSING_BLOCKS_PER_BATCH` = 25 blocks × ~90 KiB
/// max body ≈ 2.2 MiB plus headers/metadata overhead) with headroom to keep L0 flush and
/// compaction write amplification low during catch-up sync. Revisit this value if
/// `MAX_MISSING_BLOCKS_PER_BATCH` or the maximum block body size increases.
pub const CHAIN_WRITE_BUFFER_BYTES: usize = 16 * 1024 * 1024;

/// Maximum active + immutable memtables for the live chain DB.
pub const CHAIN_MAX_WRITE_BUFFERS: i32 = 2;

/// Bound SST file handles in RocksDB's TableCache for the live chain DB.
pub const CHAIN_MAX_OPEN_FILES: i32 = 256;

/// Bound SST file handles for read-only chain DB inspection handles.
pub const CHAIN_READONLY_MAX_OPEN_FILES: i32 = 64;

/// Current version of chain DB format expected by this code, as a simple number.
/// Increment this number by 1 every time the "schema" is updated, eg. a new
/// type of keys is added, prefixes are changed, etc. then provide a migration
/// function from the previous version.
pub const CHAIN_DB_VERSION: u16 = 7;

pub(crate) const ANCHOR_PREFIX: [u8; CONSENSUS_PREFIX_LEN] = *b"ancho";
pub(crate) const BEST_CHAIN_PREFIX: [u8; CONSENSUS_PREFIX_LEN] = *b"best_";
pub(crate) const BLOCK_PREFIX: [u8; CONSENSUS_PREFIX_LEN] = *b"block";
/// CBOR `(slot, parent_hash)` for verified archive blocks, keyed by header hash.
pub(crate) const BLOCK_METADATA_PREFIX: [u8; CONSENSUS_PREFIX_LEN] = *b"bmeta";
/// CBOR `NetworkPoint` of the last historical block at each big-endian slot.
pub(crate) const HISTORICAL_BLOCK_PREFIX: [u8; CONSENSUS_PREFIX_LEN] = *b"histo";
pub(crate) const CHAIN_PREFIX: [u8; CONSENSUS_PREFIX_LEN] = *b"chain";
pub(crate) const CHILD_PREFIX: [u8; CONSENSUS_PREFIX_LEN] = *b"child";
pub(crate) const HEADER_PREFIX: [u8; CONSENSUS_PREFIX_LEN] = *b"heade";
pub(crate) const NONCES_PREFIX: [u8; CONSENSUS_PREFIX_LEN] = *b"nonce";
pub(crate) const OPCERT_PREFIX: [u8; CONSENSUS_PREFIX_LEN] = *b"ocert";

pub(crate) fn historical_block_key(slot: Slot) -> [u8; CONSENSUS_PREFIX_LEN + 8] {
    let mut key = [0; CONSENSUS_PREFIX_LEN + 8];
    key[..CONSENSUS_PREFIX_LEN].copy_from_slice(&HISTORICAL_BLOCK_PREFIX);
    key[CONSENSUS_PREFIX_LEN..].copy_from_slice(&slot.as_u64().to_be_bytes());
    key
}

pub(crate) fn block_metadata_key(hash: &HeaderHash) -> Vec<u8> {
    [&BLOCK_METADATA_PREFIX[..], &hash[..]].concat()
}

pub(crate) fn decode_historical_point(bytes: &[u8]) -> Result<NetworkPoint, StoreError> {
    from_cbor(bytes).ok_or_else(|| StoreError::ReadError { error: "invalid historical block point".into() })
}

/// Configure RocksDB options for the live read-write chain DB.
///
/// SST index blocks are kept outside the LRU block cache (`cache_index_and_filter_blocks = false`)
/// and held in RocksDB's `TableCache` (bounded by [`CHAIN_MAX_OPEN_FILES`]): RocksDB's default LRU
/// sharding splits a 32 MiB cache into 64 × 512 KiB shards, which is smaller than a monolithic
/// 64 MiB SST index block (~540 KiB uncompressed) and would otherwise evict index blocks
/// immediately after every lookup.
pub(crate) fn chain_live_opts(config: &RocksDbConfig) -> Options {
    let mut opts: Options = config.into();
    opts.set_prefix_extractor(rocksdb::SliceTransform::create_fixed_prefix(CONSENSUS_PREFIX_LEN));
    opts.set_write_buffer_size(CHAIN_WRITE_BUFFER_BYTES);
    opts.set_max_write_buffer_number(CHAIN_MAX_WRITE_BUFFERS);
    opts.set_max_open_files(CHAIN_MAX_OPEN_FILES);

    let cache = Cache::new_lru_cache(CHAIN_BLOCK_CACHE_BYTES);
    let mut block_opts = BlockBasedOptions::default();
    block_opts.set_block_cache(&cache);
    block_opts.set_cache_index_and_filter_blocks(false);
    opts.set_block_based_table_factory(&block_opts);
    opts
}

/// Configure RocksDB options for read-only chain DB inspection handles (no block cache).
pub(crate) fn chain_readonly_opts(config: &RocksDbConfig) -> Options {
    let mut opts: Options = config.into();
    opts.set_prefix_extractor(rocksdb::SliceTransform::create_fixed_prefix(CONSENSUS_PREFIX_LEN));
    opts.set_max_open_files(CHAIN_READONLY_MAX_OPEN_FILES);

    let mut block_opts = BlockBasedOptions::default();
    block_opts.disable_cache();
    opts.set_block_based_table_factory(&block_opts);
    opts
}

/// Open a Chain DB for reading and writing.
/// The DB _must_ exist otherwise the function will return an error.
pub fn open_db(config: &RocksDbConfig) -> Result<(PathBuf, DB), StoreError> {
    let basedir = config.dir.clone();
    let mut opts = chain_live_opts(config);
    opts.create_if_missing(false);
    let db = do_open_rocks_db(&basedir, opts)?;
    Ok((basedir, db))
}

/// Create or open a Chain DB for reading and writing.
/// The DB _may_ exist, if it does not it will be created.
pub fn open_or_create_db(config: &RocksDbConfig) -> Result<(PathBuf, DB), StoreError> {
    let basedir = config.dir.clone();
    let mut opts = chain_live_opts(config);
    opts.create_if_missing(true);
    let db = do_open_rocks_db(&basedir, opts)?;
    Ok((basedir, db))
}

fn do_open_rocks_db(basedir: &PathBuf, opts: Options) -> Result<DB, StoreError> {
    let db = DB::open(&opts, basedir).map_err(|error| {
        if is_rocksdb_lock_error(error.as_ref()) {
            StoreError::Locked { path: basedir.clone() }
        } else {
            StoreError::OpenError { error: error.to_string() }
        }
    })?;
    Ok(db)
}
