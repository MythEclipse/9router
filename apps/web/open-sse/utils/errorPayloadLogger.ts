/**
 * Dedicated upstream error payload capture & diagnostics.
 *
 * Invoked only on error paths (zero overhead on HTTP 200 requests).
 * - Redacts sensitive headers and credential-like fields.
 * - Compacts oversized base64 media payloads.
 * - Computes structural diagnostics (body keys, params, message roles, tool-call/result pairing, schema keywords).
 * - Writes bounded JSON dumps to disk (`~/.9router/logs/errors/` or `ERROR_PAYLOAD_LOG_DIR`) with auto-pruning.
 * - Returns a bounded JSON string for SQLite `errorLogs.payload`.
 */

const isNode =
	typeof process !== "undefined" && Boolean(process.versions?.node) && typeof window === "undefined"

const DEFAULT_MAX_BASE64_LEN = 2048
const DEFAULT_MAX_DEPTH = 24
const DEFAULT_DISK_MAX_BYTES = 512 * 1024
const DEFAULT_DB_MAX_BYTES = 256 * 1024
const DEFAULT_MAX_FILES = 100

const SENSITIVE_HEADER_PARTS = [
	"authorization",
	"proxy-authorization",
	"x-api-key",
	"api-key",
	"apikey",
	"cookie",
	"set-cookie",
	"token",
	"secret",
	"x-auth",
]

const SENSITIVE_KEY_PATTERN =
	/^(?:api[_-]?key|access_?token|refresh_?token|client_?secret|password|authorization)$/i

const FRAGILE_SCHEMA_KEYWORDS = [
	"$schema",
	"$defs",
	"$ref",
	"oneOf",
	"anyOf",
	"allOf",
	"additionalProperties",
	"propertyNames",
	"patternProperties",
	"const",
	"default",
	"exclusiveMinimum",
	"exclusiveMaximum",
]

const PARAM_KEYS = [
	"model",
	"stream",
	"max_tokens",
	"max_completion_tokens",
	"temperature",
	"top_p",
	"stop",
	"reasoning_effort",
	"reasoning_summary",
	"parallel_tool_calls",
	"tool_choice",
	"response_format",
	"cache_retention",
]

export function isErrorPayloadLoggingEnabled(): boolean {
	return typeof process === "undefined" || process.env?.ENABLE_ERROR_PAYLOAD_LOGS !== "false"
}

function maskSecretValue(value: unknown): string {
	const text = String(value ?? "")
	if (text.length <= 12) return "[REDACTED]"
	return `${text.slice(0, 6)}...${text.slice(-4)}`
}

export function redactSensitiveHeaders(headers: unknown): Record<string, string> {
	if (!headers || typeof headers !== "object") return {}
	const entries: Array<[string, unknown]> =
		typeof (headers as Headers).entries === "function"
			? Array.from((headers as Headers).entries())
			: Object.entries(headers as Record<string, unknown>)

	const out: Record<string, string> = {}
	for (const [key, value] of entries) {
		const lower = String(key).toLowerCase()
		const isSensitive = SENSITIVE_HEADER_PARTS.some((part) => lower.includes(part))
		out[key] = isSensitive ? maskSecretValue(value) : String(value ?? "")
	}
	return out
}

function compactBase64String(str: string, maxBase64Len: number): string {
	if (str.length <= maxBase64Len) return str
	const match = /^data:([^;,]+);base64,(.+)$/.exec(str)
	if (match) {
		return `data:${match[1]};base64,[OMITTED ${match[2].length} chars]`
	}
	return str
}

