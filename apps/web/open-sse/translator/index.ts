import { PROVIDERS } from "../providers/index.ts"
import { normalizeThinkingConfig } from "../services/provider.ts"
import { cloakClaudeTools, decloakStreamChunk } from "../utils/claudeCloaking.ts"
import { restoreToolNames } from "../utils/opencodeFingerprint.ts"
import { captureSessionId } from "../utils/sessionManager.ts"
import { ensureStreamToolCallIds } from "../utils/streamHelpers.ts"
import { applyThinking, captureThinking } from "./concerns/thinkingUnified.ts"
import { ensureToolCallIds, fixMissingToolResponses } from "./concerns/toolCall.ts"
import { ensureTrailingUserTurn, prepareClaudeRequest } from "./formats/claude.ts"
import { filterToOpenAIFormat } from "./formats/openai.ts"
import { FORMATS } from "./formats.ts"
import { GEMINI_ROLE, ROLE } from "./schema/roles.ts"

/**
 * Signature every translator receives. Requests are called as
 * `(model, body, stream, credentials)` and return the converted body; responses
 * as `(chunk, state)` and return the converted chunk(s).
 */
export type TranslatorFn = (...args: any[]) => any

/** `"<source>:<target>"` key — the pair a translator is registered against. */
type RegistryKey = `${string}:${string}`

/**
 * Registry for translators.
 *
 * Declaration order is load-bearing, do not "tidy" it:
 * this module ends with side-effect imports, and ES modules evaluate those
 * imports *before* any statement above them runs. Each imported translator
 * file calls `register(...)` at its top level, so `register` (a hoisted
 * function declaration) is reachable, but any `let`/`const` binding declared
 * here is still in its temporal dead zone. `??=` on a TDZ variable throws
 * (not `undefined`), which would collapse every translator load.
 *
 * Hence `var`: hoisted and initialised to `undefined` at instantiation, so the
 * lazy `??=` below is safe from the very first side-effect `register()` call.
 * Always reach the maps through these accessors — never touch the raw `var`s,
 * or the type guarantee (`Map`, not `Map | undefined`) is lost.
 */
var requestRegistry: Map<RegistryKey, TranslatorFn> | undefined
var responseRegistry: Map<RegistryKey, TranslatorFn> | undefined

function requestRegistryMap(): Map<RegistryKey, TranslatorFn> {
	requestRegistry ??= new Map()
	return requestRegistry
}

function responseRegistryMap(): Map<RegistryKey, TranslatorFn> {
	responseRegistry ??= new Map()
	return responseRegistry
}

// Register translator
export function register(
	from,
	to,
	requestFn: TranslatorFn | null,
	responseFn: TranslatorFn | null,
) {
	const key: RegistryKey = `${from}:${to}`
	if (requestFn) requestRegistryMap().set(key, requestFn)
	if (responseFn) responseRegistryMap().set(key, responseFn)
}

/** Whether a translator is registered for this exact request pair (direct route). */
export function hasRequestTranslator(from, to): boolean {
	return requestRegistryMap().has(`${from}:${to}`)
}

/** Whether a translator is registered for this exact response pair (direct route). */
export function hasResponseTranslator(target, source): boolean {
	return responseRegistryMap().has(`${target}:${source}`)
}

// No-op: translators self-register via the static imports at the bottom of this file.
function ensureInitialized() {}

// Strip specific content types from messages (explicit opt-in via strip[] in PROVIDER_MODELS)
function stripContentTypes(body, stripList = []) {
	if (!stripList.length || !body.messages || !Array.isArray(body.messages)) return
	const imageTypes = new Set(["image_url", "image"])
	const audioTypes = new Set(["audio_url", "input_audio"])
	const shouldStrip = (type) => {
		if (imageTypes.has(type)) return stripList.includes("image")
		if (audioTypes.has(type)) return stripList.includes("audio")
		return false
	}
	for (const msg of body.messages) {
		if (!Array.isArray(msg.content)) continue
		msg.content = msg.content.filter((part) => !shouldStrip(part.type))
		if (msg.content.length === 0) msg.content = ""
	}
}

