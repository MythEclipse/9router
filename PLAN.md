# 9router — Migration Plan to Laravel Rust (Single Crate, Non-Monorepo)

Status: planned — no implementation started
Reference implementations: `TeleUploader`, `GitFerrum`, `GMW`, `scraper`, `pr-agent-server`, `hub` (all single-crate Laravel Rust apps)

## 1. Objective

Migrate `9router` from its current Bun workspace monorepo

- `apps/web` — Next.js 16 gateway + dashboard (`9router-web`)
- `apps/api` — Hono + oRPC + Drizzle API/domain layer (`9router-api`)
- `packages/auth`, `packages/db`, `packages/pricing` — shared workspace packages
- `cli/` — separate npm launcher package (`9router`)
- root `tests/` — Vitest suite (870 test files)

to **one Laravel Rust application crate at the repository root**, following the same
conventions as TeleUploader, GitFerrum, GMW and the other migrated repos:

- one `Cargo.toml` at the repository root, `[package] name = "9router"`,
  `[lib] name = "app"`, one binary `9router`;
- `laravel-rust` `0.4.x` owns the application lifecycle, routing, handlers, validation,
  middleware, sessions/auth, database, migrations, queue, config, logging/tracing,
  console commands and test harness;
- the `apps/` monorepo, `packages/`, Bun workspaces, Moon task runner and the separate
  Next.js / Hono processes disappear;
- the gateway (`/v1/*`, `/v1beta/*`) and the dashboard (`/dashboard`, `/api/*`) are served
  by the same Rust process from the same binary;
- the dashboard becomes an Inertia + React frontend (`resources/js`, built by Vite with the
  starter-kit conventions) ported from the existing React UI, not a second web application;
- the CLI launcher, tray, MITM helper and every operational subcommand live in the same
  crate and the same binary as framework console commands / CLI subcommands;
- existing external contracts are preserved exactly: every `/v1/*` and `/v1beta/*` path and
  SSE wire format, every dashboard `/api/*` path, the dashboard session cookie/JWT contract,
  the SQLite database file (`$DATA_DIR/db/data.sqlite`) with both existing schema layers and
  their data, the legacy JSON import path, env var names, provider registry/translator
  behavior, OAuth flows, usage/cost accounting, cloud sync, CLI flags and filesystem writes
  to CLI-tool config files, and the deploy layout (`/opt/9router`, systemd units, ports).

### Success criteria

1. Repository root is a single Rust package with `src/main.rs` + `src/app.rs`,
   `laravel-rust` `0.4.x` (exact version pinned in Phase 0), Rust `1.99+`, edition `2024`,
   and no `[workspace]`, `apps/`, `packages/`, `bun.lock`, `bunfig.toml`, `pnpm-workspace`,
   `.moon/`, Next.js config or TypeScript backend packages.
2. The scaffold originates from the official starter (`laravel new example-app --rust`)
   and is copied into the repository **complete** — every starter file, skill and default is
   kept, not a hand-picked subset. This includes:
   - `AGENTS.md`, `CLAUDE.md`, `.cargo/config.toml`, `.env.example`, `.gitattributes`,
     `.gitignore`, `LICENSE.md`, `README.md`, `rustfmt.toml`, `build.rs`, `Cargo.toml`,
     `Cargo.lock`, `tsconfig.json`, `vite.config.ts`, `package.json`, `package-lock.json`;
   - `.agents/skills/` with all eight skills and their scripts:
     `writing-laravel-rust-apps` (incl. `scripts/docs-path.mjs`), `database-and-models`,
     `validation-and-input`, `auth-and-authorization`, `queues-and-workflows`,
     `testing-laravel-rust-apps`, `inertia-frontend`, `upgrading-laravel-rust`;
   - `.github/workflows/ci.yml` starter pipeline (adapted to 9router gates, not replaced by
     a blank file);
   - starter migrations (`0001_01_01_000000_create_users_table.rs`,
     `0001_01_01_000001_create_sessions_table.rs`,
     `0001_01_01_000002_create_cache_table.rs`,
     `0001_01_01_000003_create_jobs_table.rs`), `database/schema/.gitkeep`,
     `database/seeders/mod.rs`;
   - starter source: `src/lib.rs`, `src/main.rs`, `src/app.rs`, `src/testing.rs`,
     `src/config/{mod,cors,database,services}.rs`, `src/console/{inspire,mod}.rs`,
     `src/events/mod.rs`, `src/listeners/mod.rs`, `src/http/{mod,handlers,middleware}`,
     `src/models/{mod,user.rs}`, `src/routes/{mod,web,api,channels}.rs`;
   - starter frontend/views/assets: `resources/css/app.css`, `resources/js/app.tsx`,
     `resources/js/pages`, `resources/js/welcome`, `resources/views/app.html`,
     `public/favicon.ico`, `storage/app/.gitignore`, `storage/logs/.gitignore`;
   - starter tests: `tests/api.rs`, `tests/welcome.rs`.

   Starter defaults may be adapted to 9router (package name, database feature, routes,
   pages) but not removed wholesale; any starter file that is replaced or deleted must be
   recorded with a reason in the migration ledger.
3. Every current HTTP route remains reachable with the same method, path, status code,
   headers and response body shape — all 223 route files, including:
   - `/v1/chat/completions`, `/v1/messages`, `/v1/messages/count_tokens`,
     `/v1/responses`, `/v1/responses/compact`, `/v1/models` (+ `info`, `[...model]`),
     `/v1/embeddings`, `/v1/audio/*`, `/v1/images/generations`, `/v1/search`,
     `/v1/web/fetch`, `/v1/videos/*`, `/v1/batches*`, `/v1/files*`, `/v1/streams/[id]`,
     `/v1/code/sessions/[id]/worker/[worker]`, `/v1/systemone`, `/v1/api/chat`, `/v1`;
   - `/v1beta/models`, `/v1beta/models/[...path]`;
   - all `/api/*` dashboard/management endpoints (auth, settings, providers, provider-nodes,
     oauth, keys, combos, models, pricing, usage, requests, error-logs, audit-log, metrics,
     notifications, sync/cloud, cli-tools, headroom, pxpipe, tunnel, proxy-pools, plugins,
     mcp, memory, translator, media-providers, dashboard-jobs, queue, theme, locale, tags,
     version, shutdown, health, init, changelog, token-saver).
4. Gateway parity: the provider engine in `apps/web/open-sse` is ported with the same
   observable behavior — 150 provider registry files, 54 executor modules, 12 request
   translators + 10 response translators, all modalities (chat, image, embedding, TTS, STT,
   search, video, web fetch), direct translator routes, combo expansion, model/account
   fallback, quota exhaustion, token refresh, OAuth/device-code flows, RTK/headroom/pxpipe
   token savers, and usage/cost accounting.
5. Persistence parity: the existing SQLite database is adopted without data loss. Both
   schema layers currently in `$DATA_DIR/db/data.sqlite` are preserved:
   - `packages/db` declarative `TABLES` (schema version 19): `_meta`, `settings`,
     `providerConnections`, `providerNodes`, `proxyPools`, `apiKeys`, `combos`, `kv`,
     `usageHistory`, `usageDaily`, `usagePending`, `securityEvents`, `accessEvents`,
     `requestDetails`, `errorLogs`; plus migrations `001`–`007`;
   - `apps/api` Drizzle tables: `api_keys`, `activity`, `idempotency_keys`, `user`,
     `session`, `account`, `verification`; plus migrations `0001`–`0002`.
     Legacy JSON migration (`db.json`, `usage.json`, `disabledModels.json`,
     `request-details.json`), backups and restore/export/import keep working.
6. Dashboard parity: all 37 Next.js pages and their React components are ported to Inertia +
   React, including login/OIDC/SAML, provider onboarding, usage charts, CLI-tool settings,
   translator console, combos, models, proxy pools, tunnels, MITM, PX pipe, headroom, plugins,
   memory, notifications, logs, error logs, audit, settings, i18n and theme.