export function sanitizePayloadForDebug(
	value: unknown,
	opts: { maxBase64Len?: number; maxDepth?: number } = {},
): unknown {
	const maxBase64Len = opts.maxBase64Len ?? DEFAULT_MAX_BASE64_LEN
	const maxDepth = opts.maxDepth ?? DEFAULT_MAX_DEPTH
	const seen = new WeakSet<object>()

	function walk(node: unknown, depth: number, keyName?: string): unknown {
		if (node === null || node === undefined) return node
		if (typeof node === "bigint") return String(node)
		if (typeof node === "string") {
			if (keyName && SENSITIVE_KEY_PATTERN.test(keyName)) {
				return maskSecretValue(node)
			}
			return compactBase64String(node, maxBase64Len)
		}
		if (typeof node !== "object") return node
		if (depth >= maxDepth) return "[MAX_DEPTH]"
		if (seen.has(node as object)) return "[CIRCULAR]"
		seen.add(node as object)

		if (Array.isArray(node)) {
			const arr = node.map((item) => walk(item, depth + 1))
			seen.delete(node as object)
			return arr
		}

		const obj = node as Record<string, unknown>
		const out: Record<string, unknown> = {}
		for (const k of Object.keys(obj)) {
			if (
				k === "data" &&
				obj.type === "base64" &&
				typeof obj[k] === "string" &&
				(obj[k] as string).length > maxBase64Len
			) {
				out[k] = `[OMITTED ${(obj[k] as string).length} chars]`
			} else {
				out[k] = walk(obj[k], depth + 1, k)
			}
		}
		seen.delete(node as object)
		return out
	}

	return walk(value, 0)
}

function scanSchemaKeywords(node: unknown, found: Set<string>, seen: WeakSet<object>): void {
	if (!node || typeof node !== "object") return
	if (seen.has(node as object)) return
	seen.add(node as object)
	if (Array.isArray(node)) {
		for (const item of node) scanSchemaKeywords(item, found, seen)
		return
	}
	const obj = node as Record<string, unknown>
	for (const key of Object.keys(obj)) {
		if (FRAGILE_SCHEMA_KEYWORDS.includes(key)) found.add(key)
		scanSchemaKeywords(obj[key], found, seen)
	}
}