// Role the client's conversation actually ended on, in the source format's own
// shape — not every source uses messages[] (Gemini/Antigravity: contents[],
// Responses/Codex: input[]). Only an explicit trailing model/assistant turn is
// real prefill and must reach ensureTrailingUserTurn as ROLE.ASSISTANT; every
// other tail (including no role, e.g. a function output) stays undefined so
// the emptied-turn fix still applies.
function detectClientLastRole(body) {
	if (Array.isArray(body?.messages)) return body.messages[body.messages.length - 1]?.role
	const items = Array.isArray(body?.contents)
		? body.contents
		: Array.isArray(body?.input)
			? body.input
			: null
	if (!items) return undefined
	const role = items[items.length - 1]?.role
	return role === ROLE.ASSISTANT || role === GEMINI_ROLE.MODEL ? ROLE.ASSISTANT : undefined
}

// Translate request: source -> openai -> target
export function translateRequest(
	sourceFormat,
	targetFormat,
	model,
	body,
	stream = true,
	credentials = null,
	provider = null,
	reqLogger = null,
	stripList = [],
	connectionId = null,
	_clientTool = null,
) {
	ensureInitialized()
	let result = body
	// Role the client actually ended on, before any translator drops an emptied turn.
	const clientLastRole = detectClientLastRole(body)

	// Strip explicit content types (opt-in via strip[] in PROVIDER_MODELS entry)
	stripContentTypes(result, stripList)

	// Normalize thinking config while preserving user and tool-result turns.
	normalizeThinkingConfig(result)

	// Always ensure tool_calls have id (some providers require it)
	ensureToolCallIds(result)

	// Kiro performs stricter source-aware reconciliation after session replay.
	// The generic helper inserts OpenAI `role: tool` messages, which a direct
	// Claude→Kiro translator cannot consume and which cannot repair partial
	// parallel tool results.
	if (targetFormat !== FORMATS.KIRO) {
		fixMissingToolResponses(result)
	}

	// Capture thinking intent from the original (pre-translation) body, before any
	// format conversion strips/renames the fields. Applied after translation.
	const thinkingIntent = captureThinking(result)

	// Capture session id from the original body (envelope still intact, e.g. antigravity request.sessionId)
	const clientSessionId = captureSessionId(result, credentials, connectionId, targetFormat)
	// Expose to downstream translators (gemini-cli/antigravity envelopes) that run after envelope is stripped
	if (credentials) credentials._clientSessionId = clientSessionId

	// Provider capability threaded into source-to-OpenAI translation, so cache-aware
	// OpenAI targets (DashScope) keep the client's explicit cache_control markers.
	const translationOptions = {
		preserveCacheControl:
			targetFormat === FORMATS.OPENAI && !!PROVIDERS[provider]?.quirks?.preserveCacheControl,
	}

	// If same format, skip translation steps
	if (sourceFormat !== targetFormat) {
		// Direct route: if a translator is registered for this exact source:target
		// pair, use it instead of pivoting through OpenAI. This is lossless for
		// pairs like claude:kiro (avoids the claude->openai->kiro double-hop).
		const directFn = requestRegistryMap().get(`${sourceFormat}:${targetFormat}`)
		if (directFn) {
			result = directFn(model, result, stream, credentials, translationOptions)
		} else {
			// Step 1: source -> openai (if source is not openai)
			if (sourceFormat !== FORMATS.OPENAI) {
				const toOpenAI = requestRegistryMap().get(`${sourceFormat}:${FORMATS.OPENAI}`)
				if (toOpenAI) {
					result = toOpenAI(model, result, stream, credentials, translationOptions)
					// Log OpenAI intermediate format
					reqLogger?.logOpenAIRequest?.(result)
				}
			}

			// Step 2: openai -> target (if target is not openai)
			if (targetFormat !== FORMATS.OPENAI) {
				const fromOpenAI = requestRegistryMap().get(`${FORMATS.OPENAI}:${targetFormat}`)
				if (fromOpenAI) {
					result = fromOpenAI(model, result, stream, credentials)
				}
			}
		}
	}

	// Normalize thinking to the target provider-native format (config-driven, capability-aware).
	// Kiro's GenerateAssistantResponse request does not accept the generic top-level
	// `thinking` field; its translators map thinking intent to KAS-compatible
	// systemPrompt/additionalModelRequestFields instead.
	const kiroThinkingMappedByTranslator =
		targetFormat === FORMATS.KIRO &&
		(sourceFormat === FORMATS.OPENAI || sourceFormat === FORMATS.CLAUDE)
	if (!kiroThinkingMappedByTranslator) {
		applyThinking(targetFormat, model, result, provider, thinkingIntent)
	}

	// Always normalize to clean OpenAI format when target is OpenAI
	// This handles hybrid requests (e.g., OpenAI messages + Claude tools)
	if (targetFormat === FORMATS.OPENAI) {
		result = filterToOpenAIFormat(result, translationOptions)
	}

	// Final step: prepare request for Claude format endpoints
	if (targetFormat === FORMATS.CLAUDE) {
		const apiKey = credentials?.accessToken || credentials?.apiKey || null
		result = prepareClaudeRequest(
			result,
			provider,
			apiKey,
			connectionId,
			credentials?.rawHeaders,
			clientSessionId,
		)
		if (Array.isArray(result?.messages))
			result.messages = ensureTrailingUserTurn(result.messages, clientLastRole)
	}

	// Claude cloaking: rename client tools with CLAUDE_TOOL_SUFFIX (anti-ban)
	// quirk: only providers flagged cloakToolsOnOAuth, and only with an OAuth token
	if (PROVIDERS[provider]?.quirks?.cloakToolsOnOAuth) {
		const apiKey = credentials?.accessToken || credentials?.apiKey || null
		if (apiKey?.includes("sk-ant-oat")) {
			const { body: cloakedBody, toolNameMap } = cloakClaudeTools(result)
			result = cloakedBody
			if (toolNameMap?.size > 0) {
				result._toolNameMap = toolNameMap
			}
		}
	}

	// Antigravity cloaking disabled
	// if (provider === FORMATS.ANTIGRAVITY && body.userAgent !== FORMATS.ANTIGRAVITY) {
	//   const { cloakedBody, toolNameMap } = AntigravityExecutor.cloakTools(result);
	//   result = cloakedBody;
	//   if (toolNameMap?.size > 0) {
	//     result._toolNameMap = toolNameMap;
	//   }
	// }

	return result
}