7. CLI parity: the single `9router` binary preserves the launcher behavior (`--port`, `--host`,
   `--no-browser`, `--log`, `--tray`, interactive menu, pid/port handling, server spawn) and
   the `connect`, `show`, `xai video` subcommands, tray behavior per platform, and the npm
   artifact still installs and runs as `9router`.
8. Environment and operations parity: same env var names (`JWT_SECRET`, `INITIAL_PASSWORD`,
   `API_KEY_SECRET`, `MACHINE_ID_SALT`, `DATA_DIR`, `PORT`, `BASE_URL`, `CLOUD_URL`,
   `NEXT_PUBLIC_*` compatibility, proxy env vars, etc.), same `DATA_DIR` file layout, same
   systemd unit/deploy layout for orange and imrnes, the container image builds, and the
   health/readiness checks keep passing.
9. CI gates (`cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`,
   `cargo test --locked`, `cargo build --release --locked`, frontend build/check,
   `cargo run -- route:list`), the container build, the release/tray pipelines and the
   artifact-based systemd deploy all pass on the migrated tree.
10. No feature is silently dropped. Any subsystem that cannot be ported as-is must be
    recorded in the Phase 0 audit with evidence and an explicit operator decision before the
    legacy code is deleted.

### Non-goals (do not do as part of this migration)

- Do not introduce PHP Laravel.
- Do not create a new Cargo workspace, `apps/` directory, microservice split or second binary
  crate.
- Do not replace SQLite with PostgreSQL/MySQL or migrate production data to another database
  engine. SQLite is the local-first store and must remain file-compatible.
- Do not replace the starter-kit Inertia/React frontend with another frontend architecture;
  React/TypeScript in `resources/js` is the frontend, the backend is Rust.
- Do not change provider protocols, model names, pricing tables, translation semantics or
  fallback ordering. Port the logic; do not "improve" it mid-migration.
- Do not add new features, authentication requirements or rate limits that are not active
  today.
- Do not remove or stub platform-specific subsystems (MITM, tunnels, relay deploy, PX pipe,
  headroom, MCP bridge, memory, plugins, translator console, CLI tools, tray) just because
  they depend on OS/network features — port them with `cfg` platform gating where needed.
- Do not delete runtime files, scripts, fixtures or fallbacks until the Phase 0 audit proves
  they are unused.

---

## 2. Current State (Baseline)

### 2.1 Repository / build / test / release / deploy

- Root `package.json`: private ESM package, `packageManager: bun@1.3.14`, workspaces
  `apps/*`, `packages/*`, `cli`; scripts run `bun --filter 9router-web …`, `tsc --noEmit`
  for web/api, Biome lint baseline, `vitest run --config tests/vitest.config.ts`, CLI
  pack/publish, version bump, OpenCode harness sync, MITM hosts.
- `apps/web/package.json` (`9router-web`): Next.js 16.5.0, React 19, Tailwind 4, oRPC
  client/server, lucide, recharts, zustand, sharp, node-forge, socks-proxy-agent, undici,
  marked, @node-saml/node-saml, bcryptjs, jose, monaco, xyflow, dnd-kit, optional
  better-sqlite3 / AWS credential providers / wreq-js. Build uses `output: "standalone"`,
  Turbopack root at workspace root, custom `custom-server.js`.
- `apps/api/package.json` (`9router-api`): Hono 4, oRPC 1.x, Drizzle 0.45, zod 4, jose,
  SQLite via `bun:sqlite`; `src/main.ts` serves oRPC HTTP with JWT session cookie
  verification (`auth_token`) and a separate `PORT`.
- `packages/auth`, `packages/db`, `packages/pricing` are workspace packages consumed by both
  apps; `apps/web/src/lib/localDb.ts` is a backward-compat shim.
- `cli/package.json`: published npm package `9router` (bin `cli.js`), dependencies
  `enquirer`, `node-machine-id`, `confbox`; postinstall hooks self-heal SQLite runtime
  (`sql.js` + optional `better-sqlite3`) and tray runtime (`systray2` fork, arm64 overlay);
  `cli/app` is a built copy of the web app.
- Tooling: `biome.json`, `lefthook.yml` (pre-commit Biome + baseline, pre-push typecheck +
  version bump), `.moon/`, `mise.toml`, `flake.nix`, `Dockerfile` (multi-stage Bun/Next),
  `docker-compose.yml`.
- CI (`.github/workflows/ci.yml`): `deploy-orange` (push to master → `/opt/9router/current`,
  systemd user `9router`, port 4014), `deploy-imrnes` (forced-command deploy → `/opt/9router`,
  port 2028), tag `v*` → `release-prepare`/`release-build` (amd64+arm64)/
  `release-publish` (GHCR), workflow_dispatch → tray binaries release and release republish.
  Also `codeql.yml`, `dependabot-auto-merge.yml`, `image.yml`, `tray-binaries.yml`.
- Deploy assets: `deploy/orange/launcher.sh` (execs Bun `custom-server.js`),
  `deploy/imrnes/9router.service`, `deploy/imrnes/deploy.sh`,
  `deploy/imrnes/gh-actions-9router`.
- Code size: ~173,600 lines across `apps/`, `packages/`, `cli/src`; 779 files in
  `apps/web/src`, 649 in `apps/web/open-sse`, 306 in `apps/api/src`, 134 in `packages/`,
  131 in `cli/src`, 898 files in `tests/`.

### 2.2 Runtime stack in `apps/web` (Next.js gateway + dashboard)

- App routes: 37 `page.tsx` pages under `src/app` (dashboard pages: api-key-usage, arena,
  audit, basic-chat, cli-tools (+ `[toolId]`), combos, console-log, endpoint, error-log,
  experiments, logs, media-providers (`[kind]`, `[kind]/[id]`, `combo/[id]`, `web`), mitm,
  model-editor, dashboard home, plugins, profile, providers (+ `[id]`, `new`), proxy-pools,
  pxpipe, quota, skills, token-saver, translator, usage, memory, settings/pricing; plus
  landing, login, callback), 60+ shared components, i18n, theme.
- API routes: 223 route files under `src/app/api` — `/v1/*`, `/v1beta/*` compatibility APIs
  and the management APIs listed in §8.
- Gateway core: `src/sse/handlers/chat.ts` (parse, combo expansion, account-selection loop),
  `src/sse/*` glue, `open-sse/handlers/chatCore.ts` (format detection, translation, executor
  dispatch, retry/refresh, stream setup), `open-sse/executors/*`, `open-sse/translator/*`,
  `open-sse/providers/*`, `open-sse/services/*` (model, provider, combo, account fallback,
  token refresh, quota, connection health, capacity, backpressure, browser pool, OAuth
  credential manager, usage), `open-sse/utils/*` (stream handler, SSE, proxy fetch, cursor
  protobuf/checksum, ollama transform), `open-sse/rtk/*` (token saver, headroom, caveman,
  ponytail, antislop, semantic cache, context pruning, pxpipe).
- Provider engine inventory: 150 registry files, 54 executor modules (including binary/
  special upstreams: kiro EventStream, cursor protobuf/transport, commandcode NDJSON,
  chatgpt/deepseek/gemini/muse web, devin-cli, grok-cli, qoder, trae, windsurf, zed,
  xiaomi-mimo, vertex, bedrock, azure, ollama-local, opencode variants, etc.), 12 request
  translators and 10 response translators, RTK filters.
- Platform/integration subsystems under `src/lib`: MITM (`src/mitm` cert/dns/handlers,
  node-forge), CLI tools config writers/hosts, headroom, pxpipe, tunnel (cloudflared/
  tailscale), proxy pools + relay deploy (Cloudflare/Deno/Vercel/Netlify), plugins, MCP
  bridge/probe, memory (Hindsight opt-in/state), notifications, cloud sync scheduler,
  auto backup, app process manager, OAuth sessions, model catalog, usage DB, request
  details DB, error logs, settings history, route error handling.
- `custom-server.js` wraps the standalone server and derives client IP from the TCP socket,
  stripping attacker-controlled `X-Forwarded-For` (trusting forwarding headers only from a
  loopback reverse proxy). Preserve this behavior in the Rust server.

### 2.3 Runtime stack in `apps/api` (Hono + oRPC + Drizzle)

