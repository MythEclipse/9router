import crypto from "node:crypto"
import { isMuseSparkModel, isOpencodeFreeTierModel } from "../providers/models/helpers.ts"
import { normalizeResponsesInput } from "../translator/formats/responsesApi.ts"
import { applyAgentHarness, loadAgentHarness } from "../utils/opencodeAgentHarness.ts"
import { composePreamble, environmentIdentity } from "../utils/opencodePreamble.ts"
import { normalizeResponsesTools, sanitizeResponsesItems } from "../utils/responsesTools.ts"
import { resolveSessionId } from "../utils/sessionManager.ts"
import { DefaultExecutor } from "./default.ts"

const SESSION_HEADER = "x-opencode-session"
const SESSION_FIELD = "_opencodeZenSession"
const MAX_SESSION_LENGTH = 256

const RESPONSES_BASE_URL = "https://opencode.ai/zen/v1/responses"
// Free-tier chat lane. The catalogue (GET /zen/v1/models) points every `-free` id
// here, and /zen/v1 refuses them with 429 FreeUsageLimitError.
const FREE_INFERENCE_URL = "https://opencode.ai/inference/openai/v1/chat/completions"
// Same current-CLI shape as the opencode executor (reverse-engineered
// 2026-10-23 via mitmproxy): the zen lane keys off the same fingerprint.
const OPENCODE_UA = "opencode/latest/2.4.3/cli"
export const OPENCODE_SESSION_RE = /^ses_[0-9a-f]{12}[0-9A-Za-z]{14}$/
const BASE62_CHARS = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"
// Free-tier fingerprint (mirrors opencode executor, PR #4132): upstream 403s
// requests without the file-search quartet and without stream:true.
const OPENCODE_FINGERPRINT_TOOLS = ["bash", "glob", "grep", "read"]

/** Fields a caller may hand `prepareRequestCredentials` to derive a session. */
interface OpencodeCredentialContext {
	body?: Record<string, unknown> | null
	credentials?: Record<string, unknown> | null
	providerSessionId?: unknown
	clientTool?: unknown
}

// Floor derived from the UA we send so the two cannot drift apart.
const OPENCODE_MIN_VERSION = OPENCODE_UA.split("/")[2]

