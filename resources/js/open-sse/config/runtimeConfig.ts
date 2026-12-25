// HTTP status codes
export const HTTP_STATUS = {
	BAD_REQUEST: 400,
	UNAUTHORIZED: 401,
	PAYMENT_REQUIRED: 402,
	FORBIDDEN: 403,
	NOT_FOUND: 404,
	NOT_ACCEPTABLE: 406,
	REQUEST_TIMEOUT: 408,
	RATE_LIMITED: 429,
	// Not an RFC status: the client closed the request before an answer existed. Logged by
	// the engines already, and used where a slot is handed back instead of a real answer.
	CLIENT_CLOSED_REQUEST: 499,
	SERVER_ERROR: 500,
	BAD_GATEWAY: 502,
	SERVICE_UNAVAILABLE: 503,
	GATEWAY_TIMEOUT: 504,
}

// Re-export error config (backward compat)
export { BACKOFF_CONFIG, COOLDOWN_MS, DEFAULT_ERROR_MESSAGES, ERROR_TYPES } from "./errorConfig.ts"

// Cache TTLs (seconds)
export const CACHE_TTL = {
	userInfo: 300, // 5 minutes
	modelAlias: 3600, // 1 hour
}

// Memory management config
export const MEMORY_CONFIG = {
	sessionTtlMs: 2 * 60 * 60 * 1000,
	sessionCleanupIntervalMs: 30 * 60 * 1000,
	dnsCacheTtlMs: 5 * 60 * 1000,
	proxyDispatchersMaxSize: envMs("PROXY_DISPATCHERS_MAX_SIZE", 100),
}

const ENV: Record<string, string | undefined> =
	typeof process !== "undefined" && process.env ? process.env : {}

// Parse a positive integer env override, falling back to a default.
function envMs(name, def) {
	const raw = ENV[name]
	if (raw == null || raw === "") return def
	const n = parseInt(raw, 10)
	return Number.isFinite(n) && n > 0 ? n : def
}

function envNonNegativeMs(name, def) {
	const raw = ENV[name]
	if (raw == null || raw === "") return def
	const n = parseInt(raw, 10)
	return Number.isFinite(n) && n >= 0 ? n : def
}

function envUrl(name, def) {
	const raw = ENV[name]?.trim()
	return raw || def
}

// SearXNG endpoint used by the unauthenticated web-search provider.
// Configure this for a separate Docker service or remote SearXNG instance.
export const SEARXNG_URL = envUrl("SEARXNG_URL", "http://localhost:8888/search")

// Inter-chunk stall timeout (once tokens are flowing). Generous headroom so
// slow reasoning models aren't aborted mid-stream. Env: STREAM_STALL_TIMEOUT_MS.
export const STREAM_STALL_TIMEOUT_MS = envMs("STREAM_STALL_TIMEOUT_MS", 360 * 1000)

// Time-to-first-token timeout (prompt prefill). Env: STREAM_FIRST_CHUNK_TIMEOUT_MS.
export const STREAM_FIRST_CHUNK_TIMEOUT_MS = envMs("STREAM_FIRST_CHUNK_TIMEOUT_MS", 200 * 1000)

// Periodic SSE keepalive comment interval for client-facing streams (0 disables).
export const STREAM_HEARTBEAT_INTERVAL_MS = envNonNegativeMs(
	"STREAM_HEARTBEAT_INTERVAL_MS",
	15 * 1000,
)

// Backpressure stall timeout when a client socket stops draining (0 disables).
export const STREAM_CLIENT_WRITE_TIMEOUT_MS = envNonNegativeMs(
	"STREAM_CLIENT_WRITE_TIMEOUT_MS",
	60 * 1000,
)

// Grace period to keep upstream generation alive after a resumable client disconnects (0 disables).
export const STREAM_DISCONNECT_GRACE_MS = envNonNegativeMs("STREAM_DISCONNECT_GRACE_MS", 30 * 1000)

// How long a completed resumable stream buffer stays available for Last-Event-ID replay.
export const STREAM_RESUME_TTL_MS = envMs("STREAM_RESUME_TTL_MS", 60 * 1000)

// Maximum concurrent resumable stream sessions retained in memory.
export const STREAM_RESUME_MAX_SESSIONS = envMs("STREAM_RESUME_MAX_SESSIONS", 500)

