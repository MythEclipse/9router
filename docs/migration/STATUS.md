# 9router Laravel Rust migration — status

Branch: `feat/laravel-rust-migration` (work committed on top of `master`).
Starter: full `laravel new example-app --rust` scaffold copied into the repo root;
legacy TS monorepo (`apps/`, `packages/`, `cli/`, Bun/Moon tooling) removed and kept only in git history.

## Phase 0 — Baseline, contract freeze, framework validation — done

- `docs/migration/starter-manifest.txt` — full starter file manifest.
- `docs/migration/routes.txt` — legacy route/page inventory (223 API route files + 37 pages).
- `docs/migration/env-vars.txt` — legacy `process.env.*` inventory.
- `docs/migration/schema-packages-db.sql`, `docs/migration/schema-api.sql` — SQLite schema baseline.
- `docs/migration/provider-registry.json` — 149-entry provider registry snapshot.
- `docs/migration/executors.txt`, `docs/migration/provider-files.txt` — executor and provider file inventory.

## Phase 1 — Single-crate scaffold and monorepo removal — done

- Full starter copied to root (verified against manifest), monorepo dirs/tooling removed.
- `Cargo.toml`: package `nine-router`, lib `app`, bin `9router`, `laravel-rust 0.5` with `database-sqlite`.
- `src/config/database.rs`: SQLite (`storage/app/9router.sqlite`, WAL, busy_timeout).
- `.env` / `.env.example` / `.env.testing` migrated to SQLite; `APP_NAME=9router`, `PORT=20128`.
- Verified: `cargo check`, `cargo test`, `route:list`, `npm run build`.

## Phase 2 — Persistence and core runtime skeleton — done

- `database/migrations/2026_12_24_000001_create_9router_schema.rs`: all 22 legacy tables
  (`_meta`, `settings`, `providerConnections`, `providerNodes`, `proxyPools`, `apiKeys`,
  `combos`, `kv`, `usageHistory`, `usageDaily`, `usagePending`, `securityEvents`,
  `accessEvents`, `requestDetails`, `errorLogs`, `api_keys`, `activity`, `user`, `session`,
  `account`, `verification`, `idempotency_keys`) with indexes, idempotent, `schema_version=19`.
- Storage layer: `src/services/storage/{settings,api_keys,combos,providers,provider_nodes,proxy_pools,usage,observability}.rs`.
- Dashboard auth: `src/auth.rs` (HS256 JWT cookie `auth_token`, `INITIAL_PASSWORD`/bcrypt check,
  `REQUIRE_LOGIN`), `require_dashboard_auth` middleware, `/api/auth/{login,logout,status,oidc/test}`.
- Core endpoints: `/api/health`, `/api/version`, `/api/init`, `/api/changelog(.api)`,
  `/api/settings` GET/PATCH/PUT, `/api/keys` CRUD+bulk, `/api/combos` CRUD+duplicate+presets,
  `/api/providers` CRUD (secrets stripped), `/api/provider-nodes` CRUD, `/api/proxy-pools` CRUD,
  `/api/usage`, `/api/usage/daily`, `/api/metrics`, `/api/models`,
  `/api/request-details`, `/api/security/events`, `/api/access-events`, `/api/error-logs`,
  `/api/tags`, `/api/backup` export/import.
- Tests: `tests/management_api.rs`.

## Phase 3 — Gateway engine — partially done

Done:
- Provider registry: all 149 registry entries embedded (`src/services/gateway/providers/registry.json`,
  `providers/mod.rs`): lookup by id/alias/aliases/uiAlias, base URL, format, model list, `/v1/models`.
- Translators (`src/services/gateway/translator.rs`): OpenAI→Claude request, Claude→OpenAI response,
  OpenAI→Gemini request, Gemini→OpenAI response, Claude request→OpenAI, OpenAI response→Claude,
  Responses request→OpenAI, OpenAI response→Responses, SSE helpers.
