import { randomUUID } from "node:crypto"
import { gzipSync } from "node:zlib"
import { readCodebuddyVendorModel } from "9router-api/domain/codebuddy-vendor-catalogue"
import { CODEBUDDY_FREQUENCY_LIMIT_PATTERN } from "../config/errorConfig.ts"
import { getCapabilitiesForModel } from "../providers/capabilities.ts"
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
	if (!bodyText || typeof bodyText !== "string") return null

	// The gateway has answered this error in three shapes: a JSON object, a bare
	// sentence, and an SSE `data:` frame carrying either. parseError receives the
	// raw upstream body, so all three must be unwrapped here — otherwise the
	// caller falls back to a guessed backoff instead of the reset instant the
	// response actually gave us.
	let msg = ""
	let code: unknown
	let sawObject = false
	const extract = (data: unknown) => {
		if (!data || typeof data !== "object") return
		sawObject = true
		const obj = data as Record<string, unknown>
		if (obj.code !== undefined) code = obj.code
		const candidate =
			obj.msg ??
			obj.message ??
			(obj.error as Record<string, unknown> | undefined)?.message ??
			obj.error
		if (typeof candidate === "string") msg = candidate
	}
	const parseJson = (text: string) => {
		try {
			return JSON.parse(text)
		} catch {
			return null
		}
	}

	const direct = parseJson(bodyText)
	if (direct) extract(direct)

	if (!msg && !sawObject) {
		for (const line of bodyText.split(/\r?\n/)) {
			const trimmed = line.trim()
			if (!trimmed.startsWith("data:")) continue
			const payload = trimmed.slice(5).trim()
			if (!payload) continue
			const parsed = parseJson(payload)
			if (parsed) extract(parsed)
			else if (!msg) msg = payload
		}
	}

	if (!msg && !sawObject) msg = bodyText.trim()
	// A body can already carry the client-facing `[429]: ` prefix when it is
	// re-fed through the router; do not let formatProviderError stack a second.
	msg = msg.replace(/^\[\d+\]:\s*/, "")

	// CodeBuddy CLI ServerErrorCode sets:
	// - CraftRateLimit / TPS / TPM / TPH / TPD / RPS / RPM / RPH / RPD (6000..6008),
	//   RateLimitError (14003), WebSearchRateLimit (15001) -> 429
	// - UsageLimitExceeded* (14001, 14012..14014, 14018..14024) -> 429
	// - License/Activation auth errors (14015, 14016, 14017) -> 403
	const RATE_LIMIT_CODES = new Set([
		6000, 6001, 6002, 6003, 6004, 6005, 6006, 6007, 6008, 14003, 15001, 14001, 14012, 14013, 14014,
		14018, 14019, 14022, 14023, 14024,
	])
	const AUTH_LIMIT_CODES = new Set([14015, 14016, 14017])
	const numericCode = typeof code === "number" ? code : Number(code)

	if (Number.isFinite(numericCode) && AUTH_LIMIT_CODES.has(numericCode)) {
		return {
			status: 403,
			message: msg || `CodeBuddy account/license error (${numericCode})`,
			resetsAtMs: null,
		}
	}

	const isRateOrQuotaCode = Number.isFinite(numericCode) && RATE_LIMIT_CODES.has(numericCode)
	if (!isRateOrQuotaCode && !CODEBUDDY_FREQUENCY_LIMIT_PATTERN.test(msg)) return null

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
const STRIPPED_SCHEMA_KEYS = new Set(["$schema", "exclusiveMinimum", "exclusiveMaximum"])

function stripJsonSchemaMeta(node: unknown): unknown {
	if (Array.isArray(node)) return node.map(stripJsonSchemaMeta)
	if (!node || typeof node !== "object") return node
	const obj = node as Record<string, unknown>
	const out: Record<string, unknown> = {}
	for (const key of Object.keys(obj)) {
		if (STRIPPED_SCHEMA_KEYS.has(key)) continue
		out[key] = stripJsonSchemaMeta(obj[key])
	}
	if (out.type === "object" && (out.properties === undefined || out.properties === null)) {
		out.properties = {}
	}
	return out
}

