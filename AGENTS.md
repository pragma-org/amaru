# AGENTS.md for Amaru

Project-wide instructions for coding agents working on Amaru. Follow this file first, then any crate-local `AGENTS.md` in the directory you are editing, and load matching runbooks from `.agents/skills/`.

## Build, Lint, and Test Commands

Toolchain, formatting, and lints are defined in `rust-toolchain.toml`, `rustfmt.toml`, `.cargo/clippy.toml`, `.cargo/config.toml`, and `Cargo.toml` — treat those files as the source of truth.

- Check / lint / format:
  - `cargo check-amaru` — workspace check across all targets
  - `cargo clippy-amaru` — workspace clippy (`-D warnings`)
  - `cargo fmt-amaru` — formatting check
  - `cargo deny-amaru` — license and source check
  - `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps` — rustdoc must be warning-free
- Tests & CI:
  - `cargo test --workspace` — branch health check before declaring work commit-ready
  - `cargo test -p <crate> <filter>` — focused crate/test run
  - `cargo test -p amaru-sim` — deterministic simulation suite
  - `make all-ci-checks` / `make help` — full local CI suite and targets (see `.github/workflows/` for CI jobs)
- Note on profiles: `[profile.dev]` sets `opt-level = 2` and `debug = false` (`debug-assertions` stay enabled in `dev`/`test` and disabled in `release`). Use `--profile dev-debug` when you need unoptimized builds with debug symbols.

## Core Engineering Reflexes

- **Read existing context first**: Check neighboring modules, `Cargo.toml`, and relevant EDRs in `engineering-decision-records/` before introducing new patterns or dependencies. Never assume a crate is available without checking `Cargo.toml`.
- **Keep scope tight and subsystems decoupled**: Prefer observer/channel boundaries over coupling unrelated state ownership. Avoid speculative abstractions and revert tangential refactors instead of compounding PR complexity.
- **Make invalid states unrepresentable at boundaries**: Use domain newtypes (`Slot`, `Point`, `Peer`, `Hash`, … — see EDR 009), private variants with smart constructors, and explicit typed structs rather than runtime fallbacks that hide model drift.
- **Determinism and adversarial resource bounds**:
  - Target minimum node RAM is **2 GiB**. For every change touching network, storage, ledger, or VM paths, ask what an untrusted peer or script can force us to allocate or keep open before limits/budgets fire.
  - Never use `std::collections::HashMap` or `HashSet` (enforced by clippy); use `BTreeMap`/`BTreeSet` (or `indexmap` where insertion order is required) for determinism.
  - Pure-stage state is serialized only for in-process traces and simulation, not as a compatibility surface. Never add `#[serde(default)]` (or similar fallbacks) to stage state; new fields are required.
- **Error handling (EDR 013)**: Use `thiserror::Error` enums in library crates (`#[from]` only for foreign errors, never internal ones) and `anyhow::Result` with `.context()` in binaries. Avoid `unwrap`, `expect`, `panic!`, and `println!` in production code (enforced by workspace lints).
- **Portable, language-agnostic tests first**: When behavior can be expressed as a standalone fixture (UPLC conformance program, UPLC `turbo` benchmark, or ledger transaction scenario), add it to the portable corpus so it can be shared with the node-diversity conformance repository and cross-checked against Haskell implementations. Reserve Rust-only tests for internal invariants, oracles, and properties that do not fit portable fixtures.
- **Oracles and readable tests**: Pair iterative, lazy, or incremental replacements of naive algorithms with a naive reference oracle and `proptest` (including explicit boundary/divergence cases). Keep test functions above boilerplate helpers, and factor repetitive setup/assert loops with `test_case`.
- **Evidence-backed performance work**: Benchmark on realistic workloads, report both aggregate throughput/memory and worst-case outliers, and compare against Haskell reference tools (`uplc`, `cardano-node`) where relevant.

## Comments, Documentation, and Licensing

- Prefer descriptive names over noisy inline comments that restate the code.
- **Doc comments (`///`, `//!`) are encouraged** wherever a type, field, function, or module has non-trivial invariants, units, outcomes, or side effects. Match neighboring API docs.
- Never reference implementation plans, step numbers, ticket IDs, or in-progress refactor names in code comments or commit messages — describe what the code does and why it exists.
- All `.rs` files must start with the Apache 2.0 header (`Copyright 2026 PRAGMA` for new files; match `.github/license-Apache-2.0.template.rs`).

