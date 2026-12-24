/**
 * OpenCode client identity - one source of truth.
 *
 * The free-tier gate on opencode.ai admits a request only when it looks like the
 * shipping CLI: the same User-Agent shape, the same session header, the same
 * `read` tool declaration, and no tool name containing "terminal". Each of those
 * was learned from live probes and reverse engineering; keeping them in one
 * module is what stops the four call sites (two executors, two registry entries)
 * from drifting apart, which is how a stale UA turned into a relay 429 before.
 *
 * Version source: the @opencode/cli npm package. v2.6.6 (2026-12-20) is the
 * current release; `strings` on it shows the UA it builds is
 * `opencode/<channel>/<version>/<cli>`.
 */

/** Channel the binary reports in its own UA. */
export const OPENCODE_CHANNEL = "latest"

/** Version we advertise. Move this when a newer CLI ships. */
export const OPENCODE_VERSION = "2.6.6"

/** Client name segment of the UA; pairs with the `x-opencode-client` header. */
export const OPENCODE_CLIENT = "cli"

/** Verbatim UA the CLI sends: `opencode/<channel>/<version>/<client>`. */
export const OPENCODE_UA = `opencode/${OPENCODE_CHANNEL}/${OPENCODE_VERSION}/${OPENCODE_CLIENT}`

/**
 * Oldest downstream UA we forward untouched. A client older than the CLI we
 * mimic is treated as a relay, so the floor tracks the version above instead of
 * being a second constant that can drift.
 */
export const OPENCODE_MIN_VERSION = OPENCODE_VERSION

/** Session header the CLI sends; the value is `ses_<12 hex><14 base62>`. */
export const OPENCODE_SESSION_HEADER = "x-opencode-session"

/** Shape of a session id the gate accepts. */
export const OPENCODE_SESSION_RE = /^ses_[0-9a-f]{12}[0-9A-Za-z]{14}$/

/**
 * Tools the free-tier gate requires to be declared. Live probes 2026-12-07:
 * `read` alone is enough, every other member of the CLI manifest is optional,
 * and a body with no tools at all is 429. Names must match the CLI exactly -
 * `bash` is not a tool the CLI has (it ships `shell`).
 */
export const OPENCODE_REQUIRED_TOOLS = ["read"]

/** Parse the version out of a 2.x or legacy 1.17+ UA. Null when unparseable. */
export function parseOpencodeVersion(ua: string | null | undefined): string | null {
	const value = String(ua || "")
	// 2.x: "opencode/<channel>/<version>/<client>"
	const channel = value.match(/^opencode\/[a-z]+\/(\d+\.\d+\.\d+)\/[a-z]+$/i)
	if (channel) return channel[1]
	// 1.17+: "opencode/<version> ai-sdk/provider-utils/<v> runtime/bun/<v>"
	const legacy = value.match(/^opencode\/(\d+\.\d+\.\d+) ai-sdk\/provider-utils\//i)
	return legacy ? legacy[1] : null
}

/** Compare two dotted numeric versions; negative when a < b. */
export function compareOpencodeVersion(a: string, b: string): number {
	const pa = a.split(".").map(Number)
	const pb = b.split(".").map(Number)
	for (let i = 0; i < 3; i++) {
		if ((pa[i] || 0) !== (pb[i] || 0)) return (pa[i] || 0) - (pb[i] || 0)
	}
	return 0
}

/**
 * True when a downstream UA is a current-enough OpenCode client and can be
 * forwarded as-is. Anything else is replaced with {@link OPENCODE_UA}.
 */
export function hasValidOpencodeVersion(ua: string | null | undefined): boolean {
	const version = parseOpencodeVersion(ua)
	if (!version) return false
	return compareOpencodeVersion(version, OPENCODE_MIN_VERSION) >= 0
}
