# @asepharyana/9router

High-performance, single-binary AI routing gateway and dashboard — an **enhanced Rust rewrite and fork of [decolua/9router](https://github.com/decolua/9router)** built with [Laravel for Rust](https://laravel.com/rust/docs), Tokio, `mimalloc`, SQLite (WAL), and an Inertia + React dashboard.

Supports **149 providers** behind OpenAI, Claude Messages, OpenAI Responses, and Gemini-compatible APIs, with multi-account OAuth, real-time quota tracking, sequential account rotation, context compression, checkpoints, proxy pools, built-in self-update, and period-filtered usage analytics.

> This npm package is a lightweight launcher that downloads the matching prebuilt release binary (Linux, macOS, and Windows — x64 & ARM64) from [GitHub Releases](https://github.com/MythEclipse/9router/releases) and verifies it against `SHA256SUMS.txt`.

## Why Rust 9router vs. Original JS (`decolua/9router`)

- **No Node.js runtime in production** — native Rust binary with Tokio, `mimalloc`, and bundled SQLite (WAL); zero `node_modules` overhead and zero V8 GC pauses.
- **149 embedded providers & dynamic model catalog** — plus sequential round-robin rotation, persistent fill-first & CodeBuddy tier lockouts, proactive `<5%` quota skipping, and automatic OAuth refresh.
- **Hardened streaming for agentic clients** — pre-commit stream failover, stream watchdog, keepalive heartbeat, early EOF truncation detection, 10-min timeout, 50 MB body limit, and `tool_calls` ↔ Claude SSE translation.
- **Hybrid context compression & checkpoints** — `/v1/compress` and `/v1/checkpoints` + `/v2/checkpoints` APIs (`hybrid` / `llm` / `prune`) alongside RTK token savings.
- **Proxy combos, `wreq-js` relays & VPN rotation** — stateless multi-pool end-to-end failover (`lowest-latency`, `nearest`, `round-robin`, `random`), Cloudflare/Vercel/Netlify relay deployers with **`wreq-js` TLS fingerprint emulation** (letting **OpenCode / OpenCode Free route through Vercel** without `429 FreeUsageLimitError`), **clean header scrubbing**, auto-redeploy, bulk proxy import, and automatic VPN exit rotation (`fastvpnrelay`).
- **Clean fingerprint & prompt hygiene** — OpenCode BoringSSL TLS fingerprint + tool-manifest cloaking, DeepAI Code device fingerprint & session affinity, and automatic stripping of generic agent identity / Hermes help boilerplate from system prompts.
- **All 7 media endpoints, native MITM & Halogen admin panel** — Embeddings, Image, Video, TTS, STT, Web Fetch, Web Search, built-in `tokio-rustls` MITM proxy, scheduled auto-backups, live SSE logs/usage, Audit/Security logs, and drop-in `9router legacy:import` from JS `data.sqlite`.

## Install

```bash
npm install -g @asepharyana/9router
```

Or run directly with `npx`:

```bash
npx @asepharyana/9router
```

### Requirements

- Node.js `>= 18` (only for the npm launcher; standalone installers need no Node.js)
- Linux (`x64` / `arm64`, static musl), macOS (`arm64` / `x64`), or Windows (`x64` / `arm64`)
- `curl` and `tar` available on `PATH` during `postinstall` (PowerShell `Expand-Archive` fallback on Windows)

## Quick Start

```bash
# Start the gateway & dashboard on http://0.0.0.0:20128
9router

# Run database migrations if needed
9router migrate --force

# Optional: import an existing JS decolua/9router SQLite database
9router legacy:import /path/to/data.sqlite

# Check for or install updates
9router update --check
9router update

# Manage API keys, providers, and combos from CLI
9router keys:create --name local
9router providers:list
9router combos:list
```

Open `http://localhost:20128` in your browser. Default first-login password is `INITIAL_PASSWORD` (defaults to `123456`) — change it in **Settings** right after signing in.

## Gateway Endpoints

| Endpoint | Format |
| --- | --- |
| `POST /api/v1/chat/completions` | OpenAI Chat Completions |
| `POST /api/v1/messages` | Anthropic Claude Messages |
| `POST /api/v1/responses` | OpenAI Responses API |
| `POST /api/v1beta/models/{model}:generateContent` | Google Gemini |
| `POST /api/v1beta/models/{model}:streamGenerateContent` | Google Gemini (streaming) |
| `GET /api/v1/models` | Unified model list & aliases |
| `POST /api/v1/embeddings` | Embeddings |
| `POST /api/v1/images/generations` | Image generation |
| `POST /api/v1/audio/speech` · `/audio/transcriptions` | Text-to-speech & transcription |

Authenticate requests with `Authorization: Bearer <key>` or `x-api-key: <key>`. Models can be addressed as `provider/model`, a combo name, or a configured alias.

## Key Features

- **Single SQLite Database** — connections, API keys, combos, usage history, and settings stored under `storage/app` (or `DATA_DIR`).
- **Multi-Provider OAuth & Quota Tracker** — built-in device/PKCE/callback OAuth flows and upstream quota monitoring across supported providers.
- **Account Rotation & Lockouts** — sequential round-robin cursor across accounts, persistent fill-first lockout, and CodeBuddy free vs. paid tier locks.
- **Proxy Combos & `wreq-js` Relays** — HTTP/SOCKS proxy pools with egress IP check, EWMA latency ranking (`lowest-latency`, `nearest`, `round-robin`, `random`), Vercel `wreq-js` TLS fingerprint emulation (enabling OpenCode / OpenCode Free through Vercel), clean relay header scrubbing, auto-redeploying serverless relays, and automatic VPN exit rotation.
- **Usage Analytics** — overview, live SSE stream, charts, leaderboard, error classification, token savings, and latency health with `today` / `24h` / `7d` / `30d` / `60d` / `all` filtering.

## Links

- Source & Documentation: https://github.com/MythEclipse/9router
- Releases: https://github.com/MythEclipse/9router/releases
- Issues: https://github.com/MythEclipse/9router/issues
- Upstream (original): https://github.com/decolua/9router

## License

MIT — see [LICENSE.md](https://github.com/MythEclipse/9router/blob/master/LICENSE.md).
