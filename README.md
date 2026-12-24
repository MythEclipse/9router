# 9router

A local AI routing gateway and dashboard built with [Laravel for Rust](https://laravel.com/rust/docs).

One binary (`9router`) serves the OpenAI/Claude/Responses/Gemini-compatible gateway, the management API, and the Inertia + React dashboard. Provider connections, API keys, combos, usage and settings live in a single SQLite database under `storage/app` (or `DATA_DIR`).

## Quick start

```bash
cp .env.example .env
cargo run                 # serves http://0.0.0.0:20128
npm run build             # rebuild dashboard assets after frontend changes
```

First login uses `INITIAL_PASSWORD` from `.env` (default `123456`). Change it from Settings after logging in.

Create a gateway API key from the dashboard or CLI:

```bash
cargo run -- keys:create --name local
cargo run -- providers:list
cargo run -- combos:list
```

## Gateway endpoints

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

All `/api/*` routes except `/api/health`, `/api/version`, `/api/init`, `/api/auth/*` and `/api/changelog` require the dashboard session cookie. Groups: settings (including history, rollback, export, auto-backup, proxy-test), keys, combos, providers, provider-nodes, proxy-pools, models (alias, custom, disabled, availability, test, catalog-sync), pricing, model-editor, usage, metrics, request-details, security/access events, error logs, tags, backup, notifications, oauth imports, theme, locale, shutdown.

## Layout

- `src/app.rs` — application wiring, migrations, auth, middleware
- `src/routes/` — web (Inertia) and API route tables
- `src/http/handlers/` — request handlers by resource
- `src/services/gateway/` — provider registry (149 providers), format translators, executor/streaming engine
- `src/services/storage/` — SQLite-backed storage (settings, keys, combos, providers, usage, kv, observability)
- `src/auth.rs` — dashboard JWT cookie auth
- `database/migrations/` — schema (22 legacy tables)
- `resources/js/pages/` — Inertia React pages
- `deploy/` — imrnes and orange deployment scripts/units
- `docs/migration/STATUS.md` — migration status and remaining work

## Development

```bash
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
npm run types:check
npm run check
npm run build
```

See `AGENTS.md` and `docs/ARCHITECTURE.md` for conventions and architecture details.