// Max concurrent outbound TCP connections per origin in undici (0 = unlimited).
export const FETCH_MAX_CONNECTIONS_PER_ORIGIN = envNonNegativeMs(
	"FETCH_MAX_CONNECTIONS_PER_ORIGIN",
	0,
)

// Opt-in flag to make all /v1 streaming responses resumable even without X-9Router-Stream-Resume.
export function isAlwaysResumableStreamEnabled() {
	const raw = String(ENV.STREAM_RESUME_ALWAYS ?? "")
		.trim()
		.toLowerCase()
	return raw === "1" || raw === "true" || raw === "yes" || raw === "on"
}

// Combo empty-content failover: how long a 2xx stream may be held while waiting for its first
// content-bearing frame before committing to that model (fail-open on expiry).
// Env: EMPTY_PEEK_DEADLINE_MS.
export const EMPTY_PEEK_DEADLINE_MS = envMs("EMPTY_PEEK_DEADLINE_MS", 45 * 1000)

// Upper bound on one admission hold. A streamed answer keeps its slot until the body ends,
// so the slot normally returns from the stream's `flush`/`cancel` hook; when a client
// disconnects and the runtime drops the body without cancelling it, neither fires and the
// slot is gone for the life of the process. Eight of those leave the gate refusing every
// later request with a 429 that no traffic can clear. This deadline is what guarantees the
// slot comes back. Env: ADMISSION_MAX_HOLD_MS.
export const ADMISSION_MAX_HOLD_MS = envMs("ADMISSION_MAX_HOLD_MS", 15 * 60 * 1000)

// Fetch connect timeout: abort if upstream doesn't return response headers within this duration
export const FETCH_CONNECT_TIMEOUT_MS = envMs("FETCH_CONNECT_TIMEOUT_MS", 60 * 1000)

// Keep-alive socket TTL. Cap it below upstream/edge idle windows (Cloudflare, AWS Global
// Accelerator / NVIDIA NIM) that drop idle sockets without a TCP RST. keepAliveMaxTimeout is
// clamped to the same value so an upstream Keep-Alive header cannot extend it to 600s.
export const DEFAULT_KEEPALIVE_TIMEOUT_MS = 4 * 1000
export const FRESH_RETRY_KEEPALIVE_TIMEOUT_MS = 1
export const FETCH_KEEPALIVE_TIMEOUT_MS = envMs(
	"FETCH_KEEPALIVE_TIMEOUT_MS",
	DEFAULT_KEEPALIVE_TIMEOUT_MS,
)

export function resolveKeepAliveTimeouts() {
	const timeout = envMs("FETCH_KEEPALIVE_TIMEOUT_MS", DEFAULT_KEEPALIVE_TIMEOUT_MS)
	return { keepAliveTimeout: timeout, keepAliveMaxTimeout: timeout }
}

// Escape hatch: FETCH_FRESH_RETRY=off disables the transport-level replay, leaving only the
// executor's own retry path (which still forces a fresh socket). Defaults to on.
export function isFreshSocketReplayEnabled() {
	const raw = String(ENV.FETCH_FRESH_RETRY ?? "")
		.trim()
		.toLowerCase()
	return !(raw === "off" || raw === "0" || raw === "false" || raw === "no")
}

// Dead keep-alive sockets surface as these codes/substrings; DNS, connect-refused and TLS
// failures are excluded so a real unreachable host is never mistaken for a stale socket.
export const STALE_SOCKET_ERROR_CODES = new Set([
	"UND_ERR_SOCKET",
	"ECONNRESET",
	"EPIPE",
	"UND_ERR_HEADERS_TIMEOUT",
])

export const NON_STALE_SOCKET_ERROR_CODES = new Set([
	"ENOTFOUND",
	"EAI_AGAIN",
	"ECONNREFUSED",
	"EHOSTUNREACH",
	"ENETUNREACH",
	"UND_ERR_CONNECT_TIMEOUT",
	"UND_ERR_INVALID_ARG",
])

// Deliberately excludes a bare "fetch failed": with no error code the upstream may already
// hold the request, and replaying it would send (and bill) the same completion twice.
export const STALE_SOCKET_ERROR_SUBSTRINGS = ["other side closed", "socket hang up"]

// Gemini native TTS fetch timeout: abort if Google does not return response headers in time.
export const GEMINI_NATIVE_TTS_FETCH_TIMEOUT_MS = envMs(
	"GEMINI_NATIVE_TTS_FETCH_TIMEOUT_MS",
	45 * 1000,
)