export function buildPayloadDiagnostics(
	body: unknown,
	meta: {
		provider?: string
		model?: string
		statusCode?: number
		providerUrl?: string
		endpoint?: string
		sourceFormat?: string
		targetFormat?: string
		clientTool?: string
		latencyMs?: number
	} = {},
): Record<string, unknown> {
	const diag: Record<string, unknown> = {}
	if (meta.provider !== undefined) diag.provider = meta.provider
	if (meta.model !== undefined) diag.model = meta.model
	if (meta.statusCode !== undefined) diag.statusCode = meta.statusCode
	if (meta.providerUrl !== undefined) diag.providerUrl = meta.providerUrl
	if (meta.endpoint !== undefined) diag.endpoint = meta.endpoint
	if (meta.sourceFormat !== undefined) diag.sourceFormat = meta.sourceFormat
	if (meta.targetFormat !== undefined) diag.targetFormat = meta.targetFormat
	if (meta.clientTool !== undefined) diag.clientTool = meta.clientTool
	if (meta.latencyMs !== undefined) diag.latencyMs = meta.latencyMs

	if (!body || typeof body !== "object" || Array.isArray(body)) {
		return diag
	}

	const b = body as Record<string, unknown>
	diag.bodyKeys = Object.keys(b).sort()

	const params: Record<string, unknown> = {}
	for (const key of PARAM_KEYS) {
		if (b[key] !== undefined) params[key] = b[key]
	}
	diag.params = params

	if (Array.isArray(b.messages)) {
		const roles: string[] = []
		let emptyAssistantCount = 0
		let arrayAssistantContentCount = 0
		let toolCallsCount = 0
		let emptyToolCallsCount = 0
		let invalidToolArgsCount = 0
		let toolMessageCount = 0
		let imageCount = 0
		let totalChars = 0

		const declaredToolCallIds = new Set<string>()
		const respondedToolCallIds = new Set<string>()
		const orphanToolResultIds: string[] = []

		for (const rawMsg of b.messages) {
			if (!rawMsg || typeof rawMsg !== "object") continue
			const msg = rawMsg as Record<string, unknown>
			const role = typeof msg.role === "string" ? msg.role : "unknown"
			roles.push(role)

			if (typeof msg.content === "string") {
				totalChars += msg.content.length
			} else if (Array.isArray(msg.content)) {
				for (const part of msg.content) {
					if (part && typeof part === "object") {
						const p = part as Record<string, unknown>
						if (typeof p.text === "string") totalChars += p.text.length
						if (p.type === "image_url" || p.type === "image") imageCount++
						if (p.type === "tool_use" && typeof p.id === "string") {
							declaredToolCallIds.add(p.id)
						}
						if (p.type === "tool_result" && typeof p.tool_use_id === "string") {
							respondedToolCallIds.add(p.tool_use_id)
							if (!declaredToolCallIds.has(p.tool_use_id)) {
								orphanToolResultIds.push(p.tool_use_id)
							}
						}
					}
				}
			}

			if (role === "assistant") {
				if (Array.isArray(msg.content)) arrayAssistantContentCount++
				const hasToolCalls = Array.isArray(msg.tool_calls) && msg.tool_calls.length > 0
				if (Array.isArray(msg.tool_calls) && msg.tool_calls.length === 0) {
					emptyToolCallsCount++
				}
				const emptyContent =
					msg.content === undefined ||
					msg.content === null ||
					(typeof msg.content === "string" && msg.content.length === 0) ||
					(Array.isArray(msg.content) && msg.content.length === 0)
				if (emptyContent && !hasToolCalls) emptyAssistantCount++

				if (Array.isArray(msg.tool_calls)) {
					for (const tc of msg.tool_calls) {
						toolCallsCount++
						if (tc && typeof tc === "object") {
							const t = tc as Record<string, unknown>
							if (typeof t.id === "string" && t.id) declaredToolCallIds.add(t.id)
							const fn = t.function as Record<string, unknown> | undefined
							if (fn && typeof fn.arguments === "string") {
								try {
									JSON.parse(fn.arguments)
								} catch {
									invalidToolArgsCount++
								}
							} else if (fn && fn.arguments !== undefined && typeof fn.arguments !== "object") {
								invalidToolArgsCount++
							}
						}
					}
				}
			} else if (role === "tool") {
				toolMessageCount++
				const tcId = typeof msg.tool_call_id === "string" ? msg.tool_call_id : ""
				if (tcId) {
					respondedToolCallIds.add(tcId)
					if (!declaredToolCallIds.has(tcId)) {
						orphanToolResultIds.push(tcId)
					}
				} else {
					orphanToolResultIds.push("<missing_id>")
				}
			}
		}

		const missingToolResultIds: string[] = []
		for (const id of declaredToolCallIds) {
			if (!respondedToolCallIds.has(id)) missingToolResultIds.push(id)
		}

		diag.messages = {
			count: b.messages.length,
			roles,
			lastRole: roles.length > 0 ? roles[roles.length - 1] : null,
			emptyAssistantCount,
			arrayAssistantContentCount,
			toolCallsCount,
			emptyToolCallsCount,
			invalidToolArgsCount,
			toolMessageCount,
			orphanToolResultIds,
			missingToolResultIds,
			imageCount,
			totalChars,
		}
	}

	if (Array.isArray(b.tools)) {
		let namelessCount = 0
		const seenNames = new Set<string>()
		const duplicateNames: string[] = []
		const schemaKeywordsFound = new Set<string>()
		const schemaSeen = new WeakSet<object>()

		for (const rawTool of b.tools) {
			if (!rawTool || typeof rawTool !== "object") {
				namelessCount++
				continue
			}
			const t = rawTool as Record<string, unknown>
			const fn = t.function as Record<string, unknown> | undefined
			const name =
				(typeof fn?.name === "string" && fn.name) || (typeof t.name === "string" && t.name) || ""
			if (!name) {
				namelessCount++
			} else if (seenNames.has(name)) {
				if (!duplicateNames.includes(name)) duplicateNames.push(name)
			} else {
				seenNames.add(name)
			}
			const schema = fn?.parameters ?? t.parameters ?? t.input_schema
			if (schema) scanSchemaKeywords(schema, schemaKeywordsFound, schemaSeen)
		}

		diag.tools = {
			count: b.tools.length,
			namelessCount,
			duplicateNames,
			schemaKeywordsFound: Array.from(schemaKeywordsFound).sort(),
		}
	}

	return diag
}

