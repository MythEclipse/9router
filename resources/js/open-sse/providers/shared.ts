// The Antigravity version and UA builder live in the MITM module: it also owns
// the intercepted-client rewrite, so both layers share one source and cannot drift.
import {
	ANTIGRAVITY_IDE_VERSION,
	buildAntigravityUserAgent,
} from "@/mitm/antigravityIdeVersion"
import { setClaudeCliFallback } from "../utils/claudeCliVersion.ts"

// === OS/Arch helpers (Stainless fingerprint) ===
export function mapStainlessOs() {
	if (typeof navigator !== "undefined") {
		const ua = navigator.userAgent.toLowerCase()
		if (ua.includes("win")) return "Windows"
		if (ua.includes("mac") || ua.includes("iphone") || ua.includes("ipad")) return "MacOS"
	}
	return "Linux"
}

export function mapStainlessArch() {
	if (typeof navigator !== "undefined") {
		const ua = navigator.userAgent.toLowerCase()
		if (ua.includes("arm64") || ua.includes("aarch64")) return "arm64"
		if (ua.includes("ia32") || ua.includes("i686")) return "x86"
	}
	return "x64"
}

// Anthropic API version (single source - reused across claude-format providers/executors)
export const ANTHROPIC_API_VERSION = "2023-06-01"
// Floor version only; the live value comes from npm (utils/claudeCliVersion.js)
// and outbound claude-cli/x.y.z headers are rewritten in proxyAwareFetch.
// Kept level with the installed CLI (2.1.337) so a failed lookup still sends a
// version Anthropic accepts.
export const CLAUDE_CLI_VERSION = "2.1.337"
setClaudeCliFallback(CLAUDE_CLI_VERSION)

// Verbatim from the installed CLI (claude-cli 2.1.337, captured 2026-12-07 on
// POST /v1/messages): the real client sends this exact eight-flag list, in this
// order, for every model. Flags this registry used to add on its own
// (oauth-2025-04-20, prompt-caching-scope-2026-01-05, structured-outputs,
// fast-mode, redact-thinking, token-efficient-tools) never appear on the wire
// from a CLI-authenticated request, and a set that no shipped client emits is
// itself a relay fingerprint.
const ANTHROPIC_BETA_BASE = [
	"claude-code-20250219",
	"interleaved-thinking-2025-05-14",
	"context-management-2025-06-27",
	"per-turn-control-2026-07-01",
	"mid-conversation-tool-changes-2026-07-01",
	"thinking-token-count-2026-05-13",
	"advanced-tool-use-2025-11-20",
	"effort-2025-11-24",
]

// Shared Claude-compatible API headers (reused across claude-format providers)
export const CLAUDE_API_HEADERS = {
	"Anthropic-Version": ANTHROPIC_API_VERSION,
	"Anthropic-Beta": "claude-code-20250219,interleaved-thinking-2025-05-14",
}

// Full Claude CLI fingerprint - required by providers that gate on client identity (e.g. agentrouter).
// Every value below is what claude-cli 2.1.337 puts on POST /v1/messages
// (captured 2026-12-07): beta list = ANTHROPIC_BETA_BASE verbatim, Stainless
// package 0.128.0, runtime node v26.12.1. The previous 0.80.0 / v24.14.0 pair
// and the extra beta flags were stale - no shipped CLI sends them.
export const CLAUDE_CLI_SPOOF_HEADERS = {
	"Anthropic-Version": ANTHROPIC_API_VERSION,
	"Anthropic-Beta": ANTHROPIC_BETA_BASE.join(","),
	"Anthropic-Dangerous-Direct-Browser-Access": "true",
	"User-Agent": `claude-cli/${CLAUDE_CLI_VERSION} (external, sdk-cli)`,
	"X-App": "cli",
	"X-Stainless-Helper-Method": "stream",
	"X-Stainless-Retry-Count": "0",
	"X-Stainless-Runtime-Version": "v26.12.1",
	"X-Stainless-Package-Version": "0.128.0",
	"X-Stainless-Runtime": "node",
	"X-Stainless-Lang": "js",
	"X-Stainless-Arch": mapStainlessArch(),
	"X-Stainless-Os": mapStainlessOs(),
	"X-Stainless-Timeout": "600",
}

// The captured CLI sends one fixed list for every model - opus included (verified
// with `claude --model opus` -> claude-opus-5-5 on 2026-12-07), so there is no
// per-model gating left to do. `advanced-tool-use` and `effort` are already part
// of ANTHROPIC_BETA_BASE, which is why no model branch remains.
export function selectAnthropicBeta() {
	return ANTHROPIC_BETA_BASE.join(",")
}

export function mergeAnthropicBeta(...values) {
	const flags = values
		.flatMap((v) => (typeof v === "string" ? v.split(",") : []))
		.map((f) => f.trim())
		.filter(Boolean)
	return [...new Set(flags)].join(",")
}

// Shared baseUrls
export const KIMI_CODING_BASE_URL = "https://api.kimi.com/coding/v1/messages"

// Default base for dynamic compat providers (openai-compatible-* / anthropic-compatible-*) when user gives no baseUrl
export const OPENAI_COMPAT_BASE = "https://api.openai.com/v1"
export const ANTHROPIC_COMPAT_BASE = "https://api.anthropic.com/v1"

// Official Antigravity Hub Desktop fingerprint captured from macOS arm64.
// Keep this static even when 9router runs on Linux: the provider profile is
// intentionally matching the Hub client, not the server host.
export { ANTIGRAVITY_IDE_VERSION }
export const ANTIGRAVITY_IDE_BASE_URL = "https://daily-cloudcode-pa.googleapis.com"
export const ANTIGRAVITY_IDE_USER_AGENT = buildAntigravityUserAgent(ANTIGRAVITY_IDE_VERSION)

// Antigravity OAuth client credentials (public CLI client - duplicated in usage.js + src/lib/oauth)
export const ANTIGRAVITY_OAUTH_CLIENT = {
	clientId: "1071006060591-tmhssin2h21lcre235vtolojh4g403ep.apps.googleusercontent.com",
	clientSecret: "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",
}