- Executor (`src/services/gateway/chat.rs`): model resolution (`provider/model`, bare model,
  combo, `modelAliases`), connection selection (priority, active), base URL override,
  env key fallback, registry auth headers, OpenAI/Claude/Gemini upstream formats,
  streaming SSE with OpenAI/Claude/Responses client transforms, usage + api key counters,
  non-stream + stream, passthrough for embeddings/images/audio.
- Tests: `tests/gateway.rs` (mock upstream: OpenAI passthrough, streaming, Claude round trip,
  Gemini translation, embeddings passthrough, invalid key, combo resolution, model listing).

Added: request details captured in the gateway success path, connection proxy pools in the request
path (`proxyPoolId`/`proxyUrl`), dashboard access-event recording middleware, upstream retry
policy (one retry with backoff on 429/5xx/transport errors; other 4xx returned without retry or
fallback), RTK tool-output compression, OAuth token refresh in the gateway path (expired
connections refreshed before the call and once on 401 via `<PROVIDER>_OAUTH_TOKEN_URL`).

Added: `UpstreamFormat::Vertex` (`vertex_url` with `projectId`/`location` or env
`VERTEX_PROJECT_ID`/`VERTEX_LOCATION`, default `global`, `:streamGenerateContent?alt=sse` on stream),
`UpstreamFormat::Ollama` (`/api/chat` URL normalization, `ollama_to_openai_response`, NDJSON streaming
via `transform_ollama_payload`), and `providers::upstream_model_id` (`upstreamModelId` override
forwarded in `Target::upstream_model`), with unit tests in `src/services/gateway/chat.rs`.

Not done:
- Per-provider executors beyond format-level defaults (54 legacy executors: OAuth refresh,
  Cursor/Kiro/Antigravity/Vertex/CommandCode/Ollama-specific quirks, provider-specific headers,
  model mapping tables).
- Full translator matrix (12 request × 10 response pairs; tool-call streaming edge cases,
  Responses API streaming, image/audio formats).
- Provider-specific executor behaviors beyond format-level defaults (e.g. provider-native tool
  quirks).

## Phase 4 — /v1 and /v1beta HTTP surface — partially done

Done: `/api/v1/models`, `/api/v1/models/{provider}/{model}`, `/api/v1/chat/completions`,
`/api/v1/messages`, `/api/v1/responses`, `/api/v1/embeddings`, `/api/v1/images/generations`,
`/api/v1/audio/speech`, `/api/v1/audio/transcriptions`.

Added: Gemini-compatible `/api/v1beta/models` and `:generateContent` / `:streamGenerateContent`
(with Gemini client translator and SSE frame conversion), `/v1/messages/count_tokens`,
`/v1/responses/compact`, `/v1/models/info`, `/v1/audio/voices`, `/v1/files` CRUD,
`/v1/batches` CRUD+cancel, `/v1/search`, `/v1/web/fetch`, `/v1` root metadata.

Added: API key enforcement in gateway authorize: active/expiry, IP whitelist, allowed endpoints,
allowed models (wildcards), token/request limits, daily cost limit, RPM/TPM sliding window from
usage history, per-key system prompt injection, cost accounting reset by day.

Added: `/v1/models?kind=` filter, `/v1/videos/generations|edits|extensions` (tracked in
`kv/videoJobs`), `/v1/videos/{id}`, `/v1/streams/{id}`, `/v1/code/sessions/{id}/worker/{worker}`,
`/v1/systemone`, `/v1/api/chat`.

Not done: provider-specific endpoints.

## Phase 5 — Management API parity — partially done

Done: auth, settings, keys, combos, providers, provider-nodes, proxy-pools, usage, metrics,
models, request-details, security events, access events, error logs, tags, backup export/import.

Added: models alias/custom/disabled/availability/test/catalog-sync, model-editor, pricing,
settings history/rollback/export/auto-backup/require-login/proxy-test, theme, locale, shutdown,
notifications (+alerts/scan), oauth credential import endpoints (`/api/oauth/{provider}/{action}`
for import-token/api-key/pat/cookie/auto-import/bulk-import).