function trimMessagesForBudget(body: unknown, keepTail = 10): unknown {
	if (!body || typeof body !== "object" || Array.isArray(body)) return body
	const b = body as Record<string, unknown>
	if (!Array.isArray(b.messages) || b.messages.length <= keepTail + 1) return body

	const systemMsgs = b.messages.filter(
		(m) => m && typeof m === "object" && (m as Record<string, unknown>).role === "system",
	)
	const nonSystem = b.messages.filter(
		(m) => !m || typeof m !== "object" || (m as Record<string, unknown>).role !== "system",
	)
	if (nonSystem.length <= keepTail) return body

	return {
		...b,
		_trimmed: true,
		_originalMessageCount: b.messages.length,
		messages: [...systemMsgs, ...nonSystem.slice(-keepTail)],
	}
}

function serializeBounded(payload: Record<string, unknown>, maxBytes: number): string {
	let candidate: Record<string, unknown> = { ...payload }
	let json = JSON.stringify(candidate, null, 2)
	if (Buffer.byteLength(json, "utf8") <= maxBytes) return json

	if (candidate.clientRequest !== undefined) {
		const { clientRequest: _dropped, ...rest } = candidate
		candidate = { ...rest, _clientRequestOmitted: true }
		json = JSON.stringify(candidate, null, 2)
		if (Buffer.byteLength(json, "utf8") <= maxBytes) return json
	}

	if (candidate.translatedRequest !== undefined) {
		const { translatedRequest: _dropped, ...rest } = candidate
		candidate = { ...rest, _translatedRequestOmitted: true }
		json = JSON.stringify(candidate, null, 2)
		if (Buffer.byteLength(json, "utf8") <= maxBytes) return json
	}

	if (candidate.providerRequest !== undefined) {
		candidate = {
			...candidate,
			providerRequest: trimMessagesForBudget(candidate.providerRequest, 10),
		}
		json = JSON.stringify(candidate, null, 2)
		if (Buffer.byteLength(json, "utf8") <= maxBytes) return json
	}

	return json
}

function formatDumpTimestamp(date = new Date()): string {
	const pad = (n: number) => String(n).padStart(2, "0")
	return (
		`${date.getFullYear()}${pad(date.getMonth() + 1)}${pad(date.getDate())}_` +
		`${pad(date.getHours())}${pad(date.getMinutes())}${pad(date.getSeconds())}_` +
		`${String(date.getMilliseconds()).padStart(3, "0")}`
	)
}

function sanitizeFilenameSegment(value: unknown, fallback = "unknown"): string {
	const str = String(value || fallback)
		.replace(/[^a-zA-Z0-9._-]+/g, "-")
		.replace(/^-+|-+$/g, "")
	return str || fallback
}

async function writeErrorDumpToDisk(
	payload: Record<string, unknown>,
	meta: { statusCode?: number; provider?: string; model?: string },
): Promise<string | null> {
	if (!isNode) return null
	try {
		const fsp = await import("node:fs/promises")
		const path = await import("node:path")
		const os = await import("node:os")
		const crypto = await import("node:crypto")

		const primaryDir =
			process.env.ERROR_PAYLOAD_LOG_DIR ||
			path.join(process.env.DATA_DIR || path.join(os.homedir(), ".9router"), "logs", "errors")
		let targetDir = primaryDir
		try {
			await fsp.mkdir(targetDir, { recursive: true })
		} catch (err) {
			const code = (err as NodeJS.ErrnoException | undefined)?.code
			if (code === "EACCES" || code === "EPERM") {
				targetDir = path.join(process.cwd(), "logs", "errors")
				await fsp.mkdir(targetDir, { recursive: true })
			} else {
				return null
			}
		}

		const rand4 = crypto.randomBytes(2).toString("hex")
		const filename = `${formatDumpTimestamp()}_${meta.statusCode ?? 500}_${sanitizeFilenameSegment(meta.provider)}_${sanitizeFilenameSegment(meta.model)}_${rand4}.json`
		const filePath = path.join(targetDir, filename)
		const content = serializeBounded(payload, DEFAULT_DISK_MAX_BYTES)
		await fsp.writeFile(filePath, content, "utf8")

		const maxFiles = Math.max(10, Number(process.env.ERROR_PAYLOAD_MAX_FILES) || DEFAULT_MAX_FILES)
		try {
			const files = (await fsp.readdir(/*turbopackIgnore: true*/ targetDir))
				.filter((f) => f.endsWith(".json"))
				.sort()
			if (files.length > maxFiles) {
				const toDelete = files.slice(0, files.length - maxFiles)
				await Promise.allSettled(
					toDelete.map((oldFile) => fsp.unlink(path.join(/*turbopackIgnore: true*/ targetDir, oldFile))),
				)
			}
		} catch {
			// Best-effort pruning
		}

		return filePath
	} catch {
		return null
	}
}

