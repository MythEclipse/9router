# @asepharyana/9router

Self-hosted AI routing gateway and dashboard in a single Rust binary — a **Rust fork of [decolua/9router](https://github.com/decolua/9router)** built with [Laravel for Rust](https://laravel.com/rust/docs) and an Inertia + React dashboard.

Supports **149 providers** behind OpenAI, Claude Messages, OpenAI Responses, and Gemini-compatible APIs, with multi-account OAuth, real-time quota tracking, sequential account rotation, model combos, proxy pools, and period-filtered usage analytics.

> This npm package is a lightweight launcher that downloads the matching prebuilt Linux release binary (`amd64` / `arm64`) from [GitHub Releases](https://github.com/MythEclipse/9router/releases).

## Install

```bash
npm install -g @asepharyana/9router
```

Or run directly with `npx`:

```bash
npx @asepharyana/9router
```

### Requirements

- Node.js `>= 18`
- Linux `x86_64` (`amd64`) or `aarch64` (`arm64`) for automatic binary download (other platforms can build from source or run via Docker)
- `curl` and `tar` available on `PATH` during `postinstall`

## Quick Start

```bash
# Start the gateway & dashboard on http://0.0.0.0:20128
9router

# Run database migrations if needed
9router migrate --force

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
- **Proxy Pools & Latency Routing** — HTTP/SOCKS proxy pools with egress IP check, latency EWMA ranking (`lowest-latency`, `nearest`, `smart`), and automatic VPN exit rotation.
- **Usage Analytics** — overview, live SSE stream, charts, leaderboard, error classification, token savings, and latency health with `today` / `24h` / `7d` / `30d` / `60d` / `all` filtering.

## Links

- Source & Documentation: https://github.com/MythEclipse/9router
- Releases: https://github.com/MythEclipse/9router/releases
- Issues: https://github.com/MythEclipse/9router/issues
- Upstream (original): https://github.com/decolua/9router

## License

MIT — see [LICENSE.md](https://github.com/MythEclipse/9router/blob/master/LICENSE.md).