- Clean-ish layers: `src/domain` (80+ pure domain modules: combos, api keys, pricing,
  provider connections, proxy pools, usage derivations, budget pools, backpressure, model
  catalogue, key ownership/update, notifications, observability, translator, tunnel,
  settings, etc.), `src/application` (use-cases and dependencies, 30+ feature folders),
  `src/infrastructure` (db repositories, batches, files, notifications, requests),
  `src/presentation` (oRPC routers — 32 router files, HTTP app).
- Serves oRPC `/api/*` procedures for the dashboard using a JWT session resolved from the
  `auth_token` cookie (`jose`), shared with `apps/web`.
- Its own Drizzle schema and migrations (`apps/api/migrations/0001-initial.sql`,
  `0002-idempotency.sql`) live in the same `$DATA_DIR/db/data.sqlite` file: `api_keys`,
  `activity`, `idempotency_keys`, `user`, `session`, `account`, `verification`.
- `apps/web/src/lib/useCases.ts` is the single wiring point for the use-case graph used by
  both the Next app and `apps/api/src/main.ts`.

### 2.4 `packages/`

- `@9router/auth`: dashboard session JWT, permissions, key creator, login limiter, trusted
  peer, OIDC, SAML, bcrypt password hashing.
- `@9router/db`: SQLite driver fallback chain (`bun:sqlite` → `better-sqlite3` →
  `node:sqlite` → `sql.js`), declarative schema `TABLES` with `SCHEMA_VERSION = 19`,
  versioned migrations `001`–`007`, legacy JSON migration, per-entity repos (connections,
  combos, api keys, usage, settings, pricing, request details, error logs, proxy pools,
  notifications, auto backup, budget pools, batches, files, memory, model editor, etc.),
  backup/restore/export/import/summary, `DATA_DIR` resolution (`DATA_DIR` else
  `~/.9router`, Windows APPDATA default, fallback on unwritable path).
- `@9router/pricing`: provider pricing tables and cost calculation.

### 2.5 `cli/` (npm launcher)

- `cli.ts` / `cli.js`: parses `--port/-p`, `--host/-H`, `--no-browser/-n`, `--log/-l`,
  `--tray/-t`, `--help`; subcommands `xai video …`, `connect <url>`, `show`; self-heals
  SQLite and tray runtime into `~/.9router/runtime/node_modules`; spawns server, manages pid
  file, port kill, previous instance stop, browser open, tray.
- `cli/src/cli`: `api` client, `commands/connect`, `commands/connectTools` (registry of
  supported CLI tools and their config writers), `commands/show`, `commands/xaiVideo`,
  `launcher/*`, `menus/*` (providers, api keys, settings), `tray/*` (Linux/macOS systray,
  Windows PowerShell NotifyIcon, autostart), `utils/*` (endpoint, display, input,
  modelSelector, etc.).
- Postinstall hooks (`hooks/postinstall*`, `sqliteRuntime*`, `trayRuntime*`), tray arm64
  build script with pinned SHA-256, `tray-binaries` GitHub release.
- `cli/app` is a built copy of the web app (gitignored), shipped in the npm package.

### 2.6 Persistence and data layout

- Data root: `DATA_DIR` (default `~/.9router` on Unix, `%APPDATA%/9router` on Windows).
- SQLite file: `$DATA_DIR/db/data.sqlite`, WAL mode, foreign keys on, busy timeout 5 s.
- Backups: `$DATA_DIR/db/backups`; legacy files `db.json`, `usage.json`,
  `disabledModels.json`, `request-details.json` under `DATA_DIR`.
- `packages/db` schema (15 tables): `_meta`, `settings`, `providerConnections`,
  `providerNodes`, `proxyPools`, `apiKeys`, `combos`, `kv`, `usageHistory`, `usageDaily`,
  `usagePending`, `securityEvents`, `accessEvents`, `requestDetails`, `errorLogs`.
- `apps/api` schema (7 tables): `api_keys`, `activity`, `idempotency_keys`, `user`,
  `session`, `account`, `verification`.
- Migrations: `packages/db` `001`–`007`; `apps/api` `0001`–`0002`. Declarative
  `syncSchemaFromTables` auto-adds missing tables/columns/indexes; safety backup before
  schema version bump.
- Request/usage logs, translator debug dumps, error payload logs when enabled.

### 2.7 HTTP surface (current)

- Compatibility APIs: `/v1/*` and `/v1beta/*` (see §8 for the full list).
- Management APIs under `/api/*`: 30+ groups (auth, settings, providers, provider-nodes,
  oauth, keys, combos, models, pricing, usage, requests, error-logs, audit-log, metrics,
  notifications, sync/cloud, cli-tools, headroom, pxpipe, tunnel, proxy-pools, plugins, mcp,
  memory, translator, media-providers, dashboard-jobs, queue, theme, locale, tags, version,
  shutdown, health, init, changelog, token-saver).
- Next rewrites map `/v1/*` → `/api/v1/*`; `custom-server.js` derives the client IP.

### 2.8 Tests

- 870 test files (824 under `tests/unit`), Vitest config at `tests/vitest.config.ts`;
  baseline known-fails catalogue (`tests/__baseline__/known-fails.txt`,
  `compare-fails.mjs`); provider/alias/OAuth URL snapshots under `tests/__baseline__`;
  translator snapshots (`tests/translator/__snapshots__`); live provider tests
  (`tests/translator/real/*.real.test.js`) skip without credentials; standalone-package
  byte comparison test (`tests/unit/standalone-package-matches-source.test.ts`).

### 2.9 Deploy and operations

- Default port 20128 (`127.0.0.1`), dashboard at `/dashboard`, API at `/v1`.
- orange VPS: `/opt/9router/current`, systemd user `9router`, launcher execs Bun
  `custom-server.js`, port 4014, secrets from Bitwarden (`bws-exec`), data at
  `/var/lib/9router`.
- imrnes VPS: `/opt/9router` releases + symlink, forced command
  `/usr/local/bin/gh-actions-9router`, systemd `9router.service`, port 2028, public host
  `omniroute.imrnes.team`, data at `/var/lib/9router`, Bun installed under `/opt/9router/.bun`.
- Docker image (multi-stage Bun/Next, standalone output), tray binaries release,
  GHCR release images.
- Env contract: `.env.example` + `docs/ARCHITECTURE.md` env matrix.

### 2.10 Dead / audit-before-deleting items

- `apps/web/src/lib/localDb.ts` (backward-compat shim), `.js` duplicates in `cli/src` and
  `cli/hooks` (compiled/emitted artifacts), `cli/app` and `.next*` build output, `.planning/`,
  `graphify-out/`, `gitbook/` (separate docs site with its own Next config),
  `CONVERSION_AUDIT.md`, `MEMORY.md`, `ISA.md`, `OPTIMIZATION_REPORT.md`, `skills/`
  (agent skills), `i18n/` README translations, `images/`, `capture-definition`/`start.sh`/
  `check-exec.sh`/`assemble.sh`, `flake.nix`/`mise.toml`.
- Phase 0 must classify each as: port, keep as docs/tooling, move out, or delete with
  evidence. Do not delete before that audit.

---

## 3. Target State

### 3.1 Package

```toml
[package]
name = "9router"
version = "<current version>"
edition = "2024"
rust-version = "1.99"
publish = false

[lib]
name = "app"

[[bin]]
name = "9router"
path = "src/main.rs"

[dependencies]
laravel-rust = { version = "0.4", features = [
  "inertia", "minijinja", "database-sqlite",
  # "redis", "s3", "opentelemetry" — only if a ported subsystem needs them
] }
# domain deps verified in Phase 0, not assumed:
# tokio, serde, serde_json, thiserror, tracing, chrono/time, uuid/ulid,
# reqwest (stream + proxy/socks), jsonwebtoken or jose equivalent, argon2/bcrypt,
# saml/xml crates, x509/rcgen/rustls, prost (cursor protobuf), image/sharp equivalent,
# comrak/pulldown-cmark (markdown), machine-uid, dialoguer/clap, open, tray-icon,
# chromium/browser automation crate, rusqlite/sqlx only if the framework SQLite layer
# cannot express a required query.
```

