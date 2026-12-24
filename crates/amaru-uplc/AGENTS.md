# AGENTS.md for `amaru-uplc`

Crate-local contract for work inside `crates/amaru-uplc`. Read the root `AGENTS.md` first.

## Purpose and Boundaries

`amaru-uplc` implements the Untyped Plutus Core (UPLC) parser, flat codec, CEK virtual machine, builtins, costing models, and bump-arena memory management (`Arena` / `ArenaPool`).

Read EDR 020 (bump arenas), EDR 038 (CEK runtime performance), and EDR 039 (integer backends) before structural changes.

## Performance and Adversarial Safety Invariants

Performance and DoS resistance are first-class requirements — untrusted on-chain scripts can target worst-case CPU, memory, and stack behavior.

- **Never allocate unboundedly before budget exhaustion**: Any CPU work or Rust heap allocation reachable from a script must be charged against the execution budget *before* or *incrementally with* allocation. Never pre-reserve vectors or materialize full structures from untrusted counts/sizes before evaluating or costing elements (e.g., `Constr` fields, lazy `PlutusData` views, `PlutusData` equality/sizing/serialization).
- **Arena and hot-value discipline**:
  - `Arena::reset()` drops chunks grown beyond `retained_capacity` back to `initial_capacity`. Do not reintroduce persistent high-water-mark retention.
  - Keep hot machine types compact (`Constant`, `Value`, `Term`, frames); reuse static singletons (unit, booleans, common `Type`s) instead of allocating per step; prefer `into_*_slice` over redundant arena copies.
- **Make invalid representations unrepresentable**:
  - Keep `ProtoList` representation variants internal and enforce uniformity at boundaries (with `debug_assert!` guards where runtime checks would hurt hot paths).
  - Type Data-costing functions explicitly so a cost-model shape change becomes a compile error rather than a silent fallback.
- **Iterative over unbounded recursion**: Avoid stack-overflow vectors on deeply nested `PlutusData` or terms.
- **Integer backends**: `dashu` (default) and `malachite` are mutually exclusive features. When touching integer operations, verify both `--no-default-features --features malachite` and default `dashu`.

## Testing and Benchmarking Reflexes

Follow `.agents/skills/uplc-perf-and-conformance/SKILL.md` for full procedures:

- **Prefer portable fixtures over Rust-only stress code**:
  - Functional semantics and early-exit budget behavior → `tests/conformance/` (a single Plutus V3 / PV11 group is enough when behavior is version-independent).
  - Cost and performance regressions / pathological workloads → flat fixtures in `benches/turbo/` (synthetic cases under `000/`). Avoid maintaining bespoke Rust stress benchmarks when `turbo` covers the scenario.
- **Oracle testing**: Pair iterative, lazy, or incremental algorithms (`PlutusData` equality, budgeted costing, lazy deconstruction) with naive reference oracles + `proptest` and explicit divergence cases.
- **Readable tests**: Put test functions above helper boilerplate and use `test_case` with shared arena builders for repetitive codec/costing matrices.
- **Always measure before/after**: Run `make conformance-uplc` and `make conformance-uplc-turbo`, compare aggregate performance *and* worst-case CPU/MEM outliers, and cross-check pathological programs against the Haskell `uplc` CLI when available.

## Useful Commands

- `cargo test -p amaru-uplc`
- `cargo test -p amaru-uplc --no-default-features --features malachite`
- `make conformance-uplc`
- `make conformance-uplc-turbo`
- `cargo bench -p amaru-uplc --bench simple` / `--bench use_cases`
