# 9router (Rust)

**High-performance, single-binary AI routing gateway & dashboard — an enhanced Rust rewrite and fork of [decolua/9router](https://github.com/decolua/9router).**

Connect Claude Code, Codex, Cursor, Cline, GitHub Copilot, Antigravity, OpenCode, and any OpenAI/Claude/Gemini client to **149 providers** with cross-format translation, multi-account rotation, auto-fallback, RTK token saving, context compression, checkpoints, proxy pools, and a built-in web dashboard — with **zero Node.js runtime required**.

[![npm version](https://img.shields.io/npm/v/@asepharyana/9router?label=npm)](https://www.npmjs.com/package/@asepharyana/9router)
[![GitHub Release](https://img.shields.io/github/v/release/MythEclipse/9router)](https://github.com/MythEclipse/9router/releases)
[![GHCR](https://img.shields.io/badge/GHCR-mytheclipse%2F9router-blue?logo=github)](https://github.com/MythEclipse/9router/pkgs/container/9router)
[![Rust](https://img.shields.io/badge/built%20with-Rust-orange?logo=rust)](https://www.rust-lang.org)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE.md)

Built with [Laravel for Rust](https://laravel.com/rust/docs), Tokio, `mimalloc`, SQLite (WAL), and an Inertia v3 + React + TypeScript + Tailwind CSS dashboard. Provider connections, API keys, combos, usage history, and settings live in a single SQLite database under `storage/app` (or `DATA_DIR` / `~/.9router`).

## Why Rust 9router vs. Original JS (`decolua/9router`)

| Aspect | This Repo (`MythEclipse/9router` — Rust) | Upstream ([`decolua/9router`](https://github.com/decolua/9router) — JS/Next.js) |
|---|---|---|
| **Runtime & Performance** | Native Rust binary (`Laravel for Rust` + `Tokio` + `mimalloc` + bundled SQLite WAL); multi-threaded async I/O, zero V8 GC pauses, no Node.js or `node_modules` in production | Node.js 20/22 + Next.js 16 server; requires Node runtime and documents a 2 GB swapfile to build for production |
| **Providers & Dynamic Model Catalog** | **149 embedded providers** + dynamic cached live model catalog (e.g. 38 live DeepAI Code models with 50k context guard, CodeBuddy CLI 2.192.0, Kiro EventStream + quota fetcher, Codex Responses, Antigravity, Vertex AI, Ollama NDJSON, OpenCode Free) | 40+ providers |
| **Account Rotation & Proactive Quota Guards** | Sequential round-robin rotation cursor, persistent fill-first lockout, proactive `<5%` remaining-quota provider skipping, CodeBuddy free/paid tier locks, automatic OAuth refresh on expiry/401, and transient retry without leaking rate limits into error logs | Basic auto-fallback & round-robin |
| **Streaming Hardening for Agentic Clients** | Pre-commit stream failover (catches empty/failed opening chunks and HTTP-200 SSE error envelopes before committing headers), early EOF truncation detection, stream watchdog + keepalive heartbeat + idle guard, 10-minute timeout & 50 MB body limits, bidirectional streaming `tool_calls` ↔ Claude SSE translation, reasoning effort normalization, and non-streaming `max_tokens` clamping (`65536`) | Standard SSE streaming |
| **Hybrid Context Compression & v1/v2 Checkpoints** | RTK token saver plus `/v1/compress` (`/v1/context/compress`) and `/v1/checkpoints` + `/v2/checkpoints` APIs with `hybrid` / `llm` / `prune` strategies, tool-call/result pair preservation across OpenAI/Claude/Responses/Gemini, and reusable session checkpoints | RTK token saver |
| **Proxy Combos, Serverless Relays & VPN Rotation** | Named **Proxy Combos** with stateless multi-pool end-to-end failover (`RelayClient` across chat, media, OAuth, quota), latency-aware routing (`lowest-latency`, `nearest`, `round-robin`, `random` with egress IP probing & EWMA latency), bulk proxy import jobs, serverless relay deployers (Cloudflare Workers, Vercel with **`wreq-js` TLS fingerprint emulation so OpenCode/OpenCode Free can route through Vercel**, Netlify) with **clean header scrubbing** + saved deploy keys + live UI progress + 5-min auto-redeploy, and automatic VPN exit rotation (`fastvpnrelay`) | Basic outbound proxy |
| **All 7 Media Provider Endpoints** | Embeddings, Image, Video (generate/edit/extend), TTS (`/audio/speech`, `/audio/voices` incl. ElevenLabs/Deepgram/Inworld/MiniMax), STT (`/audio/transcriptions`), Web Fetch, and Web Search + SystemOne and compliant randomized model probing | Core chat / partial media |
| **Halogen Admin Panel, Observability & Auto-Backup** | Multi-user Halogen + Inertia v3 + React dashboard with live SSE streams (usage & console logs), period-filtered analytics (`Today`/`24h`/`7D`/`30D`/`60D`/`All`) with cached-token & combo attribution, Audit Log with action filtering, Security & Access Events, Error Logs, Diagnostics, Settings history/rollback, scheduled Telegram/GitHub/local auto-backups, EN/ID i18n switcher, and Changelog modal | Next.js dashboard |
| **Security Hardening** | `aws-lc-rs` cryptography, SSRF guards, dynamic `TRUSTED_HOSTS` & `TRUSTED_PROXIES`, per-API-key `allowedEndpoints` & `allowedModels` enforcement, hardened OAuth/relay/MITM flows, and zero CodeQL alerts | Standard auth |
| **Native MITM Proxy, CLI Launcher & Tray** | Built-in Rust TLS interception proxy (`tokio-rustls`) with root CA & per-host certificate management, interactive CLI launcher menu + `--background` daemon mode, desktop tray autostart (`9router tray --install`), and drop-in `9router legacy:import` from JS `data.sqlite` | External/manual process management |
| **Cross-Platform Releases & Self-Update** | **9 prebuilt targets** (Linux x64/arm64 glibc & static musl, macOS arm64/x64/universal, Windows x64/arm64) + multi-arch GHCR Docker + cross-platform npm, one-line `install.sh` / `install.ps1` with `--service` / `-RegisterTask`, `SHA256SUMS.txt` + GitHub SLSA provenance attestations, and native `9router update` CLI + dashboard **Update & Restart** | External `npm i -g` update |

## What's New in This Rust Fork

### Gateway & Streaming Reliability
- **Pre-commit stream failover** catches empty opening chunks, failed first frames, and HTTP-200 SSE error envelopes before sending headers to the client.
- **Stream watchdog, keepalive heartbeat, and early EOF detection** prevent hung or silently truncated responses for long-running agentic clients (10-minute request timeout, 50 MB body limit).
- **Bidirectional protocol translation** across OpenAI Chat, Claude Messages, OpenAI Responses, Gemini `v1beta`, and Ollama NDJSON — including streaming `tool_calls` ↔ Claude SSE blocks, reasoning effort normalization, and non-streaming `max_tokens` clamping (`65536`).

### Context Compression & Checkpoints
- **RTK token saver** for oversized tool outputs before format translation.
- **Hybrid context compression** (`POST /v1/compress`, `POST /v1/context/compress`) with `hybrid` / `llm` / `prune` strategies, system/developer prompt preservation, `keep_recent`, `max_tool_chars=4000`, and tool-call/tool-result pair preservation across OpenAI, Claude, Responses, and Gemini.
- **Checkpoint API (v1 & v2)** (`GET/POST/DELETE /api/v1/checkpoints`, `/api/v2/checkpoints`) to persist, list, filter by session, and reuse compressed conversation snapshots.

### Proxy Combos, Serverless Relays & VPN Rotation
- **Proxy Combos** with stateless multi-pool end-to-end failover via `RelayClient` across chat, media, OAuth, and quota requests.
- **Latency-aware routing** supporting `lowest-latency`, `nearest`, `round-robin`, and `random` strategies with egress IP probing and EWMA latency tracking.
- **Serverless relay deployers** for Cloudflare Workers, Vercel, and Netlify with saved deploy keys, live deploy/redeploy UI progress, and automatic 5-minute background redeploy when outdated.
- **Vercel `wreq-js` TLS fingerprint emulation & clean relay header scrubbing**: Vercel relays default to native `wreq-js` with a custom cipher list (with a toggleable lighter `https` hop for IP-only rotation), so **OpenCode (including OpenCode Free) can route directly through Vercel serverless relays** without failing upstream TLS fingerprint checks (`429 FreeUsageLimitError`). All relays also strip CDN/proxy leakage headers (`x-vercel-*`, `x-forwarded-*`, `x-real-ip`, `x-nf-*`, `cf-*`, `forwarded`, `x-relay-*`, `x-invocation-id`) and verify requests with timing-safe `x-relay-secret`.
- **Clean fingerprint & prompt hygiene**: OpenCode BoringSSL TLS fingerprint + tool-manifest cloaking, DeepAI Code device fingerprint & session affinity headers, and automatic stripping of generic agent identity / Hermes help boilerplate from system prompts.
- **Bulk proxy import jobs** and **automatic VPN exit rotation** (`fastvpnrelay`) scoped safely away from account-level errors.

### Providers, Quota Controls & Media
- **149 embedded providers** with dynamic cached live model catalog (including DeepAI Code 38-model sync & 50k context guard, CodeBuddy CLI 2.192.0, Kiro EventStream + quota fetcher, Codex Responses, Antigravity, Vertex AI, and OpenCode Free).
- **Proactive quota guards** with sequential round-robin rotation, persistent fill-first lockout, `<5%` remaining-quota skipping, CodeBuddy free/paid tier locks, and automatic OAuth refresh on expiry or HTTP 401.
- **All 7 media provider endpoints**: Embeddings, Image, Video (generate/edit/extend), TTS (`/audio/speech`, `/audio/voices` incl. ElevenLabs/Deepgram/Inworld/MiniMax), STT (`/audio/transcriptions`), Web Fetch, Web Search, plus SystemOne.

### Security & Admin Dashboard
- **Halogen + Inertia v3 + React dashboard** with multi-user management, live SSE streams (usage & console logs), period-filtered analytics (`Today`/`24h`/`7D`/`30D`/`60D`/`All`) with cached-token & combo attribution, Audit Log with action filtering, Security & Access Events, Error Logs, Diagnostics, Settings history/rollback, scheduled Telegram/GitHub/local auto-backups, EN/ID i18n switcher, and Changelog modal.
- **Security hardening**: `aws-lc-rs` cryptography, SSRF guards, dynamic `TRUSTED_HOSTS` / `TRUSTED_PROXIES`, per-API-key `allowedEndpoints` & `allowedModels` enforcement, hardened OAuth/relay/MITM flows, and zero CodeQL alerts.

### Native Operations & Self-Update
- **Built-in native MITM proxy** (`tokio-rustls`) with root CA and per-host certificate management.
- **Interactive CLI launcher & daemon mode** (`--background`), desktop tray autostart (`9router tray --install`), and drop-in `9router legacy:import` from JS `data.sqlite`.
- **Cross-platform self-update** via `9router update` (`--check`, `--force`, `--version`, `--json`), startup check, or one-click dashboard **Update & Restart** with SHA-256 verification and atomic bundle swap.

## Installation

### Option 1: One-Line Cross-Platform Install (Prebuilt Binaries)

The installer scripts auto-detect your OS, CPU architecture, macOS Rosetta 2, and Linux `glibc` vs static `musl`, verify SHA-256 checksums against `SHA256SUMS.txt`, install the bundle (`9router`, `public/`, `CHANGELOG.md`), and update `PATH`.

**Linux / macOS / Raspberry Pi (64-bit) / WSL:**
```sh
curl -fsSL https://raw.githubusercontent.com/MythEclipse/9router/master/scripts/install.sh | sh
```

With options (pin version, custom dir, macOS universal, or systemd/launchd service):
```sh
curl -fsSL https://raw.githubusercontent.com/MythEclipse/9router/master/scripts/install.sh \
  | sh -s -- --version v38.22.7 --dir /usr/local/bin --service
```

**Windows (PowerShell 5.1 & 7+ — x64 & ARM64):**
```powershell
irm https://raw.githubusercontent.com/MythEclipse/9router/master/scripts/install.ps1 | iex
```

With options (pin version, custom dir, or logon Scheduled Task):
```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/MythEclipse/9router/master/scripts/install.ps1))) -Version v38.22.7 -RegisterTask
```

**Uninstall** (preserves `~/.9router` / `%APPDATA%\9router` unless `--purge-data` / `-PurgeData` is passed):
```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/MythEclipse/9router/master/scripts/uninstall.sh | sh
```
```powershell
# Windows
irm https://raw.githubusercontent.com/MythEclipse/9router/master/scripts/uninstall.ps1 | iex
```

### Supported Cross-Platform Release Targets

Every `v*` tag push publishes signed, SHA-256-verified archives for **9 targets** plus a **multi-arch GHCR Docker image**:

| Platform / Device | Target Triple | Format |
|---|---|---|
| Linux x86_64 (glibc ≥ 2.35) | `x86_64-unknown-linux-gnu` | `.tar.gz` |
| Linux x86_64 (static musl — Alpine / legacy glibc) | `x86_64-unknown-linux-musl` | `.tar.gz` |
| Linux ARM64 (RPi 4/5 64-bit, Graviton, Oracle ARM) | `aarch64-unknown-linux-gnu` | `.tar.gz` |
| Linux ARM64 (static musl — Alpine ARM64, NAS/routers) | `aarch64-unknown-linux-musl` | `.tar.gz` |
| macOS Apple Silicon (M1–M4) | `aarch64-apple-darwin` | `.tar.gz` |
| macOS Intel (x86_64) | `x86_64-apple-darwin` | `.tar.gz` |
| macOS Universal (Apple Silicon + Intel via `lipo`) | `universal-apple-darwin` | `.tar.gz` |
| Windows x86_64 (MSVC) | `x86_64-pc-windows-msvc` | `.zip` |
| Windows ARM64 (Snapdragon X / Surface ARM — MSVC) | `aarch64-pc-windows-msvc` | `.zip` |
| Docker OCI Container (`ghcr.io/mytheclipse/9router`) | `linux/amd64`, `linux/arm64` | Multi-arch image |

All release archives are verified against `SHA256SUMS.txt` and signed with GitHub build provenance attestations.

### Option 2: npm launcher (Linux / macOS / Windows)

```bash
npm install -g @asepharyana/9router
9router
```

Or run once without global install:

```bash
npx @asepharyana/9router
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

### Migrating from JS `decolua/9router`

Import your existing Node.js `9router` SQLite database (`providerConnections`, `providerNodes`, `proxyPools`, `apiKeys`, `combos`, `settings`, `usageHistory`, `usageDaily`, `requestDetails`, `securityEvents`, `accessEvents`, `errorLogs`):

```bash
9router migrate --force
9router legacy:import /path/to/data.sqlite
```

## Self-Update & CLI Usage

```bash
# Check for a newer release without installing
9router update --check
9router update --check --json

# Download, verify SHA-256, and install the latest release (binary + public/ + CHANGELOG.md)
9router update
9router update --force
9router update --version v38.22.7

# Version and server startup flags
9router --version
9router serve --host 127.0.0.1 --port 20128 --skip-update

# Resource management commands
9router keys:create --name local
9router providers:list
9router combos:list
```

Update-related environment variables:

| Variable | Purpose |
|---|---|
| `NINEROUTER_DISABLE_UPDATE_CHECK=1` | Disable automatic startup and dashboard update checks |
| `NINEROUTER_SKIP_UPDATE_CHECK=1` | Alias for `NINEROUTER_DISABLE_UPDATE_CHECK=1` |
| `NINEROUTER_REPO` | Override GitHub repo for checks/updates (default `MythEclipse/9router`) |
| `NINEROUTER_TARGET` | Override release target triple |
| `NINEROUTER_NO_RELAUNCH=1` | Skip auto-relaunch after `POST /api/version/update` |

For Docker deployments, pull the new image and recreate the container with the same data volume.

## Gateway Endpoints

| Endpoint | Purpose |
|---|---|
| `POST /api/v1/chat/completions` | OpenAI-compatible chat |
| `POST /api/v1/messages` | Claude Messages-compatible chat |
| `POST /api/v1/messages/count_tokens` | Token estimate |
| `POST /api/v1/responses` | OpenAI Responses-compatible chat |
| `POST /api/v1/responses/compact` | Compact a conversation |
| `POST /api/v1/compress`, `/api/v1/context/compress` | Context compression |
| `GET/POST/DELETE /api/v1/checkpoints`, `/api/v2/checkpoints` | Save, list, restore, and delete conversation checkpoints |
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

Groups: version/update (`GET /api/version`, `GET /api/version/check`, `POST /api/version/update`), settings (history, rollback, export, auto-backup, proxy-test), keys, combos, providers, provider-nodes, proxy-pools (including egress check & rotate), models (alias, custom, disabled, availability, test, catalog-sync), pricing, model-editor, usage (period-filtered stats, chart, stream, leaderboard, errors, latency, token-savings, anomalies, sparks), metrics, request-details, security/access events, error logs, tags, backup, notifications, oauth imports, theme, locale, shutdown.

## Project Layout

- `src/app.rs` — application wiring, migrations, auth, middleware
- `src/routes/` — web (Inertia) and API route tables
- `src/http/handlers/` — request handlers by resource
- `src/console/` — CLI commands (`serve`, `update`, `keys`, `providers`, `combos`, etc.)
- `src/services/update.rs` — GitHub Releases self-update, SHA-256 verification, atomic bundle swap
- `src/services/gateway/` — provider registry (149 providers), format translators, executor/streaming engine, account & VPN proxy rotation
- `src/services/oauth/` — provider OAuth flows (device, PKCE, callback, RSA/X25519 handshakes)
- `src/services/quota/` — upstream quota trackers
- `src/services/storage/` — SQLite-backed storage (settings, keys, combos, providers, usage, kv, observability)
- `scripts/` — cross-platform `install.sh`, `install.ps1`, `uninstall.sh`, `uninstall.ps1`, `release-version.mjs`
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
