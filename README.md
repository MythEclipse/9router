# 9router

[![npm version](https://img.shields.io/npm/v/@asepharyana/9router?label=npm)](https://www.npmjs.com/package/@asepharyana/9router)
[![GitHub Release](https://img.shields.io/github/v/release/MythEclipse/9router)](https://github.com/MythEclipse/9router/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE.md)

A self-hosted AI routing gateway and dashboard — a **Rust fork of [decolua/9router](https://github.com/decolua/9router)** built with [Laravel for Rust](https://laravel.com/rust/docs), Inertia v3, React, TypeScript, and Tailwind CSS.

One binary (`9router`) serves the OpenAI, Claude Messages, OpenAI Responses, and Gemini-compatible gateway, the management API, and the full web dashboard. Provider connections, API keys, combos, usage history, and settings live in a single SQLite database under `storage/app` (or `DATA_DIR`).

## Highlights

- **149 providers** with unified `provider/model` addressing, aliases, and cross-format request/response translation.
- **Single-binary deployment** — Rust backend + embedded Inertia/React dashboard, no Node runtime required at runtime.
- **Multi-account OAuth & quota tracker** — device code, PKCE, and callback flows plus live upstream quota monitoring.
- **Sequential account rotation & tier lockouts** — round-robin cursor across accounts, persistent fill-first lockout, and CodeBuddy free/paid model tier locks.
- **Proxy pools & latency-based routing** — proxy health/egress IP probing, EWMA latency ranking (`lowest-latency`, `nearest`, `smart`), and automatic VPN exit rotation.
- **Usage analytics dashboard** — live SSE stream, overview cards, hourly/daily charts, leaderboard, error classification, token savings, and latency health with `Today` / `24h` / `7D` / `30D` / `60D` / `All` filtering.

## Installation

### Option 1: npm launcher (Linux amd64 / arm64)

```bash
npm install -g @asepharyana/9router
9router
```

Or run once without global install:

```bash
npx @asepharyana/9router
```

### Option 2: Prebuilt release archive

Download `9router-linux-amd64.tar.gz` or `9router-linux-arm64.tar.gz` from [GitHub Releases](https://github.com/MythEclipse/9router/releases), extract it, and run:

```bash
./9router migrate --force
./9router
```

### Option 3: Docker

```bash
docker run -d \
  --name 9router \
  -p 20128:20128 \
  -v 9router-data:/var/lib/9router \
  ghcr.io/mytheclipse/9router:latest
```

### Option 4: From source

```bash
cp .env.example .env
cargo run                 # serves http://0.0.0.0:20128
npm run build             # rebuild dashboard assets after frontend changes
```

First login uses `INITIAL_PASSWORD` from `.env` (default `123456`). Change it from **Settings** after logging in.

## CLI Usage

```bash
cargo run -- keys:create --name local
cargo run -- providers:list
cargo run -- combos:list
```

## Gateway Endpoints

| Endpoint | Purpose |
|---|---|
| `POST /api/v1/chat/completions` | OpenAI-compatible chat |
| `POST /api/v1/messages` | Claude Messages-compatible chat |
| `POST /api/v1/messages/count_tokens` | Token estimate |
| `POST /api/v1/responses` | OpenAI Responses-compatible chat |
| `POST /api/v1/responses/compact` | Compact a conversation |
| `GET /api/v1/models`, `GET /api/v1/models/info` | Model listing / catalogue |
| `POST /api/v1/embeddings` | Embeddings passthrough |
| `POST /api/v1/images/generations` | Image generation passthrough |
| `POST /api/v1/audio/speech`, `/audio/transcriptions` | Speech synthesis / transcription |
| `GET /api/v1/audio/voices` | TTS voices |
| `/api/v1/files`, `/api/v1/batches` | File and batch storage |
| `POST /api/v1/search`, `/api/v1/web/fetch` | Web search / fetch helpers |
| `POST /api/v1beta/models/{model}:generateContent` | Gemini-compatible generateContent |
| `POST /api/v1beta/models/{model}:streamGenerateContent` | Gemini-compatible streaming |
| `GET /api/v1beta/models` | Gemini-compatible model list |

Models are addressed as `provider/model`, a combo name, or a model alias configured in Settings. Requests authenticate with `Authorization: Bearer <key>` or `x-api-key: <key>`.

## Management API

All `/api/*` routes except `/api/health`, `/api/version`, `/api/init`, `/api/auth/*` and `/api/changelog` require the dashboard session cookie.

Groups: settings (history, rollback, export, auto-backup, proxy-test), keys, combos, providers, provider-nodes, proxy-pools (including egress check & rotate), models (alias, custom, disabled, availability, test, catalog-sync), pricing, model-editor, usage (period-filtered stats, chart, stream, leaderboard, errors, latency, token-savings, anomalies, sparks), metrics, request-details, security/access events, error logs, tags, backup, notifications, oauth imports, theme, locale, shutdown.

## Project Layout

- `src/app.rs` — application wiring, migrations, auth, middleware
- `src/routes/` — web (Inertia) and API route tables
- `src/http/handlers/` — request handlers by resource
- `src/services/gateway/` — provider registry (149 providers), format translators, executor/streaming engine, account & VPN proxy rotation
- `src/services/oauth/` — provider OAuth flows (device, PKCE, callback, RSA/X25519 handshakes)
- `src/services/quota/` — upstream quota trackers
- `src/services/storage/` — SQLite-backed storage (settings, keys, combos, providers, usage, kv, observability)
- `src/auth.rs` — dashboard JWT cookie auth
- `database/migrations/` — database schema
- `resources/js/` — Inertia React pages and shared UI components
- `npm/` — `@asepharyana/9router` npm launcher package
- `deploy/` — `imrnes` and `orange` deployment scripts/units

## Development

```bash
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
npm run build
```

See [AGENTS.md](AGENTS.md) and [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for conventions and architecture details.

## Links

- npm Package: https://www.npmjs.com/package/@asepharyana/9router
- Releases: https://github.com/MythEclipse/9router/releases
- Upstream (original): https://github.com/decolua/9router

## License

MIT — see [LICENSE.md](LICENSE.md).
