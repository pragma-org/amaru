# AGENTS.md for `amaru-ledger`

Crate-local contract for work inside `crates/amaru-ledger`. Read the root `AGENTS.md` first.

## Purpose and Boundaries

`amaru-ledger` implements Cardano block and transaction validation (phase-1 ledger rules and phase-2 Plutus execution plumbing), volatile/stable state management, epoch transitions, stake distribution, and reward calculations.

- Keep storage access behind the `Store` / `ReadStore` traits rather than coupling to RocksDB details.
- Decouple downstream consumers (such as consensus `PoolSummaries`) via notification callbacks/channels rather than having ledger `State` own downstream summaries.
- Read EDR 010 (validation context), EDR 012 (consensus/ledger interaction), EDR 029 (stake summaries & rewards), and EDR 034 (constitutional committee) before altering those areas.

## State, Overlay, and Snapshot Invariants

- **VolatileDB layering**: `VolatileDB` separates `draining` (closing epoch), `overlay` (in-flight epoch transition deltas), and `current` (opening epoch). Fragments within each series always belong to a single epoch.
- **Snapshot computations live outside the overlay**: Computed `StakeDistribution` and `RewardsSummary` have a lifecycle independent of volatile rollbacks — they only start after finality (`LatestSnapshot` `BackgroundTask`) and are never rolled back with volatile fragments. Do not re-couple them into `StateOverlay`.
- **Epoch transition flushing**:
  - Flush as soon as `draining` empties (giving headroom before the next stable write), or force-flush at `epoch_length - stability_window` (`7k/f`).
  - Defer forced flushes during `switch_to_fork` until the fork's final block is validated so we never end up in a partial-switch state.
  - Never push a fragment from epoch `E + 1` to the stable store while an epoch transition for `E` is still pending.
- **Fatal store errors**: Stable store mutations happen only after block validation. Fatal store errors should propagate/crash for clean restart recovery rather than attempting partial rollbacks.

## Memory Discipline (2 GiB Budget)

- Keep mainnet scale in mind (~1.4M accounts, ~1.3M rewarded accounts, ~3,000 pools, ~1,500 DReps, `k = 2160` volatile blocks).
- Avoid retaining unused fields across an entire epoch (e.g. `RewardsSummary::accounts`) or duplicating full-table buffers during `pay_rewards`.
- Benchmark volatile memory changes with `benches/state/volatile_db`.

## Ledger Rule Fixtures and Conformance

- Prefer expressing new ledger-rule tests as portable JSON fixtures under `tests/data/transaction/scenarios/<id>-<pass|fail>-<name>.json` (schema and conventions in `tests/data/transaction/README.md`) rather than Rust-only unit tests.
- `<id>` is a permanent, globally unique 5-digit identifier checked by `build.rs`. Never renumber existing fixtures, and always verify no ID collision after rebasing onto `main`.
- New transaction-rule scenarios should be kept implementation-agnostic and ported to the node-diversity conformance repository so other Cardano nodes benefit from them.

## Verification Reflexes

- Focused unit/conformance checks:
  - `cargo test -p amaru-ledger`
  - `make conformance-ledger-rules`
- **Significant ledger-state, rollback, snapshot, or epoch-transition changes**: Always run long-running Preview and Preprod syncs with extra snapshots followed by epoch-by-epoch comparison against Haskell-node fixtures (especially covering low-density Preview epochs). Follow `.agents/skills/ledger-verification/SKILL.md`.
