# AGENTS.md for `amaru-protocols`

Crate-local contract for work inside `crates/amaru-protocols`. Read the root `AGENTS.md` first.

## Purpose and Boundaries

`amaru-protocols` implements the Ouroboros node-to-node mini-protocols (handshake, chain-sync, block-fetch, tx-submission, keep-alive, peer-sharing) and multiplexer on top of `amaru-pure-stage` and typestate session projections.

Read EDR 021 (own mini-protocols) and EDR 036 (session-types typestate projection) before changing protocol state machines or mux wiring.

## Interoperability and Resource Invariants

- **Haskell `cardano-node` wire compatibility**: Preserve exact CBOR encodings, era/version tags, protocol IDs, agency transitions, and protocol timeouts against the Ouroboros network specification. Any wire-level change must be verified against a real `cardano-node` peer or conformance vectors.
- **Strict ingress and buffer bounds**: Untrusted peers control wire traffic. Keep per-protocol ingress caps (`BLOCK_FETCH_INGRESS`, `CHAIN_SYNC_INGRESS`, `TX_SUBMISSION_INGRESS`), pipelining depths, and mux mailbox sizes (`MUX_MAILBOX_SIZE`) explicitly bounded. Avoid retaining high-water-mark `BytesMut` capacities or cloning full multi-block batches unnecessarily.
- **Clean stage lifecycle**: Terminate completed one-shot stages (e.g., post-handshake) and clean up connection resources on peer disconnect or demotion rather than leaking idle tasks or re-armed timers.
- **Pure-stage determinism**: No `HashMap`/`HashSet`, no direct wall-clock calls, and no `#[serde(default)]` on stage state.

## Verification Reflexes

- Run protocol and simulation suites:
  - `cargo test -p amaru-protocols`
  - `cargo test -p amaru-sim`
- When `assert_trace_match()` simulation traces fail, follow `.agents/skills/stage-trace-test/SKILL.md`.
- Note: `[profile.*.package.amaru-protocols]` enables `-Znext-solver=coherence` in `Cargo.toml`; verify full workspace compilation (`cargo check-amaru`) when changing public protocol traits or message types.