## Tracing and Observability (EDR 007, EDR 026)

- Production code emits traces through `amaru-observability`, never `tracing` macros directly: `info!/warn!/error!/debug!/trace!` for events, `debug_span!`/`info_span!` for spans, `*_record!` to fill span fields later. Each takes a schema path declared in `crates/amaru-observability/src/schemas.rs`.
- Adding or changing a schema requires regenerating and validating docs in the same commit: `./scripts/generate-traces-doc` and `make validate-trace-schemas` (unused schemas fail CI).
- Type each schema field with the most precise domain type available (`Point`, `HeaderHash`, `Peer`, …). Reserve `String` for genuinely textual data (error Display output, enumerated `reason`/`outcome` values, labels).
- Prefer merging near-identical log lines into one schema with a discriminating `reason`/`outcome` field over declaring separate schemas.
- `public` schemas always emit and join the documented trace contract; private ones (default) only emit under `AMARU_TRACE_EMIT_PRIVATE`. Every `warn!`/`error!` site must use a `public` schema.
- `tracing` remains for structural plumbing only (subscribers, `Layer`/`FormatEvent` impls, `Span`/`Instrument`, `tracing::enabled!` guards), plus test code and `amaru-pure-stage`/`amaru-sim`.

## Git, Commits, and Changelog

- Follow `CONTRIBUTING.md`: Conventional Commits, GPG-signed, signed-off (`-s`), small focused commits, no `wip`/`tmp`, never force-push to `main`.
- **Changelog entries**: The reader of `CHANGELOG.md` is a professional node operator, not a developer following the PR.
  - Add an entry only for user-visible changes: node behavior, defaults, config, logs/traces/metrics, protocol interoperability, public APIs, or operator-visible failure modes.
  - Write short, factual prose describing what operators observe or need to do; do not narrate refactors or internal type names.
  - Create fragments in `.changes/unreleased/` with `changie new -i=false --kind <Added|Changed|Deprecated|Removed|Fixed|Security> --custom Area=<crate> [--custom Issues=<n>] --body '<text>'` (use `CHANGIE_CUSTOM_Area='crate-a, crate-b'` or `CHANGIE_CUSTOM_Issues='1550, 1577'` for multiple values; never use reference-style links `[#123][]`; valid areas are in `.changie.yaml`).
  - Never edit `CHANGELOG.md` or released `.changes/v*.md`. If a PR supersedes an unreleased fragment, edit that fragment.
  - `./scripts/check-changelog` requires a fragment when crates change; if nothing is operator-visible, add a `Skip-Changelog` line to a commit message or PR body.

## Crate-Local Contracts

Read the crate-local `AGENTS.md` before making substantive changes in these crates:

- `crates/amaru-ledger/AGENTS.md` — ledger state, overlay/snapshot lifecycle, transaction rule fixtures
- `crates/amaru-uplc/AGENTS.md` — CEK performance, adversarial budget safety, arena lifecycle, conformance/turbo
- `crates/amaru-stores/AGENTS.md` — RocksDB tuning policy (EDR 041), cache policy, DB migrations (EDR 017)
- `crates/amaru-consensus/AGENTS.md` — pure-stage determinism, bounded peer tracking, simulation tests
- `crates/amaru-protocols/AGENTS.md` — mini-protocols, wire interoperability, bounded ingress/mux buffers
- `crates/amaru-tui/AGENTS.md` — embedded observability UI boundaries, reducer/rendering rules

## Agent Skills

Reusable procedures live under `.agents/skills/` (vendor-agnostic [Agent Skills](https://agentskills.io/specification)). When a task matches a skill below, **read its `SKILL.md` and follow it**:

- `.agents/skills/stage-trace-test` — fix failing `assert_trace_match()` pure-stage simulation tests
- `.agents/skills/uplc-perf-and-conformance` — run UPLC conformance/turbo benchmarks, outlier diffs, and Haskell `uplc` oracle checks
- `.agents/skills/ledger-verification` — run Preview/Preprod epoch-snapshot sync verification and author/port ledger rule conformance scenarios
- `.agents/skills/edr-and-docs` — write or amend EDRs, audit public docs/rustdoc, validate trace schemas, and create operator changelogs