export interface CaptureUpstreamErrorInput {
	provider?: string
	model?: string
	requestedModel?: string
	statusCode?: number
	providerUrl?: string
	endpoint?: string
	sourceFormat?: string
	targetFormat?: string
	clientTool?: string | null
	latencyMs?: number
	rawMessage?: string
	formattedMessage?: string
	requestHeaders?: unknown
	responseHeaders?: unknown
	clientRequest?: unknown
	translatedRequest?: unknown
	providerRequest?: unknown
	stack?: string
}

export interface CaptureUpstreamErrorResult {
	payloadJson: string | null
	dumpFile: string | null
	diagnostics: Record<string, unknown> | null
}

export async function captureUpstreamErrorPayload(
	input: CaptureUpstreamErrorInput,
): Promise<CaptureUpstreamErrorResult> {
	if (!isErrorPayloadLoggingEnabled()) {
		return { payloadJson: null, dumpFile: null, diagnostics: null }
	}

	try {
		const finalBody = input.providerRequest ?? input.translatedRequest ?? null
		const diagnostics = buildPayloadDiagnostics(finalBody, {
			provider: input.provider,
			model: input.model,
			statusCode: input.statusCode,
			providerUrl: input.providerUrl,
			endpoint: input.endpoint,
			sourceFormat: input.sourceFormat,
			targetFormat: input.targetFormat,
			clientTool: input.clientTool ?? undefined,
			latencyMs: input.latencyMs,
		})

		const sanitizedProviderReq =
			finalBody !== null && finalBody !== undefined ? sanitizePayloadForDebug(finalBody) : null
		const sanitizedClientReq =
			input.clientRequest !== undefined ? sanitizePayloadForDebug(input.clientRequest) : undefined
		const includeTranslated =
			input.translatedRequest !== undefined &&
			input.translatedRequest !== finalBody &&
			JSON.stringify(input.translatedRequest) !== JSON.stringify(finalBody)
		const sanitizedTranslatedReq = includeTranslated
			? sanitizePayloadForDebug(input.translatedRequest)
			: undefined

		const basePayload: Record<string, unknown> = {
			capturedAt: new Date().toISOString(),
			diagnostics,
			error: {
				statusCode: input.statusCode ?? 500,
				rawMessage: input.rawMessage || "",
				formattedMessage: input.formattedMessage || "",
				...(input.stack ? { stack: input.stack } : {}),
			},
			requestHeaders: redactSensitiveHeaders(input.requestHeaders),
			responseHeaders: redactSensitiveHeaders(input.responseHeaders),
			providerRequest: sanitizedProviderReq,
			...(sanitizedTranslatedReq !== undefined ? { translatedRequest: sanitizedTranslatedReq } : {}),
			...(sanitizedClientReq !== undefined ? { clientRequest: sanitizedClientReq } : {}),
		}

		const dumpFile = await writeErrorDumpToDisk(basePayload, {
			statusCode: input.statusCode,
			provider: input.provider,
			model: input.model,
		})

		const dbPayloadObj = dumpFile ? { ...basePayload, dumpFile } : basePayload
		const payloadJson = serializeBounded(dbPayloadObj, DEFAULT_DB_MAX_BYTES)

		return { payloadJson, dumpFile, diagnostics }
	} catch {
		return { payloadJson: null, dumpFile: null, diagnostics: null }
	}
}
