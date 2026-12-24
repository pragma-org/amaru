---
name: uplc-perf-and-conformance
description: >-
  Verify UPLC virtual machine changes with functional conformance tests, turbo benchmark
  before/after outlier comparisons, integer backend checks, and Haskell `uplc` CLI oracle
  cross-checks. Use when modifying `crates/amaru-uplc`, adding UPLC edge-case or pathological
  fixtures, or evaluating UPLC CPU, memory, and heap regressions.
---

# UPLC Performance and Conformance Verification

Verify correctness, adversarial safety, and performance regressions whenever changing `crates/amaru-uplc`.

## 1. Choose the Right Test Format

Prefer portable, language-agnostic UPLC fixtures over Rust-only tests so other Cardano implementations can reuse them:

| What you are verifying | Where to put it |
| --- | --- |
| Semantic behavior, error conditions, or budget early-exit | `crates/amaru-uplc/tests/conformance/` (under the relevant builtin; a single Plutus V3 / PV11 group suffices for version-independent behavior) |
| CPU/MEM cost regressions or pathological stress workloads | Flat fixtures under `crates/amaru-uplc/benches/turbo/000/` (matches existing `turbo` format) |
| Equivalence between an optimized/iterative algorithm and a naive reference | Rust oracle + `proptest` in `crates/amaru-uplc/tests/` (include at least one boundary/divergence case) |

Avoid creating standalone Rust stress benchmarks when a flat `turbo` scenario expresses the same workload.

## 2. Run Functional Conformance and Backend Checks

```bash
# Functional conformance suite + unit tests (default dashu backend)
cargo test -p amaru-uplc
make conformance-uplc > /tmp/uplc-conformance.json

# When touching integer operations, also verify the malachite backend
cargo test -p amaru-uplc --no-default-features --features malachite
```

## 3. Measure Before/After Performance on `turbo`

Capture a JSON report on both the base commit (e.g., via a temporary worktree or before applying changes) and your branch:

```bash
UPLC_TURBO_REPORT=/tmp/turbo-branch.json cargo bench --locked -p amaru-uplc --bench turbo
```

When comparing `/tmp/turbo-base.json` vs `/tmp/turbo-branch.json`, always report:

1. **Overall throughput / aggregate runtime** across the corpus.
2. **Worst-case outliers** (both CPU time and memory / budget ratios, especially the synthetic `000/` pathological fixtures).
3. **Any regressions** — investigate individual outlier regressions rather than relying on averages alone.

For targeted micro-benchmarks, also run:

```bash
cargo bench -p amaru-uplc --bench simple
cargo bench -p amaru-uplc --bench use_cases
```

## 4. Cross-Check Against the Haskell `uplc` Oracle

When `uplc` (Haskell reference CLI) is available on `PATH`, verify pathological or subtle semantic fixtures against it so Amaru matches reference behavior and budget exhaustion:

```bash
uplc evaluate -i <program.uplc> --if textual --print-mode Classic --budget-mode restricting --cpu-budget <cpu> --memory-budget <mem>
```

For flat fixtures (`*.flat`), pass `--if flat` and compare both result/error status and consumed CPU/memory units.
