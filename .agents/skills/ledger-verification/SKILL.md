---
name: ledger-verification
description: >-
  Verify significant ledger-state, rollback, snapshot, or epoch-transition changes with
  long-running Preview and Preprod syncs and epoch-by-epoch snapshot comparisons, and author
  or port portable ledger transaction-rule conformance fixtures. Use when changing
  `crates/amaru-ledger` state/snapshot logic or adding ledger validation rule tests.
---

# Ledger Sync Verification and Conformance Fixtures

Follow this runbook for (A) verifying significant ledger-state changes on live testnets and (B) authoring portable transaction-rule scenarios.

## A. Long-Running Testnet Sync & Epoch-by-Epoch Snapshot Comparison

Whenever you make significant changes to ledger state, `VolatileDB`, `StateOverlay`, `LatestSnapshot`, rollback handling, reward payouts, or epoch transitions, verify on **both Preprod and Preview** across multiple epochs using `./scripts/run-until-then-test`.

`run-until-then-test` syncs Amaru through a target epoch and compares every generated stable ledger snapshot (`target_epoch - 2`) against Haskell-node stake-distribution fixtures.

### 1. Run multi-epoch syncs with extra snapshots

```bash
# Preprod (bootstraps fresh DBs if needed, syncs extra epochs, compares every snapshot)
AMARU_NETWORK=preprod BUILD_PROFILE=release ./scripts/run-until-then-test --bootstrap <bootstrap_epoch> <target_epoch>

# Preview (include low-density epochs, e.g. Preview Nov 2025, to stress sparse chains and flush timing)
AMARU_NETWORK=preview BUILD_PROFILE=release ./scripts/run-until-then-test --bootstrap <bootstrap_epoch> <target_epoch>
```

Check `.github/workflows/template-ledger-epoch-snapshots.yml` for the current CI baseline epoch ranges (`START_EPOCH` / `TARGET_EPOCH`), and extend the window with extra epochs when testing multi-epoch transitions, rollbacks, or low-density behavior.

### 2. Inspect results

- Confirm every compared epoch snapshot matches the Haskell-node reference fixture without divergence.
- Watch for restarts across epoch boundaries, forced-flush timing (`7k/f`), and peak RSS staying comfortably within Amaru's 2 GiB target.

## B. Portable Transaction-Rule Conformance Scenarios

When adding or fixing phase-1 or phase-2 transaction validation rules:

1. **Author a portable JSON fixture** under `crates/amaru-ledger/tests/data/transaction/scenarios/<id>-<pass|fail>-<kebab-name>.json` following `crates/amaru-ledger/tests/data/transaction/README.md` and `schema.json`.
   - Reuse shared documents in `common/protocol-parameters/`, `common/era-history/`, and `common/test-credentials/`.
   - Pick the next unused 5-digit `<id>` (never renumber existing fixtures).
2. **Verify locally and after every rebase**:
   ```bash
   cargo test -p amaru-ledger --lib rules::transaction::tests::conformance
   make conformance-ledger-rules > /tmp/ledger-conformance.json
   ```
   `crates/amaru-ledger/build.rs` rejects duplicate scenario IDs — always re-check after rebasing onto `main` so concurrent PRs do not collide on `<id>`.
3. **Port to the node-diversity conformance repository**:
   - Keep scenarios implementation-agnostic (no Amaru-specific assumptions in `title`, `initial_state`, or `expected`).
   - Record any newly added scenarios in your PR summary / Inspector report as candidates to port upstream to the node-diversity conformance repository so other Cardano nodes share the coverage.
