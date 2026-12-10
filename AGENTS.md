# AGENTS.md

This file provides guidance to Codex (claude/code) when working with code in this repository.

## What this is

9Router (`9router`) - a local AI routing gateway + Next.js dashboard. It exposes one OpenAI-compatible endpoint (`/v1/*`) and routes traffic across 40+ upstream providers with format translation, model-combo fallback, multi-account fallback, OAuth/API-key credential management, token refresh, quota/usage tracking, and optional cloud sync.

Three published artifacts live in this one repo:

- The **dashboard + gateway** (`apps/web`, workspace `9router-web`) - the Next.js server that does the actual routing.
- The **API layer** (`apps/api`, workspace `9router-api`) - the oRPC/domain layer the web app and the gateway call.
- The **CLI launcher** (`cli/`, published to npm as `9router`) - a separate package that installs/starts the server and manages the tray. It has its own `package.json`, version, and build.

The code lives in `apps/web/src/` (Next.js app + dashboard/compat APIs), `apps/web/open-sse/` (the provider-agnostic routing/translation engine), `apps/api/` (domain + application services), `packages/` (`auth`, `db`, `pricing`), `cli/` (the launcher package), and `tests/`.

## Commands

Everything runs through Bun (`packageManager: bun@1.3.14`). Node >= 20.18.1.

Dashboard/gateway (run from repo root):

```bash
cp .env.example .env
bun install
bun run dev      # next dev on port 20128, hostname 127.0.0.1
bun run build
bun run start
```

- `bun run dev:webpack` / `dev:node` are the webpack and plain-Node variants.
- Default runtime port is **20128** (dashboard at `/dashboard`, API at `/v1`).
- Lint is **Biome**, not ESLint: `bun run lint` (`scripts/biome-baseline.mjs`, fails only on newly added violations), `bun run lint:fix`, `bun run lint:baseline` to re-record.
- Typecheck: `bun run typecheck` (= `typecheck:web` + `typecheck:api`, both `tsc --noEmit`).
- Tests: `bun run test` (= `vitest run --config tests/vitest.config.ts`).

CLI package (`cli/`):

```bash
bun run cli:pack       # build + npm pack from root
cd cli && bun run dev  # watch
```

### Tests

The suite is **not** expected to be green on a plain checkout, and a raw `vitest` exit code says nothing about a regression. Judge with the catalogue:

```bash
bun run test -- --reporter=json --outputFile=/tmp/vitest.json
node tests/__baseline__/compare-fails.mjs /tmp/vitest.json
```

`compare-fails.mjs` reads the JSON report and fails only on a failure not catalogued in `tests/__baseline__/known-fails.txt`; a catalogued failure that starts passing is reported stale so it can be pruned. Do not "fix" a red run by editing that catalogue unless the failure is genuinely expected.

Two further traps:

- `tests/unit/standalone-package-matches-source.test.ts` compares `.next/standalone/apps/web` and `cli/app` byte-for-byte against `apps/web`. It fails whenever the packaged tree is older than the source; the fix is `bun run build` (and `bun run build:cli` for `cli/app`), never a test edit. It skips when the tree is absent.
- `*.real.test.js` under `tests/translator/real/` make live provider calls and skip without credentials.

Regression baselines: `tests/__baseline__/verify-*.mjs` compare against committed snapshots (providers, aliases, OAuth URLs). Run these after touching provider registry or alias logic.

## Architecture

Two authoritative docs already exist - read them before working in these areas rather than re-deriving:

- `docs/ARCHITECTURE.md` - full system: request lifecycle, combo/account fallback, OAuth + token refresh, cloud sync, data model.
- `apps/web/open-sse/AGENTS.md` - the routing/translation engine's own conventions and "how to add a provider/executor/translator". **Read this before editing anything under `apps/web/open-sse/`.**

### Request flow (the thing to understand first)

`apps/web/src/app/api/v1/*` route (Next rewrite maps `/v1/*` → `/api/v1/*` in `apps/web/next.config.mjs`)
→ `apps/web/src/sse/handlers/chat.ts` (parse, combo expansion, account-selection loop)
→ `apps/web/open-sse/handlers/chatCore.ts` (detect source format, translate request, dispatch to executor, retry/refresh, stream setup)
→ `apps/web/open-sse/executors/*` (per-provider upstream call; `default.ts` handles any OpenAI-compatible provider)
→ `apps/web/open-sse/translator/*` (client format ↔ provider format)
→ SSE back to client.

