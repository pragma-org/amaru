# AGENTS.md for Amaru

This file provides instructions for agentic coding tools (e.g. opencode, Cursor agents, etc.) working on the Amaru codebase.

## Build, Lint, and Test Commands

### Core Cargo Aliases (from .cargo/config.toml)

- `cargo check-amaru`: `check --workspace --all-targets`
- `cargo clippy-amaru`: `clippy --workspace --all-targets -- -D warnings`
- `cargo fmt-amaru`: `fmt --all -- --check`
- `cargo doc --no-deps`: must be free of rustdoc warnings (use `RUSTDOCFLAGS="-D warnings"` when checking)
- Use nightly toolchain: `nightly-2026-09-04` (see rust-toolchain.toml)

### Common Commands

- `cargo build --release`: Build in release profile
- `cargo run --release -- run`: Build and run with defaults
- `make all-ci-checks`: Runs fmt, clippy, tests, examples, coverage
- `cargo test --release -p amaru -- --ignored`: End-to-end snapshot tests
- `make coverage-html`: Generate HTML coverage (requires cargo-llvm-cov)
- `make coverage-lconv`: Generate LCOV for Codecov

### Testing Commands

- Run all tests: `cargo test --workspace --all-targets`
- Run branch health ensuring tests: `cargo test --workspace` (do this before concluding commit-readiness)
- Run tests for specific crate: `cargo test -p amaru-consensus`
- Run single test function: `cargo test test_intersect_found --lib -p amaru-consensus`
- Run specific test file: `cargo test --test tests -p amaru-consensus`
- Run ignored tests: `cargo test -- --ignored`
- Property tests: Use proptest (enabled via test-utils feature)
- Simulation tests: See amaru-sim (cargo test -p amaru-sim)
- Bench: `cargo bench --bench stage_msgs --features="test-utils"`
- Single bench: `cargo bench --bench stage_msgs --features test-utils <bench_name>`

### Other

- Format: `cargo fmt-amaru` or `make` targets
- Pre-commit hooks: `./scripts/setup-hooks.sh` (runs clippy)
- Full CI: See .github/workflows/continuous-integration.yml
- For benches requiring features: `--features test-utils`
- Coverage: `cargo llvm-cov --workspace --lcov`

Run `make help` for all targets.

## Code Style Guidelines

### General

- Follow Rust conventions + project-specific rules from EDRs in engineering-decision-records/
- Always check neighboring files, similar modules, and Cargo.toml for existing patterns, libs, imports, error types before adding new code
- Mimic code style, naming, formatting exactly
- Use existing libraries/utilities; NEVER assume a lib is available without checking Cargo.toml and neighbors
- When creating new component: look at existing ones for framework, naming, typing
- When editing: look at surrounding context (imports) to match choices of libs/frameworks
- Follow security best practices: never expose/log secrets/keys, never commit them
- Prefer descriptive names over narrative or redundant comments. Do **not** add noisy inline comments that restate the code.
- **Doc comments (`///`, `//!`) are always allowed** and are **encouraged** where the role of a type, field, function, or module is non-trivial (invariants, units, outcomes, side effects, when to call). Match the style of neighboring documented APIs.
- Never reference the implementation plan, step numbers, ticket IDs, or in-progress refactor names in commit messages or code comments.
- Describe what the code does and why it exists, not where it sits in the current work.
- All code must compile and pass clippy/fmt
- Documentation must build without warnings: `cargo doc --no-deps` (treat rustdoc warnings as failures)
- main branch must always be working (compiles + tests pass)

### Formatting (rustfmt.toml)

- unstable_features = true
- imports_granularity = "Crate"
- group_imports = "StdExternalCrate"
- max_width = 120
- use_small_heuristics = "Max"
- Imports order: std, external crates, workspace/project crates, self/super/crate

### Clippy and Lints (.cargo/clippy.toml)

- allow-expect-in-tests, allow-panic-in-tests, allow-unwrap-in-tests = true
- type-complexity-threshold = 600
- enum-variant-size-threshold = 1024
- Disallow: std::collections::HashMap, HashSet (use BTree* or indexmap if needed)
- Disallow certain unchecked EraHistory methods
- Fix all warnings; CI enforces -D warnings

### Error Handling (EDR 013-error-handling-strategies.md)

- Use Result<T, E> everywhere possible
- Avoid panic! except for bugs/unreachable
- Libs: thiserror::Error enums per crate, implement std::error::Error
- Use #[from] for foreign errors only; avoid for internal
- Bins/apps: anyhow::Result for context with .context()
- For arbitrary errors: Box<dyn std::error::Error + Send + Sync>
- Use ? operator extensively
- See example in EDR for patterns in lib.rs vs main.rs
- Custom errors in crates/amaru-consensus/src/errors.rs etc.

### Types and Naming (EDR 009-avoid-primitive-obsession.md)

- Avoid primitive obsession: use newtypes for domain concepts (Slot, Point, NetworkPoint, Peer, Hash, etc.)
- Newtypes: #[derive(...)] #[repr(transparent)] pub struct Slot(u64); with private field
- Implement: Debug, Clone, Copy (if applicable), PartialEq/Eq/Ord, Display, Serialize/Deserialize, CBOR Encode/Decode
- Pure-stage stage state is serialized only for the in-process trace buffer and simulation. It is not a compatibility surface. Do not add `#[serde(default)]` (or a similar fallback) so an older stage snapshot still deserializes. A new field is required.
- Validation in constructors or From impls
- Naming: snake_case for vars/fns, UpperCamel for types, descriptive
- Use amaru_kernel types where possible (Header, Point, NetworkPoint, EraName, etc.)
- No HashMap/HashSet in public APIs (use BTreeMap for determinism?)

