---

name: Backend query optimization
task: Reduce backend database work on request and usage paths
phase: complete
progress: 8/8
context_sufficient: true
interview_invoked: false
principal_stated_goal: null
---

## Ideal State

### L3 · One sentence

9Router resolves request overrides and reads per-key usage with measurably less database work as traffic history grows.

### L2 · Summary

Backend requests spend database work on the records they need.

- Studio model resolution skips an unused legacy lookup.
- Per-key usage queries seek directly into the requested key and time window.
- A chat request's repeated reads of the alias, studio, custom-model and combo rows are served from a memo that every writer invalidates.
- Benchmarks expose the improvement on repeatable synthetic data.
- Regression checks preserve existing routing and usage results.

### L1 · Full articulation

This task records a focused optimization pass over the existing backend. A Studio model override skips the legacy per-model lookup when the Studio record already wins, and a composite usage-history index accelerates existing queries by API key and timestamp through the shared additive schema synchronizer. The KV scopes and the combos table that every chat request reads several times are memoised for the request path, with every writer invalidating its scope so a dashboard edit is visible on the next read. Existing API responses and access rules remain the reference for acceptance.

## Problem

Studio model resolution reads both a Studio record and a legacy model override, even though the legacy record cannot affect the result when the Studio record exists. Usage history has timestamp and provider indexes but lacks an index beginning with apiKey, so a selective per-key query can still inspect unrelated traffic. Separately, one chat request resolves the same studio name four times and reads the whole alias and custom-model scopes on every request — measured at 3.0 synchronous SQLite statements per warm request, all on the event loop.

## Vision

Spend less time on local routing and usage lookups, supported by query plans, equivalence checks, and a synthetic benchmark rather than claims about upstream model latency.

## Out of Scope

Provider network latency, deployment, production data changes, frontend changes, and unrelated backend subsystems are outside this pass.

## Constraints

Use the existing SQLite adapter and additive schema conventions. Preserve parameter binding, API-key isolation, override precedence, and live configuration reads. Keep dependency manifests unchanged.

## Criteria

- [x] ISC-1: Usage queries constrained by API key within a time range select the composite index (falsifier: the SQLite quota-sum query plan does not select the index).
- [x] ISC-2: Anti: Indexed usage reads produce equivalent scoped results after repeated schema sync (falsifier: equivalence or replay tests fail).
- [x] ISC-3: Studio override resolution excludes legacy reads (falsifier: the Studio use-case test observes a legacy read).
- [x] ISC-4: Anti: Missing Studio records fall back to legacy override behavior (falsifier: the fallback regression test fails).
- [x] ISC-5: A reproducible synthetic benchmark reports timings for verified equivalent SQL results (falsifier: the benchmark fails its equivalence assertion).
- [x] ISC-6: A warm chat request reads no KV scope or combos row from SQLite (falsifier: the benchmark counts a SELECT per warm request).
- [x] ISC-7: Every writer of a memoised scope makes its change visible on the very next read (falsifier: an alias, studio, custom-model or combo write is not observed immediately).
- [x] ISC-8: Anti: A memo never serves rows from a different adapter, and a restore drops every memo (falsifier: a fresh adapter reads the previous database's rows, or an import leaves a stale scope).

## Test Strategy

| isc   | type | check                        | threshold | tool                                                                                           | anchors_to |
| ----- | ---- | ---------------------------- | --------- | ---------------------------------------------------------------------------------------------- | ---------- |
| ISC-1 | bash | SQLite plan                  | exit 0    | bun run test -- tests/unit/usage-key-index.test.ts                                             | derived    |
| ISC-2 | bash | scoped result equivalence    | exit 0    | bun run test -- tests/unit/usage-key-index.test.ts tests/unit/usage-key-and-connection.test.ts | derived    |
| ISC-3 | bash | Studio lookup and result     | exit 0    | bun run test -- tests/unit/model-override-lookup.test.ts                                       | derived    |
| ISC-4 | bash | legacy override fallback     | exit 0    | bun run test -- tests/unit/model-override-lookup.test.ts                                       | derived    |
| ISC-5 | bash | synthetic benchmark          | exit 0    | bun scripts/bench-backend-usage.ts                                                             | derived    |
| ISC-6 | bash | warm-request statement count | exit 0    | bun scripts/bench-request-path.ts                                                              | derived    |
| ISC-7 | bash | write visibility             | exit 0    | bun run test -- tests/unit/scope-cache.test.ts                                                 | derived    |
| ISC-8 | bash | adapter isolation + restore  | exit 0    | bun run test -- tests/unit/scope-cache.test.ts                                                 | derived    |

## Decisions

- 2026-12-10: Interpret the user's short request, "optimisasikan be", as a behavior-preserving backend performance pass. This is an existing project with unchanged product direction; the acceptance reference is current routing/usage behavior.
- 2026-12-10: Use an additive index through TABLES, with SCHEMA_VERSION incremented for the existing safety backup. No destructive migration is required.
- 2026-12-10: Replaced custom-node lookup optimization with lazy legacy model-override reads after checking that provider nodes are already cached. The single-query change would mainly affect cold cache paths; skipping the unused override is a clearer steady-state win.
- 2026-12-10: Keep this ISA scoped to the current optimization task; it does not claim to catalogue the full pre-existing product.
- 2026-12-10: Memoise at the repo layer, not in the handlers. The handlers call the same repos from four places (auth gate, combo walk, model resolution, override stage), so a handler-level cache would have to be threaded through every caller and would miss the ones added later. The memo remembers the adapter it was filled from so a test or reset that swaps `global._dbAdapter` cannot read the previous database, and the 5s TTL bounds writes that bypass the repos (a restore, a legacy import, raw SQL) — those paths also clear the memo explicitly.

## Status

Implementation and verification complete.

## Verification

- ISC-1/2: `bun run test -- tests/unit/usage-key-index.test.ts tests/unit/db-migration-chain.test.ts tests/unit/usage-key-and-connection.test.ts` — 20 tests passed; production query plans, restart upgrade, row retention, idempotent sync, and scoped equivalence covered.
- ISC-3/4: `bun run test -- tests/unit/model-override-lookup.test.ts` — Studio precedence and legacy fallback tests passed; legacy lookup is skipped when unused.
- ISC-5: `bun scripts/bench-backend-usage.ts` — 100,000 synthetic rows / 100 keys; results equivalent; quota p50 1208.22µs → 15.49µs; 100 windows 122.84ms → 2.01ms; writes 2.54µs → 3.22µs per row.
- Full suite: `bun run test -- --reporter=json --outputFile=/tmp/9router-backend-vitest-final.json` — 9,226 passed, 1 pending, 0 failed; known-fails comparison clean.
- ISC-6: `bun scripts/bench-request-path.ts` — 200 synthetic requests over 40 studios / 60 aliases / 20 combos; statements per request 3.015 → 0; p50 0.110ms → 0.004ms.
- ISC-7/8: `bun run test -- tests/unit/scope-cache.test.ts` — 10 tests passed: one read across repeated lookups, per-caller copies, immediate visibility of every alias/studio/custom-model/combo write, a swapped adapter reading nothing from the old database, and a restore dropping every memo.
- Build/typecheck/lint: `bun run build`, `bun run typecheck`, `bun run lint`; all passed. Independent review: pass, no actionable findings.