// Translate response chunk: target -> openai -> source
/**
 * Translated chunk list. Carries one extra enumerable property, set only on the
 * double-hop path, so the stream logger can also record the OpenAI intermediate
 * chunks (see utils/stream.ts).
 */
interface TranslatedResults extends Array<unknown> {
	_openaiIntermediate?: unknown[]
}

export function translateResponse(targetFormat, sourceFormat, chunk, state) {
	ensureInitialized()
	// If same format, return as-is - except the tool name may still be cloaked:
	// translateRequest() suffixes client tools for OAuth-cloaked Claude providers
	// even when no format conversion is needed, so streamed tool_use blocks must
	// be decloaked here or the client sees an unknown ("_ide"-suffixed) tool.
	if (sourceFormat === targetFormat) {
		// Same-format (openai→openai) passthrough: the upstream chunk reaches the
		// client as-is. A fragment that opens a new tool-call index without an id
		// aborts strict OpenAI-compatible clients (#4992) — mint/reuse one first.
		if (state && chunk && typeof chunk === "object") {
			if (!state.streamToolCallIds) state.streamToolCallIds = new Map()
			ensureStreamToolCallIds(chunk, state.streamToolCallIds)
		}
		return [restoreToolNames(decloakStreamChunk(chunk, state?.toolNameMap), state?.toolNameMap)]
	}

	let results = [chunk]
	let openaiResults = null // Store OpenAI intermediate results
	let finalResults: unknown[] = []

	// Direct route: if a response translator is registered for this exact
	// target:source pair, use it instead of pivoting through OpenAI. Mirrors the
	// request-side direct route (e.g. kiro:claude - KiroExecutor already emits
	// OpenAI-shaped chunks, so this converts them straight to Claude SSE).
	const directFn = responseRegistryMap().get(`${targetFormat}:${sourceFormat}`)
	if (directFn) {
		const converted = directFn(chunk, state)
		const directResults = converted ? (Array.isArray(converted) ? converted : [converted]) : []
		return restoreToolNames(directResults, state?.toolNameMap)
	}

	// Step 1: target -> openai (if target is not openai)
	if (targetFormat !== FORMATS.OPENAI) {
		const toOpenAI = responseRegistryMap().get(`${targetFormat}:${FORMATS.OPENAI}`)
		if (toOpenAI) {
			results = []
			const converted = toOpenAI(chunk, state)
			if (converted) {
				results = Array.isArray(converted) ? converted : [converted]
				openaiResults = results // Store OpenAI intermediate
			}
		}
	}

	// Step 2: openai -> source (if source is not openai)
	if (sourceFormat !== FORMATS.OPENAI) {
		const fromOpenAI = responseRegistryMap().get(`${FORMATS.OPENAI}:${sourceFormat}`)
		if (fromOpenAI) {
			finalResults = []
			// EOF must reach the client translator even when the provider translator emits nothing.
			for (const r of chunk === null && results.length === 0 ? [null] : results) {
				const converted = fromOpenAI(r, state)
				if (converted) {
					finalResults.push(...(Array.isArray(converted) ? converted : [converted]))
				}
			}
			results = finalResults
		}
	}

	results = restoreToolNames(results, state?.toolNameMap)

	// Attach OpenAI intermediate results for logging
	if (openaiResults && sourceFormat !== FORMATS.OPENAI && targetFormat !== FORMATS.OPENAI) {
		;(results as TranslatedResults)._openaiIntermediate = openaiResults
	}

	return results
}

