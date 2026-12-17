---
name: edr-and-docs
description: >-
  Audit and maintain Amaru's documentation contract: decide when to write or amend an EDR,
  verify rustdoc and public API docs, regenerate and validate observability trace schemas,
  and create operator-facing changelog fragments. Use before finalizing any significant PR,
  or when performing an Inspector / documentation audit.
---

# EDRs, Documentation, Trace Schemas, and Changelog Audit

Keep long-term architectural knowledge, public API docs, trace contracts, and operator release notes accurate and in sync with the code.

## 1. Engineering Decision Records (EDRs)

Check `engineering-decision-records/` for existing records touched by the change.

- **Write a new EDR** (using `.github/templates/edr.md` and the next sequential number) when introducing a significant architecture choice, cross-crate boundary, storage/cache policy, protocol behavior, or non-obvious trade-off that future maintainers would otherwise misinterpret or accidentally undo.
- **Amend an existing EDR** when changing a previously recorded policy or invariant (for example, updating EDR 041 when RocksDB cache/index policy changes).
- Keep EDRs focused on **Context**, **Decision**, **Consequences** (both positive and negative, with empirical data when applicable), and **Discussion points**. Never reference temporary implementation plans or in-progress step numbers.

## 2. Public API & Rustdoc Check

- Audit every newly added or changed `pub` type, trait, field, and function:
  - Are invariants, units, failure modes, and side effects documented clearly with `///` / `//!`?
  - Are names and signatures idiomatic and expressive without leaking internal details?
- Verify zero rustdoc warnings:
  ```bash
  RUSTDOCFLAGS="-D warnings" cargo doc --no-deps
  ```

## 3. Observability Trace Schemas (EDR 007, EDR 026)

If any `amaru-observability` schema in `crates/amaru-observability/src/schemas.rs` was added, modified, or removed:

1. Confirm every `warn!`/`error!` site uses a `public` schema and fields use precise domain types rather than untyped `String`s.
2. Regenerate and validate trace docs in the same commit:
   ```bash
   ./scripts/generate-traces-doc
   make validate-trace-schemas
   ```

## 4. Operator Changelog (`changie`)

Write strictly for a **professional node operator (sysadmin)** — short, factual, describing what they observe or need to do (never internal refactors or type names):

- Create a fragment when any user-visible behavior changes (CLI, defaults, config, logs/traces/metrics, protocol interop, public APIs, DB format, performance, operator-visible failure modes):
  ```bash
  changie new -i=false --kind <Added|Changed|Deprecated|Removed|Fixed|Security> \
    --custom Area=<crate> [--custom Issues=<n>] \
    --body '<Short, operator-facing description.>'
  ```
  For multiple areas or issues, pass `CHANGIE_CUSTOM_Area='crate-a, crate-b'` or `CHANGIE_CUSTOM_Issues='1550, 1577'`. Never use reference-style links (`[#123][]`).
- Never edit `CHANGELOG.md` or released `.changes/v*.md`.
- Validate with:
  ```bash
  python3 scripts/check-changelog
  ```
  If the PR has genuinely nothing operator-visible, include `Skip-Changelog` in a commit message or PR description.

## 5. Harness & Reflex Maintenance

If the change established a new crate invariant, failure mode, or recurring verification practice, update the relevant crate-local `AGENTS.md` (or `.agents/skills/`) in the same PR so future sessions inherit the reflex automatically.