function flattenTextBlocks(content: unknown): string {
	if (typeof content === "string") return content
	if (Array.isArray(content)) {
		return content
			.filter((p) => p?.type === "text" && typeof p.text === "string")
			.map((p) => p.text)
			.join("\n")
	}
	return ""
}

const ALLOWED_MESSAGE_FIELDS = new Set([
	"role",
	"content",
	"name",
	"tool_calls",
	"tool_call_id",
	"refusal",
	"audio",
	"function_call",
	"reasoning",
	"reasoning_content",
	"extra_fields",
])

const ALLOWED_CONTENT_PART_FIELDS = new Set(["type", "text"])
const GIF_URL_PATTERN = /^data:image\/gif\b|\.gif(?:[?#]|$)/i
const GIF_OMITTED_PLACEHOLDER = "[GIF omitted: model does not accept image/gif input]"

function stripNonStandardFields(msg: Record<string, unknown>): Record<string, unknown> {
	const cleaned: Record<string, unknown> = {}
	for (const key of Object.keys(msg)) {
		if (ALLOWED_MESSAGE_FIELDS.has(key)) {
			cleaned[key] = msg[key]
		}
	}
	return cleaned
}

function sanitizeUserContentBlocks(blocks: unknown[]): Array<Record<string, unknown>> {
	const sanitized: Array<Record<string, unknown>> = []
	for (const part of blocks) {
		if (!part || typeof part !== "object") continue
		const p = part as Record<string, unknown>
		const partType = typeof p.type === "string" ? p.type : undefined
		if (partType === "text") {
			sanitized.push({
				type: "text",
				text: typeof p.text === "string" ? p.text : String(p.text ?? ""),
			})
		} else if (partType === "image_url") {
			const imgObj = p.image_url as Record<string, unknown> | undefined
			const url = typeof imgObj?.url === "string" ? imgObj.url : ""
			if (url && GIF_URL_PATTERN.test(url)) {
				sanitized.push({ type: "text", text: GIF_OMITTED_PLACEHOLDER })
			} else {
				sanitized.push({ type: "image_url", image_url: p.image_url })
			}
		} else if (partType) {
			const kept: Record<string, unknown> = {}
			for (const key of Object.keys(p)) {
				if (ALLOWED_CONTENT_PART_FIELDS.has(key) || key === partType) {
					kept[key] = p[key]
				}
			}
			sanitized.push(kept)
		}
	}
	const nonEmpty = sanitized.filter((p) => p.type !== "text" || String(p.text).length > 0)
	if (nonEmpty.length > 0) return nonEmpty
	return [{ type: "text", text: "" }]
}

function normalizeToolCalls(toolCalls: unknown): Array<Record<string, unknown>> | undefined {
	if (!Array.isArray(toolCalls)) return undefined
	const normalized: Array<Record<string, unknown>> = []
	for (let i = 0; i < toolCalls.length; i++) {
		const tc = toolCalls[i]
		if (!tc || typeof tc !== "object") continue
		const t = tc as Record<string, unknown>
		const fn = t.function as Record<string, unknown> | undefined
		const name = typeof fn?.name === "string" ? fn.name : ""
		if (!name) continue
		const id = typeof t.id === "string" && t.id ? t.id : `call_${i}_${randomUUID().slice(0, 8)}`
		let args = "{}"
		if (typeof fn?.arguments === "string") {
			try {
				const parsed = JSON.parse(fn.arguments)
				if (typeof parsed === "string") {
					// Unwrap double-encoded JSON arguments (mirrors CLI ModelRequestProcessor)
					try {
						const inner = JSON.parse(parsed)
						args = inner && typeof inner === "object" && !Array.isArray(inner) ? parsed : fn.arguments
					} catch {
						args = fn.arguments
					}
				} else {
					args = fn.arguments
				}
			} catch {
				args = "{}"
			}
		} else if (fn?.arguments && typeof fn.arguments === "object") {
			try {
				args = JSON.stringify(fn.arguments)
			} catch {
				args = "{}"
			}
		}
		normalized.push({
			...t,
			id,
			type: "function",
			function: {
				...fn,
				name,
				arguments: args,
			},
		})
	}
	return normalized.length > 0 ? normalized : undefined
}

function reconcileCodebuddyToolPairs(
	messages: Array<Record<string, unknown>>,
): Array<Record<string, unknown>> {
	const out: Array<Record<string, unknown>> = []
	for (let i = 0; i < messages.length; i++) {
		const msg = messages[i]
		if (msg.role === "tool") {
			// Standalone orphan tool message with no preceding assistant.tool_calls -> drop
			continue
		}
		out.push(msg)
		if (msg.role === "assistant" && Array.isArray(msg.tool_calls) && msg.tool_calls.length > 0) {
			const expectedIds = msg.tool_calls
				.map((tc) => (tc && typeof tc === "object" ? (tc as Record<string, unknown>).id : null))
				.filter((id): id is string => typeof id === "string" && id.length > 0)
			const expected = new Set(expectedIds)
			const seen = new Set<string>()
			while (i + 1 < messages.length && messages[i + 1].role === "tool") {
				i += 1
				const reply = messages[i]
				const tcId = typeof reply.tool_call_id === "string" ? reply.tool_call_id : ""
				if (tcId && expected.has(tcId) && !seen.has(tcId)) {
					seen.add(tcId)
					out.push(reply)
				}
			}
			for (const id of expectedIds) {
				if (!seen.has(id)) {
					out.push({
						role: "tool",
						tool_call_id: id,
						content: "[No response received]",
					})
				}
			}
		}
	}
	return out
}

/**
 * Normalize messages for CodeBuddy/DeepSeek OpenAI-compatible validation:
 * - Assistant & tool messages always carry plain string `content` (never array or undefined).
 * - User messages on `codebuddy-intl` (`userAsBlocks: true`) are normalized to clean typed blocks
 *   without Anthropic-only `cache_control` or empty redundant text parts.
 * - Reconciles `assistant.tool_calls` ↔ `role: "tool"` pairing and drops empty `tool_calls: []`.
 */
export function normalizeCodebuddyMessages(
	messages: unknown,
	{ userAsBlocks = false }: { userAsBlocks?: boolean } = {},
) {
	if (!Array.isArray(messages)) return []
	const out: Array<Record<string, unknown>> = []
	for (const message of messages) {
		if (!message || typeof message !== "object") continue
		const msg = message as Record<string, unknown>
		if (msg.role === "system" || msg.role === "developer") continue

		if (msg.role === "assistant") {
			const cleaned = stripNonStandardFields(msg)
			const content = flattenTextBlocks(cleaned.content)
			const validCalls =
				cleaned.tool_calls !== undefined ? normalizeToolCalls(cleaned.tool_calls) : undefined
			const hasReasoning =
				(typeof cleaned.reasoning_content === "string" && cleaned.reasoning_content.length > 0) ||
				(typeof cleaned.reasoning === "string" && cleaned.reasoning.length > 0)

			// Drop empty assistant turns with no tool_calls and no reasoning payload
			if (!content && !validCalls && !hasReasoning) continue

			const nextMsg: Record<string, unknown> = {
				...cleaned,
				content,
			}
			if (validCalls) nextMsg.tool_calls = validCalls
			else delete nextMsg.tool_calls
			out.push(nextMsg)
			continue
		}

		if (msg.role === "tool") {
			const cleaned = stripNonStandardFields(msg)
			out.push({
				...cleaned,
				content: flattenTextBlocks(cleaned.content),
			})
			continue
		}

		if (msg.role === "user") {
			const cleaned = stripNonStandardFields(msg)
			if (userAsBlocks) {
				if (typeof cleaned.content === "string") {
					out.push({ ...cleaned, content: [{ type: "text", text: cleaned.content }] })
				} else if (Array.isArray(cleaned.content)) {
					out.push({ ...cleaned, content: sanitizeUserContentBlocks(cleaned.content) })
				} else {
					out.push({ ...cleaned, content: [{ type: "text", text: "" }] })
				}
			} else {
				out.push(cleaned)
			}
			continue
		}

		out.push(stripNonStandardFields(msg))
	}
	const reconciled = reconcileCodebuddyToolPairs(out)
	// Strip trailing assistant prefill without tool_calls (mirrors CLI ModelRequestProcessor)
	if (reconciled.length > 1) {
		const last = reconciled[reconciled.length - 1]
		if (
			last?.role === "assistant" &&
			!(Array.isArray(last.tool_calls) && last.tool_calls.length > 0)
		) {
			reconciled.pop()
		}
	}
	return reconciled
}

export function applyCodebuddyBodyDefaults(
	body,
	{ cliVersion, provider, model }: { cliVersion: string; provider?: string; model?: string },
) {
	if (!body || typeof body !== "object") return body
	body.stream = true
	if (!body.stream_options) body.stream_options = { include_usage: true }

	const bareModel =
		typeof model === "string" ? (model.includes("/") ? model.split("/").pop() || model : model) : ""
	const vendorModel = bareModel ? readCodebuddyVendorModel(bareModel) : null
	const isGptReasoningModel = /^gpt-(?:5|6)\b/i.test(bareModel)
	const isHyModel = /^hy(?:3|4)\b/i.test(bareModel)

	if (isGptReasoningModel) {
		delete body.temperature
	} else if (body.temperature === undefined) {
		body.temperature =
			typeof vendorModel?.temperature === "number" ? vendorModel.temperature : isHyModel ? 0.9 : 1
	}
	if (body.top_p === undefined) {
		if (typeof vendorModel?.topP === "number") {
			body.top_p = vendorModel.topP
		} else if (isHyModel) {
			body.top_p = 1
		}
	}
	if (body.max_tokens === undefined && body.max_completion_tokens === undefined) {
		body.max_tokens = 24000
	}
	// Strip stray Responses-API `reasoning` object if present
	if (body.reasoning !== undefined) {
		delete body.reasoning
	}
	// Clamp max_tokens / max_completion_tokens to the model's declared maxOutput
	if (provider && model) {
		const ceiling = getCapabilitiesForModel(provider, model)?.maxOutput
		if (typeof ceiling === "number" && Number.isFinite(ceiling) && ceiling > 0) {
			if (typeof body.max_tokens === "number" && body.max_tokens > ceiling) {
				body.max_tokens = ceiling
			}
			if (typeof body.max_completion_tokens === "number" && body.max_completion_tokens > ceiling) {
				body.max_completion_tokens = ceiling
			}
		}
	}
	// Sanitize tool schemas (strip $schema, ensure properties on type:"object")
	if (Array.isArray(body.tools) && body.tools.length > 0) {
		body.tools = body.tools
			.filter((t) => typeof t?.function?.name === "string" && t.function.name.length > 0)
			.map((t) => ({
				...t,
				function: {
					...t.function,
					parameters: stripJsonSchemaMeta(t.function.parameters || { type: "object", properties: {} }),
				},
			}))
		if (body.tools.length === 0) delete body.tools
	}
	if ((!Array.isArray(body.tools) || body.tools.length === 0) && body.tool_choice !== undefined) {
		delete body.tool_choice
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

const GZIP_MIN_BYTES = 1024

/**
 * Compress outbound CodeBuddy JSON payloads with gzip (mirrors CLI `GzipRequestProcessor`).
 * Skips tiny payloads (< 1024 B), relay proxies, or when `CODEBUDDY_DISABLE_GZIP=true`.
 */
export function encodeCodebuddyRequestBody(
	bodyStr: string,
	headers: Record<string, string>,
	proxyOptions?: { relayUrl?: string; vercelRelayUrl?: string } | null,
): string | Uint8Array {
	if (typeof process !== "undefined" && process.env?.CODEBUDDY_DISABLE_GZIP === "true") {
		return bodyStr
	}
	if (proxyOptions?.relayUrl || proxyOptions?.vercelRelayUrl) {
		return bodyStr
	}
	if (bodyStr.length < GZIP_MIN_BYTES) {
		return bodyStr
	}
	if (Object.keys(headers).some((k) => k.toLowerCase() === "content-encoding")) {
		return bodyStr
	}
	try {
		const compressed = gzipSync(Buffer.from(bodyStr, "utf8"))
		headers["Content-Encoding"] = "gzip"
		return compressed
	} catch {
		return bodyStr
	}
}
