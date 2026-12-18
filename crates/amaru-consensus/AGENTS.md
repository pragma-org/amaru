# AGENTS.md for `amaru-consensus`

Crate-local contract for work inside `crates/amaru-consensus`. Read the root `AGENTS.md` first.

## Purpose and Boundaries

`amaru-consensus` implements Ouroboros Praos consensus stages: chain selection, header and block validation, peer tracking, block-fetch/chain-sync coordination, and peer performance scoring.

Read EDR 011 (deterministic simulation testing), EDR 012 (consensus/ledger interaction), EDR 024 (peer handling), EDR 030 (consensus performance), and EDR 031 (peer source mix) before changing stage topologies or policies.

## Pure-Stage and Determinism Invariants

- **Deterministic by construction**: All effectful I/O, timers, randomness, and external queries go through `amaru-pure-stage` effects so every stage runs deterministically under `amaru-sim`. Never call `SystemTime::now()`, spawn detached tasks, or use `HashMap`/`HashSet` inside stages.
- **Stage state serialization**: Stage state is serialized only for in-process traces and simulation, not as a persisted compatibility surface. Never add `#[serde(default)]` or backward-compatibility fallbacks on stage state; new fields must be required.
- **Bounded memory under adversarial peers**: Keep peer-tracking and header-provenance maps explicitly capped (`PEER_RECORD_CAP`, `SHARED_PEERS_CAP`, `block_source_max_tip_distance`, deferred-header limits). Watch out for `Vec`s that grow and never shrink or maps that are never pruned on peer disconnect / tip advancement.
- **Decoupled ledger interface**: Interact with the ledger strictly through `amaru-ouroboros-traits` and effects — do not reach into `amaru-ledger` internals.

## Testing and Trace Reflexes

- Prefer deterministic simulation tests (`cargo test -p amaru-consensus`, `cargo test -p amaru-sim`) over ad-hoc async tests.
- Follow existing `test_setup.rs` / `tests.rs` conventions per stage.
- When an `assert_trace_match()` test fails or expected traces need updating, follow `.agents/skills/stage-trace-test/SKILL.md` (prefer targeted property matchers `tm_state_match` / `tm_send_match` over brittle exact snapshots).

## Useful Commands

- `cargo test -p amaru-consensus`
- `cargo test -p amaru-consensus --test tests stages::<stage>::tests`
- `cargo test -p amaru-sim`
- `cargo bench --bench stage_msgs --features test-utils`