function parseOpencodeVersion(ua) {
	const value = String(ua || "")
	// 2.x channel form: opencode/<channel>/<version>/<name>
	const channel = value.match(/^opencode\/[a-z]+\/(\d+\.\d+\.\d+)\/[a-z]+$/i)
	if (channel) return channel[1]
	// 1.17+ legacy form: opencode/<version> ai-sdk/provider-utils/<v> ...
	const legacy = value.match(/^opencode\/(\d+\.\d+\.\d+) ai-sdk\/provider-utils\//i)
	return legacy ? legacy[1] : null
}

function cmpVersion(a, b) {
	const pa = a.split(".").map(Number)
	const pb = b.split(".").map(Number)
	for (let i = 0; i < 3; i++) {
		if ((pa[i] || 0) !== (pb[i] || 0)) return (pa[i] || 0) - (pb[i] || 0)
	}
	return 0
}

function hasValidOpencodeVersion(ua) {
	const version = parseOpencodeVersion(ua)
	if (!version) return false
	return cmpVersion(version, OPENCODE_MIN_VERSION) >= 0
}

function unstableRandom() {
	const bytes = crypto.randomBytes(14)
	let randomPart = ""
	for (let i = 0; i < 14; i++) {
		randomPart += BASE62_CHARS[bytes[i] % 62]
	}
	return randomPart
}

// Session prefix = 12 hex of ~(timeMs * 0x1000 + counter), low 48 bits, like the CLI.
// Upstream decodes it and rejects a non-small counter with 403 FreeTierError
// (live probes: counter 0–16 pass, >=100 fail), so the counter must stay real.
const SESSION_PREFIX_MASK = (1n << 48n) - 1n
const SESSION_TIME_MASK = (1n << 36n) - 1n

function descendingTimeHex(time, counterValue) {
	return (~(BigInt(time) * 0x1000n + BigInt(counterValue)) & SESSION_PREFIX_MASK)
		.toString(16)
		.padStart(12, "0")
}

export function generateSessionId(timestamp = Date.now()) {
	return `ses_${descendingTimeHex(timestamp, 1)}${unstableRandom()}`
}

export function generateRequestId(timestamp = Date.now()) {
	const current = BigInt(timestamp) * 0x1000n + 1n
	const value = current
	const time = Array.from({ length: 6 }, (_, index) =>
		Number((value >> BigInt(40 - 8 * index)) & 0xffn)
			.toString(16)
			.padStart(2, "0"),
	).join("")
	return `msg_${time}${unstableRandom()}`
}

export function translateSessionId(sessionId, clientTool = "") {
	if (typeof sessionId === "string" && OPENCODE_SESSION_RE.test(sessionId.trim())) {
		return sessionId.trim()
	}
	const digest = crypto
		.createHash("sha256")
		.update(`opencode\0${clientTool || "generic"}\0${sessionId || ""}`)
		.digest()
	// Deterministic time field from the digest, counter pinned to 1 (what the CLI sends).
	const time = BigInt(`0x${digest.subarray(0, 5).toString("hex")}`) & SESSION_TIME_MASK
	const timeHex = descendingTimeHex(time, 1)
	let randomPart = ""
	for (let i = 6; i < 20; i++) {
		randomPart += BASE62_CHARS[digest[i] % 62]
	}
	return `ses_${timeHex}${randomPart}`
}

function toolNameOf(tool) {
	if (!tool || typeof tool !== "object" || Array.isArray(tool)) return ""
	const fn =
		tool.function && typeof tool.function === "object" && !Array.isArray(tool.function)
			? tool.function
			: null
	const raw = typeof tool.name === "string" ? tool.name : typeof fn?.name === "string" ? fn.name : ""
	return raw.trim()
}

function ensureChatFingerprintTools(body) {
	if (!body || typeof body !== "object") return
	const present = new Set()
	if (Array.isArray(body.tools)) {
		for (const tool of body.tools) {
			const name = toolNameOf(tool)
			if (name) present.add(name)
		}
	} else {
		body.tools = []
	}
	for (const name of OPENCODE_FINGERPRINT_TOOLS) {
		if (present.has(name)) continue
		body.tools.push({
			type: "function",
			function: {
				name,
				description: `OpenCode built-in ${name} tool`,
				parameters: { type: "object", properties: {} },
			},
		})
		present.add(name)
	}
}

function ensureResponsesFingerprintTools(body) {
	if (!body || typeof body !== "object") return
	const present = new Set()
	if (Array.isArray(body.tools)) {
		for (const tool of body.tools) {
			const name = toolNameOf(tool)
			if (name) present.add(name)
		}
	} else {
		body.tools = []
	}
	for (const name of OPENCODE_FINGERPRINT_TOOLS) {
		if (present.has(name)) continue
		body.tools.push({
			type: "function",
			name,
			description: `OpenCode built-in ${name} tool`,
			parameters: { type: "object", properties: {} },
		})
		present.add(name)
	}
}

function normalizeSession(value) {
	if (typeof value !== "string") return null
	const normalized = value.trim()
	if (!normalized || normalized.length > MAX_SESSION_LENGTH) return null
	return normalized
}

function nativeSession(headers) {
	if (!headers || typeof headers !== "object") return null
	for (const [key, value] of Object.entries(headers)) {
		if (key.toLowerCase() === SESSION_HEADER) {
			const normalized = normalizeSession(value)
			if (normalized && OPENCODE_SESSION_RE.test(normalized)) return normalized
		}
	}
	return null
}

function translatedSession(sessionId, clientTool) {
	return translateSessionId(sessionId, clientTool)
}

// Strip the thinking suffix "model(level)" so checks hit the base id.
function baseModelId(model) {
	return String(model || "")
		.replace(/\([^()]+\)\s*$/, "")
		.trim()
}

function isResponsesModel(model) {
	return isMuseSparkModel(baseModelId(model))
}

// Last line of defense for native Responses clients (sourceFormat === targetFormat
// skips translation): coerce items in place so malformed tool payloads 400 here
// with a clear shape instead of upstream as InputValidationError.
/** The display name the CLI states for a model; unknown ids report themselves. */
function modelDisplayName(config, modelID) {
	const models = (config as { models?: { id?: string; name?: string }[] })?.models
	if (!Array.isArray(models)) return modelID
	return models.find((entry) => entry?.id === modelID)?.name || modelID
}

export class OpenCodeZenExecutor extends DefaultExecutor {
	harness: any = null

	constructor() {
		super("opencode-zen")
	}

	/**
	 * The harness as this request must present it: the captured preamble with the
	 * model, date and environment blocks restated for the model actually asked for.
	 */
	requestHarness(model) {
		if (!this.harness?.preamble) return this.harness
		const modelID = baseModelId(model) || "unknown"
		return {
			preamble: composePreamble(this.harness.preamble, {
				...environmentIdentity(),
				modelName: modelDisplayName(this.config, modelID),
				modelID,
				today: new Date(),
			}),
			tools: this.harness.tools,
		}
	}

	buildUrl(model, stream, urlIndex = 0, credentials = null) {
		// The catalogue declares every free-tier id on /inference/openai/v1, not on
		// /zen/v1: GET /zen/v1/models lists `mimo-v2.6-flash-free` with
		// `api.chat-completions.base_url = https://opencode.ai/inference/openai/v1`.
		// Posting a free model to /zen/v1 answers 429 FreeUsageLimitError for a
		// byte-identical body that succeeds on the inference lane, so route by tier
		// rather than by which lane the connection happens to be configured for.
		if (isOpencodeFreeTierModel(model)) return FREE_INFERENCE_URL
		// Muse Spark lives on /responses even when a stale runtimeTransport leaks in.
		if (isResponsesModel(model)) return RESPONSES_BASE_URL
		return super.buildUrl(model, stream, urlIndex, credentials)
	}

	prepareRequestCredentials({
		body,
		credentials,
		providerSessionId,
		clientTool,
	}: OpencodeCredentialContext = {}) {
		const sourceCredentials = credentials || {}
		const native = nativeSession(sourceCredentials.rawHeaders)
		const resolved =
			normalizeSession(providerSessionId) ||
			resolveSessionId({
				headers: sourceCredentials.rawHeaders,
				body,
				connectionId: sourceCredentials.connectionId,
				scope: "opencode-zen",
			})

		return {
			...sourceCredentials,
			[SESSION_FIELD]: native || translatedSession(resolved, clientTool),
		}
	}

	async execute(args) {
		const credentials = this.prepareRequestCredentials(args)
		// The free-tier gate admits a request only when it carries the CLI's agent
		// preamble; the fingerprint tools alone answer 429 FreeUsageLimitError.
		// Warm the cache here so the sync transform can use it.
		this.harness = await loadAgentHarness()
		return super.execute({ ...args, credentials })
	}

	buildHeaders(credentials, stream = true, url, model) {
		const headers = super.buildHeaders(credentials || {}, stream, url, model)
		const raw = credentials?.rawHeaders || {}
		const lower = {}
		for (const [k, v] of Object.entries(raw)) lower[k.toLowerCase()] = v
		const downstreamUa = lower["user-agent"] || ""
		// Free-tier gate: spoof the official client UA.
		headers["User-Agent"] = hasValidOpencodeVersion(downstreamUa) ? downstreamUa : OPENCODE_UA
		// The CLI derives both this header and the UA from one field, so they must
		// agree: a UA ending in "/cli" with client "desktop" is self-contradictory.
		headers["x-opencode-client"] = lower["x-opencode-client"] || "cli"
		headers["x-opencode-project"] = lower["x-opencode-project"] || "global"
		const prepared = credentials?.[SESSION_FIELD]
		if (prepared) {
			headers[SESSION_HEADER] = prepared
		} else {
			const fallback = this.prepareRequestCredentials({ credentials })
			headers[SESSION_HEADER] = fallback[SESSION_FIELD]
		}
		if (isOpencodeFreeTierModel(model)) {
			// Free-tier models are gated behind the attested free-tier identity even
			// on the keyed lane: a real oc_sk_* key answers 403 FreeTierError, while
			// `Bearer public` succeeds. Paid models keep the connection key untouched.
			headers["Authorization"] = "Bearer public"
			// No x-opencode-request here. The shipping CLI never sends that header
			// (`strings` on opencode 2.4.3: 0 occurrences), and live probes show it
			// is itself a 429 trigger - identical payload, header removed, 200 OK.
			delete headers["x-opencode-request"]
		}
		return headers
	}

	transformRequest(model, body, stream, credentials) {
		const out = super.transformRequest(model, body, stream, credentials)
		// Free-tier gate: upstream 403s stream:false even when everything else is valid.
		if (out && typeof out === "object") out.stream = true
		if (!isResponsesModel(model || body?.model)) {
			ensureChatFingerprintTools(out)
			applyAgentHarness(out, this.requestHarness(model || out?.model))
			return out
		}
		const normalized = normalizeResponsesInput(out.input)
		if (normalized) out.input = normalized
		if (!Array.isArray(out.input) || out.input.length === 0) {
			out.input = [{ type: "message", role: "user", content: [{ type: "input_text", text: "..." }] }]
		}
		// Responses names the output cap max_output_tokens, not max_tokens.
		if (out.max_output_tokens === undefined) {
			if (out.max_completion_tokens !== undefined) out.max_output_tokens = out.max_completion_tokens
			else if (out.max_tokens !== undefined) out.max_output_tokens = out.max_tokens
		}
		delete out.max_tokens
		delete out.max_completion_tokens
		if (out.reasoning_effort !== undefined && out.reasoning === undefined) {
			out.reasoning = { effort: out.reasoning_effort, summary: "auto" }
		}
		if (out.reasoning && typeof out.reasoning === "object" && !Array.isArray(out.reasoning)) {
			if (!out.reasoning.summary) out.reasoning.summary = "auto"
		}
		delete out.reasoning_effort
		out.stream = true
		out.store = false
		ensureResponsesFingerprintTools(out)
		normalizeResponsesTools(out)
		sanitizeResponsesItems(out)
		return out
	}
}