Exact crate names/versions/features are Phase 0 gates. Do not invent APIs; verify against
the pinned `laravel-rust` docs and a compile run.

### 3.2 Directory layout (Laravel Rust conventions)

```text
9router/
├── AGENTS.md                 # starter
├── CLAUDE.md                 # starter
├── .agents/skills/           # starter: all 8 skills + docs-path.mjs (kept intact)
├── .cargo/config.toml        # starter
├── .env.example              # starter, extended with 9router env contract
├── .gitattributes            # starter
├── .gitignore                # starter, extended for 9router artifacts
├── .github/workflows/ci.yml  # starter pipeline adapted to 9router
├── LICENSE.md
├── README.md
├── Cargo.toml
├── Cargo.lock
├── build.rs                  # starter
├── rustfmt.toml              # starter
├── package.json              # starter frontend tooling (Vite/Inertia/React/Tailwind)
├── package-lock.json         # starter
├── tsconfig.json             # starter
├── vite.config.ts            # starter
├── public/                   # starter favicon + ported assets
├── resources/
│   ├── css/app.css           # starter
│   ├── js/
│   │   ├── app.tsx           # starter Inertia entry
│   │   ├── welcome/          # starter
│   │   ├── pages/            # starter pages + ported dashboard pages
│   │   ├── components/       # ported dashboard components
│   │   ├── layouts/
│   │   ├── hooks/
│   │   └── lib/
│   └── views/app.html        # starter
├── database/
│   ├── migrations/           # starter users/sessions/cache/jobs + parity migrations
│   ├── schema/.gitkeep       # starter
│   └── seeders/mod.rs        # starter
├── src/
│   ├── lib.rs                # starter
│   ├── main.rs               # starter
│   ├── app.rs                # starter
│   ├── testing.rs            # starter
│   ├── routes/
│   │   ├── mod.rs            # starter
│   │   ├── web.rs            # starter + dashboard/Inertia pages
│   │   ├── api.rs            # starter + /api/* management routes
│   │   ├── channels.rs       # starter
│   │   └── compat.rs         # /v1/* and /v1beta/* routes
│   ├── http/
│   │   ├── mod.rs            # starter
│   │   ├── handlers/         # starter + auth, providers, oauth, keys, combos, usage, ...
│   │   └── middleware/       # starter HandleInertiaRequests + auth/API key/IP/CORS/limits
│   ├── models/
│   │   ├── mod.rs            # starter
│   │   ├── user.rs           # starter
│   │   └── ...               # SQLite row models (explicit table/column mapping)
│   ├── config/
│   │   ├── mod.rs            # starter
│   │   ├── cors.rs           # starter
│   │   ├── database.rs       # starter
│   │   └── services.rs       # starter
│   ├── console/
│   │   ├── mod.rs            # starter
│   │   └── inspire.rs        # starter
│   ├── events/mod.rs         # starter
│   ├── listeners/mod.rs      # starter
│   ├── services/
│   │   ├── gateway/          # ported open-sse + src/sse
│   │   │   ├── handlers/     # chat/image/embedding/tts/stt/search/video/web-fetch cores
│   │   │   ├── translator/   # formats, request, response, schema, concerns
│   │   │   ├── executors/    # 54 provider executors + default
│   │   │   ├── providers/    # registry, capabilities, pricing, models
│   │   │   ├── rtk/          # token saver, headroom, caveman, ponytail, antislop, pxpipe
│   │   │   └── services/     # model, provider, combo, account fallback, token refresh,
│   │   │                     # quota, connection health, capacity, usage, oauth
│   │   ├── domain/           # ported apps/api domain + application logic
│   │   ├── platform/         # mitm, tunnel, proxy pools/relay deploy, cli tools, mcp,
│   │   │                     # memory, notifications, cloud sync, backup, jobs
│   │   └── cli/              # launcher, tray, connect/show/xai video, config writers
├── storage/
│   ├── app/.gitignore        # starter
│   └── logs/.gitignore       # starter
├── tests/
│   ├── api.rs                # starter
│   ├── welcome.rs            # starter
│   └── ...                   # ported/added test suites
├── deploy/
│   ├── orange/
│   └── imrnes/
└── scripts/
```

All starter files listed above are copied from the generated scaffold and kept; the layout
is the starter tree with 9router modules added inside it. Do not recreate a different
structure or drop starter defaults, skills or docs.

### 3.3 Process topology

- One binary, one HTTP listener: dashboard pages, `/api/*`, `/v1/*`, `/v1beta/*`, static
  assets and SSE streams are served by the same `laravel-rust` process.
- `9router` with no subcommand = the server launcher (equivalent to the current CLI default:
  flags, pid handling, port selection, browser open, tray when requested).
- Subcommands (framework console commands or CLI subcommands, final shape decided in
  Phase 0): `serve`, `migrate`, `route:list`, `connect`, `show`, `xai:video`, `tray`,
  `mitm`, `tunnel`, `headroom`, `pxpipe`, plus the existing maintenance commands.
- Background work currently running in-process/schedulers (cloud sync scheduler, background
  token refresh, quota ping, auto backup, notification scan, dashboard jobs) runs in the same
  process via the framework queue/scheduler or supervised tokio tasks. No second service.
- The npm `9router` package ships the compiled binary (per-platform) and keeps the
  `9router` command name and `npx 9router …` usability; no Node runtime required at run time.

### 3.4 Frontend

- Inertia + React in `resources/js`, built by Vite with the starter-kit package manager and
  Tailwind setup. Port the existing React pages/components rather than redesigning.
- Preserve routes (`/dashboard`, `/dashboard/providers`, `/dashboard/usage`, …),
  login/callback pages, i18n, theme, SSE/streaming UI behavior and the existing API shapes
  the pages consume.
- No `next`, `next.config`, standalone output, or server-side React.

### 3.5 Persistence

- `laravel-rust` with the `database-sqlite` feature, pointed at the same file:
  `sqlite://$DATA_DIR/db/data.sqlite?mode=rwc` (Phase 0 verifies option mapping).
- Adopt existing tables without renaming: camelCase table/column names from `packages/db`
  and snake_case names from `apps/api` must be addressed explicitly (model/table mapping or
  raw queries). Preserve existing rows, indexes, WAL mode, busy timeout and foreign keys.
- Migrations mirror `001`–`007` and `0001`–`0002` and are idempotent against an existing
  database (no-op when the table/column already exists, like the GMW baseline pattern).
- Legacy JSON import, backup/restore, export/import, schema version safety backup and
  request-detail pruning keep the same behavior and file locations.
- Do not introduce a second database or migrate to another engine.

---

## 4. Mandatory Architecture Constraints

### 4.1 Laravel Rust is the application framework

Create the project with:

```bash
laravel new example-app --rust
```

9router must be implemented inside the generated Laravel Rust application. Laravel Rust is
a native Rust framework — not PHP Laravel.

### 4.2 Preserve the official starter-kit structure

Create the application from the official starter and keep its **complete** tree: `AGENTS.md`,
`CLAUDE.md`, `.agents/skills/` (all eight skills + `writing-laravel-rust-apps/scripts/docs-path.mjs`),
`.cargo/config.toml`, `.github/workflows/ci.yml`, `.env.example`, `.gitattributes`,
`.gitignore`, starter migrations/seeders/schema, starter `src/*` modules, starter
`resources/css` + `resources/js` + `resources/views`, starter `public`/`storage`/`tests`,
`rustfmt.toml`, `build.rs`, `tsconfig.json`, `vite.config.ts`, `package.json` and
`package-lock.json`.

Before implementing features: inspect the generated project, read its `AGENTS.md` and the
framework docs for the exact installed version (using the `writing-laravel-rust-apps`
skill), load the relevant `.agents/skills/*` skill for the area being changed, inspect
routes/handlers/models/migrations/frontend/tests, and follow the existing conventions
rather than imposing a new architecture. Starter files are adapted, not replaced or
dropped; any starter file that must change or be removed is recorded in the migration
ledger with a reason.