Added: usage sub-endpoints (stats, chart, forecast, leaderboard, logs, history, errors, latency,
model-comparison, pools, providers, sparks, token-savings, api-keys, available-models, ceiling,
anomalies, request-logs, request-details), provider client/suggested-models/validate/test plus
connection models/test/overrides, provider-node validate, proxy-pool bulk create and test.

Added: key test/validate/reset-usage, settings password change, login rate limiting (10 failures
per 15 min per IP), cli-tools list/configure/config snippets, cloud status/sync, tunnel
status/start/stop, headroom/pxpipe/plugins/mcp config groups, memory CRUD, translator status/test,
media-providers list/update, dashboard-jobs list/create, queue status.

Added: interactive OAuth flow endpoints (`GET /api/oauth/{provider}` status, POST
`authorize`/`start`/`login` with state + authorize URL, `callback`/`exchange` token exchange and
connection creation, `poll`/`status`, `refresh`); client credentials from env
`<PROVIDER>_OAUTH_CLIENT_ID/SECRET/AUTHORIZE_URL/TOKEN_URL` or request body.

Not done: cli-tools writing to real home-dir config files,
cloud sync to an actual remote, tunnel process control (state only), legacy import verification
against real `DATA_DIR`.

## Phase 6 — Dashboard (Inertia + React) — partially done

Done: `AppLayout` + `Login`, `Dashboard`, `Providers`, `Combos`, `Keys`, `Usage`, `Settings`,
`Logs`, `Analytics`, `Errors`, `Mitm`, `Security`, `AccessEvents`, `Diagnostics`, `Tray`, `OAuth`
pages wired to `/`, `/login`, `/providers`, `/combos`, `/keys`, `/usage`, `/settings`, `/logs`,
`/analytics`, `/errors`, `/mitm`, `/security`, `/access-events`, `/diagnostics`, `/tray`, `/oauth`; `Logs` fetches `usage::recent(200)`
server-side and offers client-side search, status and provider filters plus an expandable request
detail row; `Analytics` uses shared `usage::stats_payload()` (totals + byProvider + byModel
breakdowns with sortable tables and request-share bars); `Errors` lists non-success usage rows
with status counts, text filter and expandable details; `Mitm` shows proxy settings/status and
root CA details, toggles `/api/mitm`, generates/deletes the CA and downloads the PEM, and
generates host certificates; `Security` lists `securityEvents` with severity chips/filter,
search and expandable details (raw `detail` shown as preformatted block); `AccessEvents` lists
`accessEvents` with role filter, errors-only toggle and search; `Diagnostics` shows latency
percentiles (`usage::latency_payload`), per-model comparison sorted by average latency
(`usage::model_comparison_payload`) and searchable error logs with expandable stack/payload;
`Tray` shows platform, session tray mode, autostart path/installed state and installs/removes the
Linux autostart entry via `GET /api/config/tray`, `POST /api/config/tray/install` and
`POST /api/config/tray/uninstall` (backed by the new `services::tray` module, also used by the
`tray` console command); `OAuth` lists every registry provider with its `configured` state and
`*_OAUTH_*` env var names (via new `admin::oauth_status_for`), filters by search/configured, and
imports tokens through `POST /api/oauth/{provider}/import`.

Added: every remaining resource route (`/endpoints`, `/cli-tools`, `/translator`, `/media-providers`,
`/plugins`, `/mcp`, `/memory`, `/notifications`, `/cloud`, `/tunnel`, `/headroom`, `/pxpipe`,
`/models`, `/pricing`, `/proxy-pools`, `/provider-nodes`, `/dashboard-jobs`, `/queue`, `/backup`,
`/skills`, `/settings/history`, `/tags`) now renders the shared `Resource` page with data loaded
server-side by `data_page!` in `dashboard.rs` (calling the same handler the API route uses, no
client fetch on first paint). `Resource.tsx` renders scalar summary cards, searchable/sortable
tables with expandable row JSON for arrays, key-value sections and raw JSON toggle; config pages
(`/media-providers`, `/plugins`, `/mcp`, `/headroom`, `/pxpipe`, `/skills`) expose an Edit JSON
panel that POSTs to the endpoint, and `/notifications`, `/cloud`, `/tunnel` expose action buttons
(`/api/notifications/scan`, `/api/cloud/sync`, `/api/tunnel/start|stop`).

