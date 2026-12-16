---
type: architecture
status: accepted
---

# RocksDB Configuration and Cache Policy

## Context

Amaru embeds RocksDB for three distinct storage workloads:

1. **Live ledger database** (`ledger.<network>.db/live`): read-write `OptimisticTransactionDB` storing UTxOs, accounts, pools, DReps, governance state, and protocol singletons.
2. **Read-only historical ledger snapshots** (`ledger.<network>.db/<epoch>`) and read-only inspection handles: opened asynchronously for one-shot full-column scans (stake distribution and rewards calculations) or CLI queries.
3. **Live chain database** (`chain.<network>.db`): read-write `DB` storing headers, recent block bodies, best-chain pointers, nonces, and opcert sequence numbers.

Previously, every RocksDB instance was opened with library defaults:

- `64 MiB × 2` memtables,
- a `32 MiB` block cache per instance (including read-only snapshots),
- `max_open_files = -1` (unlimited, leaving SST handles and `TableCache`-resident index blocks unbounded and sometimes causing _too many open files_ errors on the OS),
- and `fill_cache = true` on EVERY read and scan.

This had three main drawbacks for a node designed to remain resilient under adversarial workloads within a 2 GiB RAM budget:

- **Adversarial cache inefficiency on the ledger DB**: most transactions spend independent UTxOs once, so a generic block cache offers a misleading nominal speed-up while an attacker can trivially induce cache misses and evict genuinely hot entries.
- **Unbounded native memory and FD growth**: keeping `max_open_files` unlimited and SST index blocks outside the block cache allowed native RSS and open file descriptors to climb across epochs, risking `EMFILE: Too many open files` when snapshot handles and peer sockets coexist.
- **Wasted memory on snapshots**: read-only snapshots perform one-shot sequential scans asynchronously, making block caches pure overhead.

A separate resource-usage modeling attributed **342 MiB** (nominal steady) to **863 MiB** (worst case) to RocksDB alone, pushing node memory to **2,465 MiB** in the worse case (120% of the 2 GiB budget).

## Decision

Configure RocksDB explicitly per workload using fixed, internal defaults (not user-facing CLI flags, to avoid misconfigurations that weaken worst-case guarantees). Do **not** share a unified block cache across the ledger and chain databases, as their access shapes differ fundamentally.

### Parameter matrix

| Parameter | Live `ledger.db` | Read-only ledger snapshots / inspection | Live `chain.db` | Read-only `chain.db` |
| --- | --- | --- | --- | --- |
| `write_buffer_size` | `16 MiB` | n/a (read-only) | `16 MiB` | n/a (read-only) |
| `max_write_buffer_number` | `2` (current RocksDB's default) | n/a (read-only) | `2` (current RocksDB's default) | n/a (read-only) |
| Block cache | Dedicated `16 MiB` LRU | Disabled (`disable_cache`) | Dedicated `32 MiB` LRU | Disabled (`disable_cache`) |
| `cache_index_and_filter_blocks` | `false` (TableCache, bounded by `max_open_files`) | n/a | `false` (TableCache, bounded by `max_open_files`) | n/a |
| `max_open_files` | `256` | `64` | `256` | `64` |
| Prefix scan readahead | `256 KiB` | `256 KiB` | n/a | n/a |
| Default `fill_cache` | `false` (selective opt-in) | `false` | `true` (`false` on scans) | `false` |

### Rationale per parameter

#### Write buffers (`write_buffer_size = 16 MiB`, `max_write_buffer_number = 2`)

Bounds worst-case memtable memory to `32 MiB` per writable DB (`64 MiB` combined vs. `256 MiB` previously) while retaining one immutable buffer of overlap so foreground writes do not stall while an L0 flush is in flight. Smaller memtables flush more often during bulk sync, which trades slightly more L0 compaction for shorter flush pauses, smaller WAL files, and faster crash recovery. Steady-state block production (~1 block / 20 s) is far below the stall threshold.