### 4.3 Prohibited architecture changes

Do not:

- Introduce PHP Laravel.
- Create a separate Axum application for the gateway, API or CLI.
- Create `apps/web`, `apps/api`, `apps/gateway`, `apps/worker` or any second application.
- Introduce a Cargo workspace or microservices without an explicit requirement.
- Replace the generated Inertia frontend with another frontend architecture.
- Reimplement framework features that already exist (routing, validation, auth, sessions,
  migrations, queue, config, logging, testing).
- Create speculative abstractions before they are needed.
- Keep a Node/Bun runtime dependency for the server or CLI.

### 4.4 Wire-format and behavior fidelity

- SSE streams must keep the exact event names, JSON shapes, chunk ordering, `[DONE]`
  handling, headers (`Content-Type: text/event-stream`, caching, connection) and error
  envelopes that clients depend on. Golden fixtures captured in Phase 0 are the contract.
- Dashboard `/api/*` JSON responses, status codes, error shapes and auth cookie behavior
  must match the current implementation.
- Provider request/response translation, thinking blocks, tool calls, image/audio formats,
  usage extraction and cost calculation must match existing snapshots.
- Client IP derivation must keep the custom-server rule: derive from the TCP peer; trust
  `X-Forwarded-For` only from a loopback reverse proxy.
- Security-sensitive boundaries stay: `JWT_SECRET`, `INITIAL_PASSWORD`, `API_KEY_SECRET`,
  `MACHINE_ID_SALT`, provider secrets at rest, request/translator logs treated as sensitive,
  SSRF protections for proxy/relay/tunnel/web-fetch/CLI-tool hosts, header forwarding,
  MITM certificate handling.

### 4.5 SQLite discipline

- Single writer semantics: keep WAL, busy timeout and transactions around multi-step writes.
- Migrations must be safe to run on an existing production `data.sqlite` and must not drop or
  rewrite user data.
- Concurrent request handling must not open competing migration paths.

---

## 5. Stack Mapping

| Current                                                                 | Target                                                                       |
| ----------------------------------------------------------------------- | ---------------------------------------------------------------------------- |
| Next.js App Router pages/routes                                         | `laravel-rust` routes + handlers; Inertia pages for UI                       |
| Next rewrites `/v1/*` → `/api/v1/*`                                     | explicit `/v1/*` routes (keep both paths working)                            |
| React components (Tailwind, recharts, monaco, xyflow, dnd-kit, zustand) | keep React/TS in `resources/js`, Inertia instead of Next router              |
| `src/sse/*` + `open-sse/*`                                              | `src/services/gateway/*` (streaming responses via framework HTTP)            |
| Hono + oRPC + zod                                                       | framework handlers + validation; preserve `/api/*` contracts                 |
| Drizzle + `bun:sqlite`                                                  | `laravel-rust` database-sqlite / explicit SQLite queries                     |
| `@9router/db` driver fallback chain                                     | SQLite connection via framework (single implementation)                      |
| `@9router/auth` (jose JWT, bcryptjs, OIDC, SAML, permissions)           | Rust JWT/crypto/OIDC/SAML crates + framework auth/session                    |
| `node-forge` (MITM certs)                                               | Rust X.509/rcgen/rustls crates                                               |
| `socks-proxy-agent` / `undici`                                          | `reqwest` with proxy/SOCKS support                                           |
| `sharp`                                                                 | Rust image crate if the feature is actually used (Phase 0 audit)             |
| `marked`                                                                | Rust markdown renderer if server-side rendering is needed                    |
| `node-machine-id`                                                       | machine id crate or existing file logic                                      |
| `enquirer`                                                              | `dialoguer` / `clap` CLI                                                     |
| `open`                                                                  | `open` crate                                                                 |
| `systray2` / PowerShell tray                                            | `tray-icon` or platform-specific implementation                              |
| `node-saml`                                                             | Rust SAML crate                                                              |
| cursor protobuf / kiro EventStream / commandcode NDJSON                 | Rust parsers inside their executors (same as today: not through translators) |
| `sql.js` / `better-sqlite3` / `node:sqlite`                             | single Rust SQLite driver                                                    |
| Vitest (870 files)                                                      | `cargo test` + ported fixtures; frontend tests kept where relevant           |
| Biome / lefthook / Moon / Bun workspaces                                | `cargo fmt`/`clippy`, starter lint, lefthook or CI gates                     |
| npm CLI package `9router`                                               | compiled `9router` binary shipped via npm package/release                    |

---

## 6. Configuration / Environment Compatibility

Keep every env var name and default semantics:

- Core: `JWT_SECRET`, `INITIAL_PASSWORD`, `API_KEY_SECRET`, `MACHINE_ID_SALT`,
  `DATA_DIR`, `PORT`, `HOSTNAME`, `NODE_ENV` (map if still read), `AUTH_COOKIE_SECURE`,
  `REQUIRE_API_KEY`, `ENABLE_REQUEST_LOGS`, `OBSERVABILITY_ENABLED`.
- Cloud sync: `BASE_URL`, `CLOUD_URL`, `NEXT_PUBLIC_BASE_URL`, `NEXT_PUBLIC_CLOUD_URL`
  (accept the legacy names; server-side preferred names take precedence as today).
- Proxy: `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY` and lowercase variants.
- Optional: `SEARXNG_URL`, `PERCHAI_SUPABASE_ANON_KEY`, `ENABLE_TRANSLATOR`,
  `ERROR_PAYLOAD_LOG_DIR`, `ERROR_PAYLOAD_MAX_FILES`, headroom/pxpipe/tunnel variables,
  CLI tool/agent variables and provider-specific env vars read by current code.
- `DATA_DIR` resolution: configured path; Unix default `~/.9router`; Windows default
  `%APPDATA%/9router`; fallback when configured path is unwritable. SQLite at
  `$DATA_DIR/db/data.sqlite`, backups at `$DATA_DIR/db/backups`.
- Preserve `.env` loading behavior and the documented env matrix in `docs/ARCHITECTURE.md`.

Phase 0 must produce a complete env-var inventory from the current code (the earlier grep
found 100+ variables including third-party/CLI-tool variables) and classify each as
runtime-critical, compatibility alias, or external-tool pass-through.

---

## 7. Phased Roadmap

Development is incremental. Each phase ends with a working, tested tree and recorded exit
criteria. Do not claim a phase complete from routes, UI, or schema alone.

### Phase 0 — Baseline, Contract Freeze, Framework Validation

Tasks:

1. Inventory the monorepo: routes (223 route files), pages (37), provider registry (150),
   executors (54), translators (12 request / 10 response), tables (15 + 7), migrations,
   env vars, CLI commands, deploy scripts, tests (870 files).
2. Capture contract fixtures before deleting anything:
   - HTTP route list with methods/paths;
   - golden SSE transcripts and JSON responses for representative providers/translators;
   - SQLite schema dump + a fixture database containing representative rows;
   - provider/alias/OAuth URL snapshots from `tests/__baseline__`;
   - CLI help/flags and config-writer outputs.
3. Scaffold a throwaway `laravel new example-app --rust` and record the exact
   `laravel-rust` version, Rust toolchain, features (`database-sqlite`, `inertia`,
   `minijinja`), the complete starter file tree (including `.agents/skills/*`, `AGENTS.md`,
   `CLAUDE.md`, `.cargo/config.toml`, `.github/workflows/ci.yml`, starter migrations,
   resources, tests) and its conventions. Save the starter file manifest so Phase 1 can
   verify nothing was dropped.
4. Decide and document:
   - SQLite access strategy for camelCase `packages/db` tables and snake_case `apps/api`
     tables (models vs raw queries, migration idempotency);
   - streaming response API in the framework for SSE;
   - oRPC external dependency (is any client outside the dashboard calling oRPC? If not,
     rewrite dashboard calls to plain JSON endpoints with the same paths/shapes);
   - npm CLI packaging strategy for a Rust binary (per-platform packages or release download);
   - tray implementation and platform matrix;
   - browser automation / virtual display, ffmpeg, headroom/pxpipe external binaries;
   - fate of `gitbook/`, `skills/`, `i18n/`, `graphify-out/`, `flake.nix`, `mise.toml`.
