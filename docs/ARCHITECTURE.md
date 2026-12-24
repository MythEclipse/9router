# 9Router Architecture (Laravel for Rust)

9Router is a single-crate Laravel for Rust application that serves an AI routing gateway, a management API, and an Inertia + React dashboard from one binary (`9router`).

## Runtime topology

- One process (`src/main.rs`) starts the HTTP server on `PORT`/`SERVER_PORT` (default `20128`), `SERVER_HOST` (default `0.0.0.0`).
- SQLite database at `DATABASE_URL` or `storage/app/9router.sqlite` (WAL, busy timeout 5s), with `DATA_DIR` honoured for legacy deployment paths.
- Dashboard assets are built by Vite+ into `public/build` and served by the Rust server; Inertia renders `resources/views/app.html` with React pages from `resources/js/pages`.
- Background work (migrations, queue worker) runs through the same binary (`9router migrate --force`, `queue:work`).

## Modules

- `src/app.rs` — application configuration, migrations, session/auth wiring, middleware stack, Inertia shared props.
- `src/routes/{web,api,channels}.rs` — route tables. Web routes return Inertia pages; API routes implement `/api/*`, `/api/v1/*`, `/api/v1beta/*`.
- `src/http/handlers/*` — resource handlers (`auth`, `settings`, `keys`, `combos`, `providers`, `provider_nodes`, `proxy_pools`, `models`, `usage`, `observability`, `admin`, `v1`, `v1_compat`, `health`, `changelog`, `dashboard`).
- `src/services/gateway/` — gateway engine:
  - `providers/registry.json` + `providers/mod.rs` — embedded 149-provider registry (aliases, base URLs, formats, model catalogues, pricing).
  - `translator.rs` — OpenAI ↔ Claude ↔ Gemini ↔ Responses request/response and SSE frame translation.
  - `chat.rs` — model resolution (provider/model, combo, alias), connection selection, upstream auth, non-stream and SSE streaming execution, usage accounting, passthrough for embeddings/images/audio.
- `src/services/storage/*` — SQLite access layer: settings (with history/rollback), api keys, combos, provider connections, provider nodes, proxy pools, usage, observability, kv.
- `src/auth.rs` — dashboard auth: HS256 JWT `auth_token` cookie, `INITIAL_PASSWORD`/bcrypt, `REQUIRE_LOGIN` toggle, API-key login.
- `src/console/*` — CLI commands (`keys:create`, `keys:list`, `providers:list`, `combos:list`, `inspire`, `route:list`).

## Persistence

A single idempotent migration (`database/migrations/2026_12_24_000001_create_9router_schema.rs`) creates the 22 legacy tables: `_meta`, `settings`, `providerConnections`, `providerNodes`, `proxyPools`, `apiKeys`, `combos`, `kv`, `usageHistory`, `usageDaily`, `usagePending`, `securityEvents`, `accessEvents`, `requestDetails`, `errorLogs`, `api_keys`, `activity`, `user`, `session`, `account`, `verification`, `idempotency_keys`. JSON payloads live in `data`/`value` columns to preserve wire shapes from the TypeScript implementation.

## Request flow (gateway)

1. Client calls `/api/v1/chat/completions` (or messages/responses/v1beta) with an API key.
2. `chat::authorize` validates the key against `apiKeys`.
3. `resolve_candidates` expands combo names and `modelAliases`, then resolves `provider/model` against the registry or configured connections.
4. `build_upstream` selects an active connection (priority order), applies auth headers/base URL, and chooses upstream format (OpenAI, Claude, Gemini).
5. `build_upstream_body` translates the client body to the upstream format; streaming requests are transformed line-by-line through `transform_line` into the client format (OpenAI SSE, Claude events, Responses events, Gemini frames).
6. Usage is recorded to `usageHistory`/`usageDaily` and key counters; responses return to the client in the original format.

## Deployment

- `Dockerfile` — multi-stage build producing a slim runtime image with the binary and built assets; data volume for SQLite.
- `.github/workflows/ci.yml` — SQLite-backed Rust fmt/clippy/test plus frontend typecheck/check/build.
- `.github/workflows/image.yml` — GHCR image build on master.
- `.github/workflows/release.yml` — tagged releases for linux amd64/arm64 binaries and npm wrapper publish.
- `deploy/imrnes/deploy.sh` + `deploy/imrnes/9router.service` — native binary releases with migrate step, health checks, rollback.
- `deploy/orange/launcher.sh` — launcher for the orange host.
- `npm/` — npm wrapper that downloads the matching GitHub release binary.

## Known gaps

Tracked in `docs/migration/STATUS.md`: provider-specific executors, full translator matrix, OAuth interactive flows, quota/RPM/TPM enforcement, remaining dashboard pages, tray/MITM.
