# AGENTS.md for `amaru-stores`

Crate-local contract for work inside `crates/amaru-stores`. Read the root `AGENTS.md` first.

## Purpose and Boundaries

`amaru-stores` provides the RocksDB and in-memory implementations of Amaru's ledger and chain store traits.

Read EDR 017 (DB versioning & migrations) and EDR 041 (RocksDB configuration & cache policy) before changing storage layouts, options, or cache behavior.

## RocksDB Configuration and Cache Policy (EDR 041)

Do not revert to RocksDB library defaults or expose raw RocksDB knobs as user-facing CLI flags without an EDR update.

- **Separate, bounded caches**: `ledger.db` (`16 MiB` LRU) and `chain.db` (`32 MiB` LRU) use isolated block caches — never share one cache across workloads with different access patterns. Read-only historical snapshots and inspection handles use `disable_cache()`.
- **Bounded memtables and FDs**: Keep explicit `write_buffer_size`, `max_write_buffer_number`, and `max_open_files` caps (`256` live, `64` read-only snapshots). Never set `max_open_files = -1`.
- **Keep `cache_index_and_filter_blocks = false` on live DBs**: SST index blocks live in RocksDB's `TableCache` (bounded by `max_open_files`). Routing monolithic SST index blocks through small LRU block caches triggers severe regressions in RocksDB because (1) `fill_cache(false)` prevents caching index blocks on misses, and (2) default 512 KiB LRU shards evict ~540 KiB SST index blocks immediately.
- **Selective `fill_cache` on `ledger.db`**: Default to `fill_cache(false)` for single-use UTxOs, accounts, pools, DReps, and prefix scans. Opt in via `CachePolicy::Fill` only for economically bounded, high-reuse entries (reference UTxOs, governance proposals, constitutional committee, singletons). Keep `CachePolicy` decisions in the ledger preparation layer, not hardcoded to UTxO semantics inside the store trait.
- **Prefix scans**: Apply `SCAN_READAHEAD_BYTES` (`256 KiB`) with `fill_cache(false)` on full-column scans.

## Schema Versioning and Migrations (EDR 017)

- Any breaking change to key prefixes, value CBOR encodings, or column semantics requires bumping the DB version and providing an explicit migration path (with tests covering upgrade from the previous version).
- Avoid staging unbounded full-table buffers in memory when streaming or chunking writes is feasible (e.g. `pay_rewards`).

## Verification Reflexes

- Run tests: `cargo test -p amaru-stores`
- Benchmark random lookup / cache behavior when changing RocksDB options or read paths:
  - `cargo bench -p amaru-stores --bench rocksdb_lookups`
- Whenever RocksDB limits, cache policy, or resident storage memory changes:
  - Update the analytical model and docs in `crates/amaru/examples/resources_usage_report/` (if present on the branch) and amend EDR 041 if policy changed.
  - Validate end-to-end throughput and RSS on a multi-epoch sync when changing live DB options.