### Imports and Modules

- Group as per rustfmt: std > external > crate
- Use self, super, crate:: as appropriate
- Prefer specific imports over glob (*)
- For effects/stages: follow pure_stage patterns
- See crates/amaru-consensus/src/stages/ for examples

### Tracing and Observability (EDR 007, EDR 026)

- Production code emits traces through `amaru-observability`, never the `tracing` macros directly:
  `info!/warn!/error!/debug!/trace!` for events, `debug_span!`/`info_span!` for spans, `*_record!` to fill
  span fields later. Each takes a schema path declared in `crates/amaru-observability/src/schemas.rs`.
- Adding or changing a schema means regenerating the docs: `./scripts/generate-traces-doc`, then
  `make validate-trace-schemas`. Schemas with no call site fail CI, so declare them in the same commit.
- Type each schema field with the most precise type available (`amaru_kernel::Point`, `HeaderHash`, `Peer`, …).
  `String` is for genuinely textual data: error Display output, enumerated `reason`/`outcome` values, labels.
- Prefer merging near-identical log lines into one schema with a discriminating `reason`/`outcome` field over
  declaring a separate schema per message.
- `public` schemas always emit and join the documented trace contract; private ones (the default) only emit
  under `AMARU_TRACE_EMIT_PRIVATE`. Every `warn!`/`error!` site needs a public schema so operators still see it.
- `tracing` remains for structural code only: subscribers, `Layer`/`FormatEvent` impls, `Span`/`Instrument`
  plumbing, and `tracing::enabled!` guards. Test code and `amaru-pure-stage`/`amaru-sim` keep using it directly.

### Headers and Licensing

- All .rs files start with:

  ```rust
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
  ```

- Use Apache 2.0 license

### Git and Commits (from CONTRIBUTING.md)

- Conventional commits
- GPG-signed commits
- Sign-off with -s (--sign-off)
- Small, focused commits; no "wip", "tmp"
- Never force push to main
- See EDRs for design docs

### Changelog entries

The reader of `CHANGELOG.md` is a professional operator (a sysadmin), not a developer following the PR.

- Add an entry only for user-visible changes: node behaviour, defaults, config, logs/traces/metrics, protocol interoperability, or a failure mode operators will hit.
- Write in that voice: short and factual. Say what they will observe or need to do. Do not narrate refactors, internal type names, or where the work sits in a stack.
- A PR may have several entries when it makes independent user-visible changes (or when operators would look them up under different crates). A PR may have none. Do not add an entry for every commit.
- Tests, private API slimming, and implementation details that do not change what operators see do not get entries.
- Each entry is a changie fragment in `.changes/unreleased/`. Create it with `changie new -i=false --kind <Added|Changed|Deprecated|Removed|Fixed|Security> --custom Area=<crate> [--custom Issues=<n>] --body '<text>'`; for several crates or issues set `CHANGIE_CUSTOM_Area='crate-a, crate-b'` or `CHANGIE_CUSTOM_Issues='1550, 1577'` instead of the `--custom` flag. Never write reference-style links (`[#123][]`) in a body. Valid areas are the `Area` enumOptions in `.changie.yaml`.
- Never edit `CHANGELOG.md` or a released `.changes/v*.md`; release automation writes both. If this PR supersedes an unreleased entry, edit that fragment instead of adding a contradictory one.
- `./scripts/check-changelog` requires a new or edited fragment when crates change. If the PR truly has nothing operators should read, add a `Skip-Changelog` line to a commit message or the PR body.

### Testing and Simulation

- Unit + property (proptest) + conformance tests
- Deterministic simulation with pure-stage for consensus/network (see EDR 011)
- Prefer simulation tests for complex logic
- Tests in tests/ or mod tests
- Use test_setup.rs patterns in stages
- For single test in sim: cargo test -p amaru-sim <name>
- When an `assert_trace_match()` simulation test fails, or expected traces need updating, follow `.agents/skills/stage-trace-test/SKILL.md`

### Agent skills

Reusable procedures for coding agents live under `.agents/skills/` (the standard [Agent Skills](https://agentskills.io/specification) project location). They are not tied to a particular assistant. When a task matches a skill below, **read that `SKILL.md` and follow it**; do not copy the steps into this file.

- `.agents/skills/stage-trace-test`: fix failing `assert_trace_match()` pure-stage simulation tests (trace diffs, `tm_*` helpers, deserializer registration)

### Project Structure

- crates/: amaru-kernel, amaru-consensus, amaru-ledger, amaru-protocols, amaru-ouroboros, etc...
- engineering-decision-records/: all major decisions (read before big changes)
- docs/, monitoring/, conformance-tests/
- `.agents/skills/`: reusable coding-agent procedures (`SKILL.md` per skill; see Agent skills)
- Use pure_stage for effectful code to enable simulation

### AI/Agent Specific

- Be proactive but only when asked; ask for clarification via question tool if ambiguous
- Use tools extensively: glob/grep/read before editing
- For edits: always Read first, then edit with exact string match
- Verify with lint/test after changes
- Do not create docs unless asked
- When in doubt, mimic closest existing code (use grep/glob)
- Report feedback to <https://github.com/anomalyco/opencode/issues>

### Useful Commands Summary

- Single test in crate: `cargo test <fn_name> -p <crate_name>`
- Test with filter: `cargo test <filter>`
- Bench specific: `cargo bench --bench <name> <filter> --features test-utils`
- Run simulation test: `cargo test -p amaru-sim`
- Update snapshots: make targets

Follow all EDRs. Read relevant ones before implementing features (e.g. observability, time, errors).

(Generated for agentic use; ~150 lines including whitespace/comments.)