5. Audit every subsystem for platform-only/possibly-dead code; record keep/port/drop
   decisions.
6. Establish CI baseline and security review checklist.

Exit criteria: inventory + fixtures committed; framework versions recorded; all open
questions in §10 have a recorded decision or a bounded spike result; no implementation code
started yet.

### Phase 1 — Single-Crate Scaffold and Monorepo Removal

Tasks:

1. Copy the generated starter **in full** into the repository root; set package `9router`,
   `[lib] name = "app"`, binary `9router`. Copy every starter file, including:
   - `AGENTS.md`, `CLAUDE.md`, `.agents/skills/` (all 8 skills + `docs-path.mjs`),
     `.cargo/config.toml`, `.github/workflows/ci.yml`, `.env.example`, `.gitattributes`,
     `.gitignore`, `LICENSE.md`, `README.md`, `rustfmt.toml`, `build.rs`, `tsconfig.json`,
     `vite.config.ts`, `package.json`, `package-lock.json`;
   - starter migrations (`0001_01_01_000000_create_users_table.rs`,
     `0001_01_01_000001_create_sessions_table.rs`,
     `0001_01_01_000002_create_cache_table.rs`,
     `0001_01_01_000003_create_jobs_table.rs`), `database/schema/.gitkeep`,
     `database/seeders/mod.rs`;
   - starter `src/lib.rs`, `src/main.rs`, `src/app.rs`, `src/testing.rs`,
     `src/config/*`, `src/console/*`, `src/events/mod.rs`, `src/listeners/mod.rs`,
     `src/http/*`, `src/models/{mod,user}.rs`, `src/routes/{mod,web,api,channels}.rs`;
   - starter `resources/css/app.css`, `resources/js/{app.tsx,welcome,pages}`,
     `resources/views/app.html`, `public/favicon.ico`, `storage/{app,logs}/.gitignore`;
   - starter tests `tests/api.rs`, `tests/welcome.rs`.
     Verify the copied tree against the Phase 0 starter manifest and record any intentional
     adaptation in the migration ledger. Do not drop starter defaults, skills or docs.
2. Keep the starter CI workflow and extend it with 9router gates (Rust fmt/clippy/test,
   frontend check/build, route:list); do not replace it with an empty pipeline.
3. Remove workspace artifacts: root `workspaces`, `apps/`, `packages/`, `cli/` source tree,
   `bun.lock`, `bunfig.toml`, `.moon/`, `moon.yml`, `biome.json`, `tsconfig.json` backend
   config, `lefthook.yml` (replace with Rust/frontend gates), Next config.
   (Keep the old tree only in git history; do not leave duplicate backend code.)
4. Adapt the starter Vite + Inertia + React + Tailwind frontend under `resources/js`
   (keep the starter `package.json`/`package-lock.json` conventions).
5. Add `docs/ARCHITECTURE.md` target notes and a migration ledger in `PLAN.md`.

Exit criteria: the starter file manifest matches the tree (no missing starter skill,
`AGENTS.md`, config, migration, test or resource); `cargo check`, `cargo run -- route:list`,
frontend build and starter tests (`tests/api.rs`, `tests/welcome.rs`) pass on the empty
application; no TypeScript backend or workspace config remains.

### Phase 2 — Persistence and Core Runtime Skeleton

Tasks:

1. Config/env loader with compatibility aliases; `DATA_DIR` resolution; `.env` support.
2. SQLite connection and schema: all 22 tables across both layers, indexes, WAL/busy
   timeout/foreign keys; idempotent migrations for `001`–`007` and `0001`–`0002`.
3. Legacy JSON import (`db.json`, `usage.json`, `disabledModels.json`,
   `request-details.json`), backups, export/import/restore/summary, pruning jobs.
4. Core settings, `_meta`/schema version, settings history, auto backup.
5. Dashboard session auth: JWT cookie (`auth_token`), `INITIAL_PASSWORD`, password hashing,
   login limiter, permissions, trusted peer, require-login, OIDC/SAML flows.
6. Health/readiness endpoints (`/api/health`, `/api/auth/status`, `/up`), metrics,
   shutdown, version, init, locale, theme, tags, changelog.
7. Background task runtime (cloud sync scheduler, token refresh, quota ping, auto backup,
   notification scan, dashboard jobs) in-process.

Exit criteria: a fixture `data.sqlite` opens without modification, existing rows are read
and written correctly, legacy import reproduces current output, auth login/session works,
migrations are idempotent on both fresh and existing databases.

### Phase 3 — Gateway Engine Parity (Critical Milestone)

Tasks:

1. Port the provider registry (150 providers), capabilities, model catalogue and pricing.
2. Port the model resolver, combo expansion/rotation/smart/fusion, account selection,
   fallback, quota exhaustion, connection health, capacity/backpressure, empty failover.
3. Port all 54 executors (including binary/protobuf/EventStream/NDJSON and web providers)
   and the default OpenAI-compatible executor.
4. Port all translators (12 request, 10 response), formats, schema constants, concerns and
   direct routes; preserve OpenAI-as-pivot and direct-route behavior.
5. Port streaming: SSE handler, stream translation, `[DONE]`, disconnect handling, usage
   estimation, response-to-json conversion.
6. Port token refresh, OAuth credential manager, device-code/authorize/exchange/poll flows,
   provider web-login flows.
7. Port RTK/headroom/pxpipe/caveman/ponytail/antislop/semantic cache/context pruning with
   fail-open semantics.
8. Port all modalities: chat, image, embedding, TTS/STT, search, video, web fetch, files,
   batches, code sessions, systemone.
9. Port usage/cost accounting, request details, error logs, observability hooks.

Exit criteria: golden fixture tests for representative provider/translator/streaming paths
pass; a real local end-to-end chat request (mock upstream or live test with credentials)
streams through the Rust engine with the same wire output as the captured baseline; no
executor or provider registry entry is missing (counts match).

### Phase 4 — `/v1` and `/v1beta` HTTP Surface Compatibility

Tasks:

1. Register every compatibility route from §8 with the same method/path/status/headers.
2. API key auth (`Authorization: Bearer`, HMAC key format), endpoint allowlist,
   permissions, limits (tokens/requests/cost), IP whitelist, expiry, access control.
3. Request parsing/validation and error envelopes matching current behavior.
4. Streaming responses (SSE) and non-streaming JSON; uploads for audio/files; batch/file
   storage; video/stream polling endpoints.
5. Model listing/info routes, `count_tokens`, `responses/compact`, `/v1beta/models/*`.
6. Request logging, usage recording, idempotency keys, error log capture.

Exit criteria: contract tests over the captured route list pass; representative clients
(OpenAI SDK-style requests for chat/messages/responses/models/embeddings/audio/images) work;
SSE golden comparison passes.

### Phase 5 — Management API and Domain Parity (`apps/api` + `/api/*`)

Tasks:

1. Port `apps/api` domain/application logic and every `/api/*` group: providers,
   provider-nodes, oauth, keys, combos, models (+ alias/custom/disabled/availability/
   catalog-sync/editor/test), pricing, usage (+ all sub-endpoints including stream), requests
   (+ explain/replay), error-logs, audit-log, metrics, notifications (+ alerts/scan),
   settings (+ auto-backup/database/export/history/proxy-test/require-login/rollback),
   sync/cloud, cli-tools (all tool settings/profiles/providers/cowork), headroom, pxpipe,
   tunnel, proxy-pools (+ deploy/import jobs), plugins, mcp, memory, translator (+ console
   logs/load/save/send/translate), media-providers, dashboard-jobs, queue, token-saver,
   changelog, tags, locale, theme, version, shutdown, health, init.
2. Port cloud sync enable/sync/disable/verify and scheduler.
3. Port CLI-tool config writers and host checks (filesystem paths per tool), relay deploy
   (Cloudflare/Deno/Vercel/Netlify), tunnel (cloudflared/tailscale), MITM alias/panel,
   MCP bridge/plugins, memory (Hindsight), notifications.