#### Isolated LRU block caches with `TableCache`-resident index blocks

Data blocks use dedicated, fixed-size LRU caches:
- `chain.db` keeps a `32 MiB` LRU because recent headers and block bodies are queried repeatedly by downstream peers.
- `ledger.db` uses a smaller `16 MiB` LRU reserved strictly for high-reuse or economically bounded data (below).

SST index blocks are deliberately kept **outside** the LRU block cache (`cache_index_and_filter_blocks = false`), residing instead in RocksDB's `TableCache` (bounded by `max_open_files = 256`, costing ~13 MiB on mainnet `ledger.db` and ~10–20 MiB on `chain.db`). Routing monolithic binary-search SST index blocks through the block cache causes two severe regressions in RocksDB:
1. **`fill_cache(false)` also prevents caching index blocks**: in RocksDB's `BlockBasedTable::MaybeReadBlockAndLoadToCache`, cache insertion on a miss is gated on `ReadOptions::fill_cache` for all block types including `BlockType::kIndex`. With `CachePolicy::Bypass` on `ledger.db`, every L1+ point lookup misses and re-reads/decompresses the entire monolithic SST index block (~400–600 KiB), causing 20×–65× lookup latency regressions and ~100× read amplification.
2. **LRU shard capacity is smaller than a 64 MiB SST index block**: RocksDB's default LRU cache sharding (`min_shard_size = 512 KiB`) partitions a 16 MiB cache into 32 × 512 KiB shards and a 32 MiB cache into 64 × 512 KiB shards. A full 64 MiB SST's uncompressed monolithic index block (~540–600 KiB) exceeds 512 KiB and is evicted immediately upon handle release even on `fill_cache(true)` reads, affecting both `ledger.db` and `chain.db` (~15× slower lookups).

Keeping `cache_index_and_filter_blocks = false` eliminates both failure modes while `max_open_files = 256` bounds open SST readers and index memory.

#### Cacheless read-only snapshots (`disable_cache`)

Historical snapshots and read-only inspection handles disable the block cache entirely and pair `fill_cache(false)` with `256 KiB` sequential readahead on prefix iterators (`stake_distribution`, `rewards`).


#### Bounded file handles (`max_open_files = 256` live, `64` read-only)

Caps RocksDB's `TableCache` readers to prevent `EMFILE` failures and keep open SST metadata bounded. Values are conservative initial defaults and can be revisited (e.g. `256` vs. `512`) as mainnet SST counts evolve.


#### Selective `fill_cache` and `CachePolicy` on `ReadStore::utxo`

- On `ledger.db`, `fill_cache` defaults to `false` for all point reads and prefix scans so single-use spent UTxOs, accounts, pools, DReps, and epoch scans never churn the cache.
  - `fill_cache(true)` is enabled only for:
    - **Reference UTxOs**: reference scripts are repeatedly reused across smart contract executions, and forcing cache misses requires an attacker to create additional on-chain reference UTxOs. The store exposes `ReadStore::utxo(&self, input, cache_policy: CachePolicy)` (`Bypass` / `Fill`), leaving the decision to the ledger preparation layer (`DefaultPreparationContext` keeps `utxo` and `reference_inputs` disjoint and resolves non-spent reference inputs with `CachePolicy::Fill`) rather than leaking UTxO role semantics into the store trait.
    - **Governance proposals** (cardinality bounded by large deposits) and **constitutional committee members** (tiny cardinality).
    - **Ledger singletons** (`@tip`, `pots`, `@protocol-parameters`, `@constitutional-committee`, `@constitution`, `@proposals-roots`, `@governance-activity`), passed via `&ReadOptions` into `get_or_bail` / `get`.
- On `chain.db`, `fill_cache(false)` is applied to diagnostic, migration, and fork-switch scans so bulk walks do not evict hot tip headers and recent blocks.

#### Bloom filters (deferred)

