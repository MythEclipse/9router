import { randomUUID } from "node:crypto"
import { buildCodebuddyExtraVars, CODEBUDDY_DEFAULT_CACHE_RETENTION } from "./codebuddyIdentity.ts"

/**
 * Request-body shape and error handling shared by both CodeBuddy lanes.
 *
 * CN and intl are the same product on two hosts: same OpenAI-compatible
 * endpoint, same stream-only requirement, same 6004 quota error with a
 * human-readable retry timestamp, same client body. Keeping that in one module
 * is what stops the two executors drifting apart, which is how the intl lane
 * ended up without the body fields the client always sends.
 */

/**
 * The 6004 quota error both gateways answer.
 *
 * The response's `msg` names the exact second the window reopens, and that is
 * the only machine-usable thing in it - without parsing it the caller has to
 * guess a backoff and burns attempts against a closed window. The timestamp
 * usually carries no zone; the gateway is Tencent's, so UTC+8 is the default and
 * an explicit `UTC+hh:mm` overrides it.
 *
 * Returns null when the body is not a 6004, so the caller can fall through to
 * the executor's normal parser.
 */
export function parseCodebuddyError(response, bodyText) {
	if (bodyText) {
		try {
			const data = JSON.parse(bodyText)
			const msg = data?.msg || data?.message || data?.error?.message || ""
			if (data?.code === 6004 || /超出频率限制|frequency limit|限额/i.test(msg)) {
				let resetsAtMs = null
				const match = msg.match(/(\d{4}-\d{2}-\d{2})\s+(\d{2}:\d{2}:\d{2})(?:\s*UTC\+?([0-9:]+))?/i)
				if (match) {
					const dp = match[1]
					const tp = match[2]
					const tz = match[3]
						? match[3].includes(":")
							? match[3].startsWith("+")
								? match[3]
								: `+${match[3]}`
							: `+${match[3].padStart(2, "0")}:00`
						: "+08:00"
					const dt = new Date(`${dp}T${tp}${tz}`)
					if (!Number.isNaN(dt.getTime())) resetsAtMs = dt.getTime()
				}
				return {
					status: 429,
					message: msg || "CodeBuddy frequency limit (6004)",
					resetsAtMs,
				}
			}
		} catch {}
	}
	return null
}

/**
 * Body fields a real CodeBuddy client always sends and 9router never did.
 *
 * Captured from CN CLI 2.190.0 (2026-12-07). Besides `model`, `messages`,
 * `tools`, `stream`, the body carries `stream_options`, `temperature`,
 * `max_tokens`, `cache_retention` and `extra_vars`. The last two matter most:
 * `extra_vars.harnessMetadata` is how the client declares which harness and
 * which step of the turn this is, and `cache_retention` is how it asks for the
 * long prompt cache. A request missing them is a request the client never makes.
 *
 * Values are the client's own defaults, not tuned here:
 *   stream_options  { include_usage: true }  the CLI always asks for usage
 *   temperature     1
 *   max_tokens      24000
 *   cache_retention "long"                   1h cache, the CLI default
 */
export function applyCodebuddyBodyDefaults(body, { cliVersion }) {
	if (!body || typeof body !== "object") return body
	body.stream = true
	if (!body.stream_options) body.stream_options = { include_usage: true }
	if (body.temperature === undefined) body.temperature = 1
	if (body.max_tokens === undefined && body.max_completion_tokens === undefined) {
		body.max_tokens = 24000
	}
	// The CLI pins this per session; an explicit caller value wins.
	if (body.cache_retention === undefined) {
		body.cache_retention = CODEBUDDY_DEFAULT_CACHE_RETENTION
	}
	// Merge rather than overwrite: the client preserves other extra_vars keys.
	const existing = body.extra_vars && typeof body.extra_vars === "object" ? body.extra_vars : {}
	body.extra_vars = {
		...buildCodebuddyExtraVars({
			cliVersion,
			contextWindowId: randomUUID(),
			messages: body.messages,
		}),
		...existing,
	}
	return body
}