4. Preserve SSRF/validation rules and authorization checks on every management route.

Exit criteria: every captured `/api/*` route responds with the same status/shape; the
dashboard's data needs are fully served by Rust; management actions produce the same
filesystem/DB side effects.

### Phase 6 — Dashboard (Inertia + React)

Tasks:

1. Port layouts, sidebar, theme, i18n, shared components (60+) and 37 pages to
   `resources/js` with Inertia.
2. Wire pages to the Rust endpoints; remove oRPC client.
3. Port interactive flows: provider onboarding/OAuth modals, combos, keys, usage charts,
   request logs, translator console, CLI tools, proxy pools, tunnels, MITM, PX pipe,
   headroom, plugins/MCP, memory, notifications, settings, profile, login/OIDC/SAML callback.
4. Preserve auth redirect behavior and session cookie handling.
5. Verify assets, static files and SPA navigation behavior (no Next router).

Exit criteria: every page loads and completes its primary workflow against the Rust
backend; visual/behavioral parity verified with a smoke walkthrough; frontend build and
typecheck gates pass.

### Phase 7 — CLI Launcher, Tray, MITM, Deploy and CI Parity

Tasks:

1. Port `9router` launcher: flags, interactive menu, pid/port handling, server spawn,
   browser open, log output, `--tray`.
2. Port `connect`, `show`, `xai video`, and the CLI-tool registry/config writers.
3. Port tray per platform (Linux/macOS/Windows) and autostart; preserve arm64 handling.
4. Port MITM (cert generation, DNS, handlers), tunnel helpers and any external binary
   integrations.
5. Rewrite Dockerfile for the Rust binary + frontend build; keep runtime dependencies
   (ffmpeg etc.) documented.
6. Rewrite CI: Rust fmt/clippy/test/build, frontend build/check, route:list, release
   (amd64+arm64), tray binaries, GHCR image, deploy lanes for orange and imrnes with the
   same paths/ports/units, health probes and rollback.
7. npm packaging for the `9router` binary; versioning/changelog approach (hook-driven semver
   like the migrated repos, or existing bump script equivalent) — decide in Phase 0.
8. Update `docs/ARCHITECTURE.md`, `AGENTS.md`, `CLAUDE.md`, `README.md`, `.env.example`.

Exit criteria: `9router` binary runs the server and CLI subcommands; tray works on the
supported platforms; container image builds; CI deploy to a staging host passes health
probes and rollback; npm artifact installs and runs `9router`.

### Phase 8 — Cutover and Post-Migration Cleanup

Tasks:

1. Deploy to orange and imrnes with the existing `DATA_DIR`; verify login, dashboard,
   `/v1` request, provider credentials, usage history, combos and keys are intact.
2. Verify backups/restore and legacy data compatibility on a copy of production data.
3. Remove the legacy TypeScript tree, build artifacts, old workflows/configs, and
   audit-before-deleting items; keep git history as the archive.
4. Run the full verification suite and record results in this document.
5. Update all documentation and operational runbooks; record known limitations.

Exit criteria: production hosts serve the migrated binary with existing data; rollback to
the previous release is documented and tested; no Node/Bun/Next/Hono/oRPC/Drizzle/Biome/
workspace files remain; all success criteria in §1 are verified.

---

## 8. Surface / Contract Migration Checklist

### 8.1 Compatibility APIs (`/v1`, `/v1beta`)

- [ ] `POST /v1/chat/completions`
- [ ] `POST /v1/messages`, `POST /v1/messages/count_tokens`
- [ ] `POST /v1/responses`, `POST /v1/responses/compact`
- [ ] `GET /v1/models`, `GET /v1/models/info`, `GET /v1/models/[...model]`
- [ ] `POST /v1/embeddings`
- [ ] `POST /v1/audio/speech`, `POST /v1/audio/transcriptions`, `GET /v1/audio/voices`
- [ ] `POST /v1/images/generations`
- [ ] `POST /v1/search`, `POST /v1/web/fetch`
- [ ] `POST /v1/videos/generations`, `POST /v1/videos/edits`,
  `POST /v1/videos/extensions`, `GET /v1/videos/[id]`
- [ ] `GET/POST /v1/batches`, `GET /v1/batches/[id]`
- [ ] `GET/POST /v1/files`, `GET /v1/files/[id]`
- [ ] `GET /v1/streams/[id]`
- [ ] `POST /v1/code/sessions/[id]/worker/[worker]`
- [ ] `POST /v1/systemone`
- [ ] `POST /v1/api/chat`
- [ ] `GET /v1`
- [ ] `GET /v1beta/models`, `GET /v1beta/models/[...path]`

### 8.2 Management APIs (`/api/*`)

- [ ] auth (login, logout, status, reset-password, oidc, saml)
- [ ] settings (+ auto-backup, database, export, history, proxy-test, require-login, rollback)
- [ ] providers (CRUD, client, kilo, suggested-models, test-batch, validate, web-login, `[id]`)
- [ ] provider-nodes (CRUD, validate, `[id]`)
- [ ] oauth (codex, commandcode, cursor, gitlab, grok-cli, iflow, kiro, xiaomi-mimo, zed, `[provider]`)
- [ ] keys (CRUD, bulk, `[id]`)
- [ ] combos (CRUD, presets, `[id]`)
- [ ] models (alias, availability, catalog-sync, custom, disabled, test, `[id]`, model-editor)
- [ ] pricing, model-editor
- [ ] usage (stats, history, chart, logs, request-logs, request-details, sparks, leaderboard,
  providers, model-comparison, latency, anomalies, forecast, ceiling, budget pools, pools,
  available-models, api-keys, antigravity-tier, token-savings, stream, errors, `[connectionId]`)