Bloom filters are intentionally not enabled in this change because they trade additional memory for nominal point-lookup speed without reducing worst-case memory. They may be evaluated and benchmarked separately later.

## Consequences

### Memory usage (resource-usage report)

Projected worst-case node memory drops by **494 MiB (−20%)**, bringing the worst-case profile from **120% (over budget)** down to **96% (within the 2 GiB target)**:

| Scenario                  | Pre RocksDB | Post RocksDB | Pre total        | Post total      | Delta               |
| ---                       | ---:        | ---:         | ---:             | ---:            | ---:                |
| Nominal steady            | 342 MiB     | 82 MiB       | 652 MiB (32%)    | 392 MiB (19%)   | **−260 MiB (−40%)** |
| Nominal epoch peak        | 763 MiB     | 337 MiB      | 1,346 MiB (66%)  | 920 MiB (45%)   | **−426 MiB (−32%)** |
| Worst case (2 GiB budget) | 863 MiB     | 369 MiB      | 2,465 MiB (120%) | 1,971 MiB (96%) | **−494 MiB (−20%)** |

### Sync performance (Mainnet 3-epoch benchmark)

Two identical `--release` Mainnet syncs from epoch `650` through `epoch_transition.apply` for epoch `653` (~66k blocks, 3 full epoch transitions, single fixed peer `45.32.153.230:3000`, Apple Silicon macOS) confirmed no performance regression and a net improvement in both throughput and live RSS:

| Metric                                       | Pre                 | Post                | Delta                                   |
| ---                                          | ---:                | ---:                | ---:                                    |
| Exact 3-epoch sync (`apply 650 → apply 653`) | 323.2 s             | 301.5 s             | **−6.7%** (`203.7 → 219.5 blk/s`)       |
| Peak RSS (mean RSS)                          | 1,528 MiB (950 MiB) | 1,114 MiB (758 MiB) | **−27.1%** (flat ceiling across epochs) |
| Peak open FDs (ledger / chain)               | 126 (99 / 13)       | 106 (80 / 17)       | **−15.9%** (well below 256 / 64 caps)   |
| `epoch_transition.apply`                     | 3.14 s              | 3.03 s              | **−3.7%**                               |
| ↳ `ledger.overlay.pay_rewards`               | 1.71 s              | 1.68 s              | **−1.8%**                               |
| `epoch_transition.compute`                   | 28.1 ms             | 60.6 ms             | +32.5 ms (once per 5-day epoch)         |
| ↳ `new_pools_updates`                        | 1.64 ms             | 1.42 ms             | −13.4%                                  |
| ↳ `ratify_proposals`                         | 32.3 µs             | 31.5 µs             | −2.5%                                   |
| `stake_distribution.compute`                 | 9.26 s              | 9.13 s              | **−1.4%**                               |
| `rewards.compute`                            | 15.03 s             | 14.93 s             | **−0.7%**                               |

The +32.5 ms increase in outer `epoch_transition.compute` comes from ~2,900 uncached point lookups against `accounts` in `iter_unreachable_accounts` (~11 µs/lookup, once per epoch); pool reaping, governance ratification, rewards payout, and read-only snapshot scans are unchanged or faster.

### Trade-offs and follow-ups

- `pay_rewards` still buffers ~223 MiB in a single `OptimisticTransaction` `WriteBatchWithIndex`; streaming/chunking rewards payout remains a separate high-impact optimization.
- `max_open_files = 256` leaves generous headroom today (peak 80 ledger FDs across live + snapshot during the 3-epoch sync), though very deep mainnet DBs should be monitored for SST handle churn.

## References

- [Ledger RocksDB configuration](../crates/amaru-stores/src/rocksdb/mod.rs)
- [Chain RocksDB configuration](../crates/amaru-stores/src/rocksdb/consensus/util.rs)
- [`CachePolicy` and `ReadStore::utxo`](../crates/amaru-ledger/src/store.rs)
- [Preparation context input hydration](../crates/amaru-ledger/src/context/default/preparation.rs)