// Default token limits
export const DEFAULT_MAX_TOKENS = 64000
export const DEFAULT_MIN_TOKENS = 32000

export const TOKEN_SAVER_HEADER = "x-9router-token-saver"

// Retry config for 429 responses (legacy - kept for backward compatibility)
export const RETRY_CONFIG = {
	maxAttempts: 2,
	delayMs: 2000,
}

// A successful upstream can still return an empty or malformed document. Retry
// once before exposing a parser error, but never retry after a valid stream has
// started reaching the caller.
export const RESPONSE_PARSE_RETRY_ATTEMPTS = 1

/** One retry slot: attempts plus the wait between them. */
export interface RetryEntry {
	attempts: number
	delayMs: number
}

/** A retry slot may also be written as a bare attempt count (legacy form). */
export type RetryEntryInput = RetryEntry | number

// Default retry config by status code: { attempts, delayMs }
// Backward compat: if value is a number, treated as attempts with RETRY_CONFIG.delayMs
export const DEFAULT_RETRY_CONFIG: Record<number, RetryEntry> = {
	429: { attempts: 0, delayMs: 0 },
	502: { attempts: 3, delayMs: 3000 },
	503: { attempts: 3, delayMs: 2000 },
	504: { attempts: 2, delayMs: 3000 },
}

// Transient proxy-tunnel errors (e.g. local VPN proxy returning 503/ECONNREFUSED
// while rotating or restarting the container) last longer than a single 3x3s
// upstream retry window (~9s). Keep retrying strictly through the proxy — never
// falling back to direct egress — for up to ~24s before giving up.
export const PROXY_TUNNEL_RETRY_CONFIG: RetryEntry = {
	attempts: 8,
	delayMs: 3000,
}

// Normalize a retry entry to { attempts, delayMs }
export function resolveRetryEntry(entry?: RetryEntryInput | null): RetryEntry {
	if (entry == null) return { attempts: 0, delayMs: RETRY_CONFIG.delayMs }
	if (typeof entry === "number") return { attempts: entry, delayMs: RETRY_CONFIG.delayMs }
	return {
		attempts: entry.attempts || 0,
		delayMs: entry.delayMs != null ? entry.delayMs : RETRY_CONFIG.delayMs,
	}
}

// Requests containing these texts will bypass provider
export const SKIP_PATTERNS = ["Please write a 5-10 word title for the following conversation:"]

// Stream size limits (bytes)
function envBytes(name, def) {
	const raw = ENV[name]
	if (raw == null || raw === "") return def
	const n = parseInt(raw, 10)
	return Number.isFinite(n) && n > 0 ? n : def
}

// Maximum total bytes per stream request (prevent DoS)
export const MAX_STREAM_BYTES_PER_REQUEST = envBytes(
	"MAX_STREAM_BYTES_PER_REQUEST",
	100 * 1024 * 1024,
) // 100MB default

// Maximum buffered bytes per resumable stream session (2MB default).
export const STREAM_RESUME_MAX_BYTES_PER_SESSION = envBytes(
	"STREAM_RESUME_MAX_BYTES_PER_SESSION",
	2 * 1024 * 1024,
)

// Maximum JSON body size for non-streaming responses
export const MAX_JSON_BODY_SIZE = envBytes("MAX_JSON_BODY_SIZE", 5 * 1024 * 1024) // 5MB default

// Bounded read-ahead used to tell an SSE body from a JSON one when the upstream
// sent no (or an unrecognised) content type. The prefix is replayed to the caller
// afterwards, so this is a window onto the stream, not a buffer of the answer.
// Env: BODY_SNIFF_BYTES.
export const BODY_SNIFF_BYTES = envBytes("BODY_SNIFF_BYTES", 8 * 1024)

// How long that read-ahead may wait for bytes before the body is given the
// benefit of the doubt and left streaming. Env: BODY_SNIFF_DEADLINE_MS.
export const BODY_SNIFF_DEADLINE_MS = envMs("BODY_SNIFF_DEADLINE_MS", 5 * 1000)

// Longest tool name accepted by Responses-style backends (OpenAI caps at 64;
// these accept 128). Shared by the opencode-family executors and the translator.
export const MAX_TOOL_NAME_LEN = 128