- [ ] requests (list, details, explain, replay)
- [ ] error-logs (`[id]`), audit-log
- [ ] metrics, health, init, version (+ shutdown), shutdown, queue, dashboard-jobs
- [ ] notifications (feed, alerts, scan)
- [ ] sync/cloud, cloud/*
- [ ] cli-tools (all-statuses, antigravity-mitm, claude-settings, cline-settings,
  codebuddy-settings, codewhale-settings, codex-profiles, codex-settings, copilot-settings,
  cowork-mcp-registry, cowork-mcp-tools, cowork-settings, crush-settings,
  deepseek-tui-settings, devin-settings, droid-settings, forge-settings,
  grok-build-settings, hermes-profiles, hermes-settings, jcode-settings, kilo-settings,
  omp-settings, openclaw-settings, opencode-settings, pi-settings, provider-catalogue,
  smelt-settings)
- [ ] headroom (extras, proxy, restart, start, status, stop)
- [ ] pxpipe (health, install, logs, restart, start, stats, status, stop)
- [ ] tunnel (enable, disable, status, tailscale-check/disable/enable/install)
- [ ] proxy-pools (CRUD, bulk, cloudflare-deploy, deno-deploy, import-jobs, netlify-deploy,
  vercel-deploy, `[id]`)
- [ ] plugins, mcp (`[plugin]`), memory, translator (console-logs, load, save, send, translate)
- [ ] media-providers (tts, web, list)
- [ ] theme, locale, tags, token-saver (cache-stats), changelog
- [ ] MITM page/handlers, experiments, arena, basic-chat, quota, skills

### 8.3 Persistence

- [ ] `_meta`, `settings`, `providerConnections`, `providerNodes`, `proxyPools`, `apiKeys`,
  `combos`, `kv`, `usageHistory`, `usageDaily`, `usagePending`, `securityEvents`,
  `accessEvents`, `requestDetails`, `errorLogs`
- [ ] `api_keys`, `activity`, `idempotency_keys`, `user`, `session`, `account`, `verification`
- [ ] migrations `001`–`007`, `0001`–`0002`, idempotent on existing DB
- [ ] legacy JSON import, backups, export/import/restore, pruning
- [ ] indexes and WAL/busy timeout/foreign keys

### 8.4 Security and auth

- [ ] JWT session cookie, `INITIAL_PASSWORD`, password hashing, login limiter
- [ ] API key format/HMAC, endpoint allowlist, permissions, limits, IP whitelist
- [ ] OIDC/SAML flows, trusted peer, `AUTH_COOKIE_SECURE`, `REQUIRE_API_KEY`
- [ ] client IP derivation (TCP peer, loopback-only forwarding headers)
- [ ] SSRF guards (proxy pools, relay deploy, tunnels, web fetch, CLI tool hosts, MCP)
- [ ] secret handling and log sensitivity

### 8.5 CLI and operations

- [ ] launcher flags and interactive menu, pid/port handling, `--tray`
- [ ] `connect`, `show`, `xai video`
- [ ] tray per platform, autostart
- [ ] env var names and defaults, `DATA_DIR` layout
- [ ] systemd units/deploy scripts for orange and imrnes, ports 4014/2028, health probes
- [ ] Docker image, release lanes, tray binaries, npm package

---

## 9. Testing Strategy

### Rust unit tests

- Domain logic ported from `apps/api/src/domain` and `open-sse/services` (fallback,
  combos, pricing, model resolution, API key verdicts, usage derivations, quota, budget
  pools, settings, permissions).
- Translator unit tests with the existing fixtures and snapshots.
- SQLite repository/migration tests on temporary databases, including a fixture copy of a
  real `data.sqlite` with legacy JSON import.

### Contract and golden tests

- Route inventory test: every captured method/path is registered.
- SSE golden tests: recorded upstream/provider transcripts replayed through the Rust
  translator/stream pipeline and compared byte-for-byte where the wire format is stable.
- JSON contract tests for `/api/*` responses (status, headers, body shape).
- Provider/alias/OAuth URL snapshots from `tests/__baseline__`.
- Live provider tests remain opt-in via credentials, as today.

### Integration tests

- End-to-end chat through combo/fallback with mock upstreams.
- OAuth flows (device code, authorize/exchange/poll) with mock provider servers.
- Auth: login, session cookie, logout, OIDC/SAML (mock IdP), permissions.
- Management flows: provider create/test, key create/use, combo create/use, usage recorded,
  backup/restore, settings history/rollback.
- CLI: launcher flags, connect/show, config writers against temp HOME.

### Migration/upgrade tests

- Open an existing `data.sqlite` (both schema layers) and assert no data loss, schema
  version handling, idempotent migrations, backups created.
- Legacy JSON migration from `db.json`/`usage.json`/`disabledModels.json`/
  `request-details.json`.

### Frontend tests and smoke

- Port or replace existing component tests where valuable; run frontend build/typecheck.
- Manual or automated smoke walkthrough of every dashboard page against the Rust server.
- Deploy smoke: health probes (`/api/health`, `/api/auth/status`, `/api/v1/chat/completions`
  4xx for bogus key), dashboard login, one real `/v1` request.

### Regression discipline

- Every bug fix gets a regression test where practical.
- Replace the Vitest known-fails catalogue with an explicit Rust test ledger during
  migration; do not hide failures by deleting tests without porting coverage.

---

## 10. Risks and Open Questions (resolve in Phase 0)

1. **Gateway engine size**: 150 providers, 54 executors, 22 translators, RTK pipeline. Port
   in slices with fixture parity; do not rewrite behavior. Estimate and order the slices by
   traffic/commonality (OpenAI-compatible default first, then OAuth/special providers).
2. **Binary/special protocols**: kiro EventStream, cursor protobuf/checksum/transport,
   commandcode NDJSON, web providers with browser automation and virtual display. Verify
   Rust crates/protocol handling and whether external binaries (Chromium, ffmpeg) remain
   runtime dependencies.
3. **SSE wire fidelity**: exact chunk shapes, event ordering, flush timing, headers. Golden
   fixtures must be captured before removing the TS implementation.
4. **SQLite schema compatibility**: camelCase `packages/db` tables vs snake_case `apps/api`
   tables in one file, schema version handling, idempotent migrations, WAL and concurrent
   access. Verify framework SQLite feature and query mapping.
5. **oRPC external surface**: if any client outside the dashboard calls oRPC procedures,
   preserving the wire contract may require keeping a compatibility layer. Audit first.
6. **Auth stack**: JWT session shared between web and API, bcrypt hashes in existing data,
   OIDC/SAML behavior, login limiter persistence. Verify Rust crates and password-hash
   compatibility with existing rows.
7. **Node-only libraries**: sharp, node-forge, node-saml, socks-proxy-agent, marked,
   machine-id, systray. Confirm actual usage and choose Rust replacements or external
   tools; record any feature that must be re-scoped.
8. **CLI/tray/npm packaging**: shipping a Rust binary through npm across platforms, tray
   implementations per OS, autostart, arm64 handling. Decide packaging and release pipeline.
9. **External runtime dependencies**: ffmpeg (Codex STT), headroom/pxpipe binaries,
   cloudflared/tailscale, opencode CLI, browser binaries. Keep subprocess integrations and
   document them; do not silently drop features.
10. **In-process background jobs**: cloud sync scheduler, token refresh, quota ping, auto
    backup, notification scan. Verify framework queue/scheduler vs supervised tokio tasks
    and avoid duplicate runs across restarts.
11. **Frontend port**: 37 pages and 60+ components using Next-specific features (server
    components, dynamic imports, router hooks). Map each to Inertia equivalents and keep the
    same API calls; confirm no Next-only behavior is relied upon.
12. **Deploy cutover**: existing data in `/var/lib/9router`, secrets in Bitwarden, forced
    command deploy on imrnes, ports 4014/2028, tray release. Plan a reversible cutover and
    verify the health probes with the Rust binary.
13. **Docs/tooling monorepo leftovers**: `gitbook/`, `skills/`, `i18n/`, `graphify-out/`,
    `flake.nix`, `mise.toml`, root scripts. Decide keep/move/delete in Phase 0.

---

## 11. Operating Rules for Implementation Agents

1. **Inspect before modifying** — read the existing implementation, starter docs and
   conventions; load the relevant `.agents/skills/*` skill and use the
   `writing-laravel-rust-apps` skill to locate version-matched docs; identify the smallest
   appropriate change.
2. **Follow Laravel Rust** — use the installed framework; do not use PHP Laravel docs or
   invent APIs. Verify exact versions and methods.
3. **Preserve the starter kit** — do not restructure without a concrete reason.
4. **Verify dependencies** — check existing functionality first, compatibility with the
   toolchain, maintenance, license and API stability; avoid unnecessary dependencies.
5. **Build working features** — no placeholders. A route, button, table or 200 response is
   not completion. Implement backend behavior, authorization, persistence, error handling
   and tests.
6. **Keep changes focused** — one coherent feature at a time; avoid premature abstraction,
   duplicate layers, excessive nesting, unrelated refactors and unnecessary microservices.
7. **Preserve contracts** — do not change paths, SSE formats, DB schema/data, env names or
   provider behavior unless a Phase 0 decision explicitly records it.
8. **Test continuously** — format, compile, run relevant tests and frontend checks after
   each meaningful change; report what was actually verified.
9. **Maintain documentation** — architecture, setup, DB design, provider engine notes,
   security decisions, API docs, operations, known limitations.
10. **Report accurately** — implemented items, files/modules changed, tests run/passed/
    failed, known limitations, next concrete task. Do not claim unfinished work is done.

---

## 12. Definition of Done

A feature is complete only when:

- It follows Laravel Rust conventions and is integrated into the single application crate.
- It has appropriate SQLite persistence and migration behavior compatible with existing data.
- It enforces authorization and security boundaries (auth, API keys, SSRF, IP handling).
- It handles errors and streaming correctly.
- It has tests (unit/contract/integration as appropriate) and does not introduce known
  regressions.
- Its frontend behavior is functional where applicable.
- Its documentation is updated.
- It has been verified in the running application where practical.

**Final architectural principle:** 9router is one Laravel Rust application with a modular
internal architecture: the dashboard (Inertia + React), the `/v1` gateway engine, the
management API, the CLI launcher/tray and the operational helpers all live in one crate and
one binary, backed by the existing SQLite database layout. The official Laravel Rust
starter kit remains the source of truth for project structure and framework conventions.