// Check if translation needed
export function needsTranslation(sourceFormat, targetFormat) {
	return sourceFormat !== targetFormat
}

// Initialize state for streaming response based on format
export function initState(sourceFormat) {
	// Base state for all formats
	const base = {
		messageId: null,
		model: null,
		textBlockStarted: false,
		// Whitespace seen before any visible text. A block opened for a bare
		// "\n" renders as "…" in Claude Code, so it is held here until real
		// content arrives (see the content branch in openai-to-claude.ts).
		pendingText: "",
		thinkingBlockStarted: false,
		inThinkingBlock: false,
		currentBlockIndex: null,
		toolCalls: new Map(),
		// Tool-call ids already emitted to the client, keyed by tool-call index.
		// A fragment that opens a NEW index without an id breaks strict
		// OpenAI-compatible clients (#4992).
		streamToolCallIds: new Map(),
		finishReason: null,
		finishReasonSent: false,
		usage: null,
		contentBlockIndex: -1,
	}

	// Add openai-responses specific fields
	if (sourceFormat === FORMATS.OPENAI_RESPONSES) {
		return {
			...base,
			seq: 0,
			responseId: `resp_${Date.now()}`,
			created: Math.floor(Date.now() / 1000),
			started: false,
			msgTextBuf: {},
			msgItemAdded: {},
			msgContentAdded: {},
			msgItemDone: {},
			reasoningId: "",
			reasoningIndex: -1,
			reasoningBuf: "",
			reasoningPartAdded: false,
			reasoningDone: false,
			inThinking: false,
			funcArgsBuf: {},
			funcNames: {},
			funcCallIds: {},
			funcItemAdded: {},
			funcArgsDone: {},
			funcItemDone: {},
			customToolNames: new Set<string>(),
			// Chat Completions usage for response.completed. Not state.usage: other translators in
			// the same pipeline overwrite that in their own shapes.
			responsesUsage: null,
			// finish_reason arrived before usage; response.completed waits for the usage chunk.
			completionPending: false,
			completedSent: false,
		}
	}

	return base
}

// Kept for backward compatibility; translators are already registered at import time.
export function initTranslators() {
	ensureInitialized()
}

// Static side-effect imports: each module calls register() at load (works in ESM + bundler).
import "./request/claude-to-openai.ts"
import "./request/openai-to-claude.ts"
import "./request/gemini-to-openai.ts"
import "./request/openai-to-gemini.ts"
import "./request/openai-to-vertex.ts"
import "./request/antigravity-to-openai.ts"
import "./request/openai-responses.ts"
import "./request/openai-to-kiro.ts"
import "./request/openai-to-cursor.ts"
import "./request/openai-to-ollama.ts"
import "./request/openai-to-commandcode.ts"
import "./request/claude-to-kiro.ts"
import "./response/claude-to-openai.ts"
import "./response/openai-to-claude.ts"
import "./response/gemini-to-openai.ts"
import "./response/openai-to-antigravity.ts"
import "./response/openai-responses.ts"
import "./response/kiro-to-openai.ts"
import "./response/cursor-to-openai.ts"
import "./response/ollama-to-openai.ts"
import "./response/commandcode-to-openai.ts"
import "./response/kiro-to-claude.ts"