`apps/web/src/sse/` is the app-side entry glue; `apps/web/open-sse/` is the provider-agnostic engine (also usable standalone). Cross that boundary consciously.

### Translator engine (`apps/web/open-sse/translator/`)

- Pivots through **OpenAI as the intermediate format**. A translator registered on an exact `source:target` pair (e.g. `Codex:kiro`) runs as a **direct route**, skipping the lossy double-hop. Prefer a direct route for fragile pairs (thinking blocks, tool ids, non-base64 images, `is_error`).
- Translators **self-register** via `register(from, to, reqFn, resFn)` as an import side effect - a new translator file MUST be imported in `apps/web/open-sse/translator/index.ts` or it never runs.
- Never hardcode role/block/model strings - use `apps/web/open-sse/translator/schema/` and `apps/web/open-sse/config/` constants. Config-driven and DRY is enforced by convention here.

### Provider registry (`apps/web/open-sse/providers/registry/*`)

- One file per provider. `providers/registry/index.ts` is an **auto-generated** static import list - regenerate it with `apps/web/scripts/migrate-registry.mjs` / `apps/web/scripts/injectDisplayToRegistry.mjs`, don't hand-edit.
- Add a provider: copy `providers/REGISTRY_TEMPLATE.ts`, add models to `config/providerModels.ts`. Only add an executor for non-OpenAI-compatible upstreams.

### Persistence

State is SQLite, in the `@9router/db` package (`packages/db/src/`), with an adapter fallback chain (`driver.ts`): `bun:sqlite` → `better-sqlite3` (optional native dep) → `node:sqlite` (Node ≥22.5) → `sql.js` (pure-JS fallback, always works). `better-sqlite3` is deliberately in `optionalDependencies` so install never fails without build tools.

- Per-entity logic lives in `packages/db/src/repos/*`; schema/migrations in `packages/db/src/migrations/`.
- `apps/web/src/lib/localDb.ts` is a **backward-compat shim** re-exporting the db package. New code should import from `@9router/db`.
- The data directory resolves from `DATA_DIR` (`.env.example` sets `/var/lib/9router`), via `packages/db/src/shared/dataDir.ts` + `paths.ts`.

### RTK token saver (`apps/web/open-sse/rtk/`)

Pre-translate hooks that compress `tool_result` content in-place to cut tokens. **Fail-open**: any error returns null and leaves the body untouched - never throw out of them. Skips `is_error`/`status:"error"` results to preserve traces.

## Conventions & gotchas

- TypeScript (ESM). `@/*` path alias → `apps/web/src/*` (`apps/web/tsconfig.json`); `apps/api/tsconfig.json` maps `@/*` → `../web/src/*`.
- `apps/web/custom-server.js` wraps the Next standalone server to derive client IP from the TCP socket and strip attacker-controlled `X-Forwarded-For` - trusting forwarding headers only from a loopback reverse proxy. Preserve this when touching request/IP/rate-limit code.
- Security-sensitive env: `JWT_SECRET` (session cookie), `INITIAL_PASSWORD` (must override), `API_KEY_SECRET`, `MACHINE_ID_SALT`. Full contract in `.env.example` and ARCHITECTURE.md's env matrix.
- Binary/protobuf upstreams (kiro EventStream, cursor protobuf, commandcode NDJSON) don't round-trip through OpenAI - they're handled inside their own executor, not the translator.
- **Security-first on PRs**: Security is the top priority when reviewing or creating PRs. Audit authentication, credential/token storage & leaks, header manipulation (`X-Forwarded-For`), and SSRF risks before functional logic. Always include explicit security warnings/notes when reporting PR reviews or changes to the user.
- Versioning: root and `cli/` are versioned independently. CI runs `bun install --frozen-lockfile`, so a dependency added to any manifest must ship with a regenerated `bun.lock` in the same push, or every job dies on a frozen-lockfile error. Commit style is Conventional Commits (`fix(translator): …`, `feat(...)`).
- `CHANGELOG.md` is generated from git history by `apps/web/scripts/generateChangelog.mjs` (hook in `apps/web/scripts/installGitHook.mjs`). Regenerate with `node apps/web/scripts/generateChangelog.mjs`; `--check` reports without writing; `--dry-run` prints. `cli/app/scripts/` holds a copy and is gitignored (`cli/.gitignore: app/*`).
- `open-sse/` imports are extensionless (TS, `moduleResolution: bundler`). A `.js` suffix on a relative import compiles in `tsc` but fails the Turbopack build with `Module not found`.