Added: changelog modal, dark mode toggle (persisted in `localStorage`), and EN/ID i18n locale
switcher in `AppLayout.tsx`, plus active navigation link highlighting.

## Phase 7 — CLI, tray, MITM, deploy, CI — partially done

Done: binary defaults (`PORT`/`SERVER_PORT` 20128, `SERVER_HOST` 0.0.0.0, `APP_NAME`),
console commands `keys:create`, `keys:list`, `providers:list`, `combos:list`,
`Dockerfile` (multi-stage, sqlite data volume), `.github/workflows/ci.yml` (sqlite, clippy, tests,
frontend), `.github/workflows/image.yml` (GHCR build/push), rewritten `deploy/imrnes/deploy.sh`
(native binary release, migrate step, health checks, rollback), updated `9router.service`,
`deploy/orange/launcher.sh`.

Added: `.github/workflows/release.yml` (linux amd64/arm64 binary releases + npm publish),
`npm/` wrapper package (`9router` bin downloads matching release), rewritten `README.md` and
`docs/ARCHITECTURE.md`.

Added: `serve --port --host --tray`, `connect`, `show`, `xai:video`, `tray [--install]`
(autostart entry), `legacy:import`; RTK tool-output compression in the gateway
(`rtkEnabled`/`rtkMaxChars` settings); MITM certificate management: root CA generation/parsing
via openssl (`storage/app/mitm/ca.crt|ca.key`), CA-signed host certs, settings in
`kv/mitmState`, API `GET/POST /api/mitm`, `GET/DELETE /api/mitm/cert`,
`POST /api/mitm/cert/generate`, `POST /api/mitm/cert/host[/{host}]`, config group `/api/config/mitm`,
CLI `mitm:cert [--host]` and `mitm:status`; MITM interception proxy (`src/services/mitm_proxy.rs`)
listening on `127.0.0.1:<port>` while enabled: handles plain HTTP proxy requests and CONNECT
TLS interception using per-host CA-signed certificates, injects `injectHeaders` from `mitmState`,
optionally accepts invalid upstream certs (`acceptInvalidUpstreamCerts`), and reports `running` in
`GET /api/mitm`.

Added: CLI launcher (`src/launcher.rs`, intercepted from `main.rs` before the framework):
`--port`, `--host`, `--tray`, `--background`, `--launcher` flags; `--background` spawns
`serve` detached with output appended to `storage/logs/server.log` and prints pid/URL; no
arguments in an interactive terminal open a menu (start foreground/background, connect info,
MITM cert status, tray status).

Not done: system tray process,
hook-driven semver (`lefthook.yml` removed with the monorepo). (`scripts/bump-version`,
`proxy:enable`/`proxy:disable`/`proxy:status` CLI commands, and `.github/workflows/deploy.yml`
for `imrnes` payload build + deploy added.)

## Phase 8 — Cutover and post-migration cleanup — not started

Done: README and `docs/ARCHITECTURE.md` rewritten for the Rust single-crate architecture.
Production cutover completed on both `imrnes` (port 2028, GitHub Release binary, legacy DB imported)
and `orange` (GitHub Release binary, 1,152,128 `usageHistory` rows imported).

Added: `legacy:import [source] [--dry-run]` imports legacy SQLite tables (apiKeys,
providerConnections, combos, providerNodes, proxyPools, settings, usageHistory, usageDaily,
requestDetails, security/access events, errorLogs) and legacy JSON files (db.json, usage.json,
disabledModels.json, request-details.json) verified on a synthetic legacy database and real
production `DATA_DIR` on both `imrnes` and `orange`; CLI commands
`serve --port --host --tray`, `connect`, `show`, `xai:video`, `tray [--install]`.

Not done: removing migration baseline files (`docs/migration/*` snapshots).
