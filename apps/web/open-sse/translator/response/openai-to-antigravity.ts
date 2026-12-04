import { parseDataUri } from "../concerns/image.ts"
import { extractReasoningText } from "../concerns/reasoning.ts"
import { extractTextContent } from "../formats/gemini.ts"
import { FORMATS } from "../formats.ts"
import { register } from "../index.ts"
import { GEMINI_FINISH, GEMINI_ROLE, OPENAI_FINISH } from "../schema/index.ts"

// Convert OpenAI SSE chunk to Antigravity SSE format
// Real Antigravity format:
//   data: {"response":{"candidates":[{"content":{"role":"model","parts":[...]}, "finishReason":"STOP"}], "usageMetadata":{...}, "modelVersion":"...", "responseId":"..."}}
// Tool calls: OpenAI sends incremental args across chunks → accumulate and emit ONCE at finish
export function openaiToAntigravityResponse(chunk, state) {
	if (!chunk) {
		if (!state._responseId || state._geminiFinished) return null
		chunk = { choices: [{ delta: {}, finish_reason: OPENAI_FINISH.STOP }] }
	}

	const choice = chunk.choices?.[0]
	if (!choice) {
		if (!chunk.usage || !state._responseId) return null
		state._usage = chunk.usage
		return {
			response: {
				candidates: [],
				responseId: state._responseId,
				modelVersion: state._modelVersion,
				usageMetadata: toGeminiUsage(chunk.usage),
			},
		}
	}

	const delta = choice.delta || {}
	const finishReason = choice.finish_reason

	// Init state
	if (!state._toolCallAccum) state._toolCallAccum = {}
	if (!state._responseId) state._responseId = chunk.id || `resp_${Date.now()}`
	if (!state._modelVersion) state._modelVersion = chunk.model || ""

	const parts = []

	// Thinking/reasoning → thought part (reasoning_content, plus the vendor
	// aliases `reasoning` / `reasoning_details[]` some lanes — OpenCode Free's
	// MiMo route — stream instead; same extraction the Claude/Responses
	// translators use, so an alias-only chunk is not dropped as empty)
	const reasoningText = extractReasoningText(delta)
	if (reasoningText) {
		parts.push({ thought: true, text: reasoningText })
	}

	// Text content
	const text = extractTextContent(delta.content)
	if (text) parts.push({ text })
	for (const image of delta.images || []) {
		const data = parseDataUri(image.image_url?.url)
		if (data) parts.push({ inlineData: { mimeType: data.mimeType, data: data.base64 } })
	}

	// Accumulate tool calls silently (no emit until finish)
	if (delta.tool_calls) {
		for (const tc of delta.tool_calls) {
			const idx = tc.index ?? 0
			if (!state._toolCallAccum[idx]) {
				state._toolCallAccum[idx] = { id: "", name: "", arguments: "" }
			}
			const accum = state._toolCallAccum[idx]
			if (tc.id) accum.id = tc.id
			if (tc.function?.name) accum.name += tc.function.name
			if (tc.function?.arguments) accum.arguments += tc.function.arguments
		}
		// Skip emit - wait for finish_reason
		if (parts.length === 0 && !finishReason) return null
	}

	// On finish, emit accumulated tool calls as complete functionCall parts
	if (finishReason) {
		const indices = Object.keys(state._toolCallAccum)
		for (const idx of indices) {
			const accum = state._toolCallAccum[idx]
			let args = {}
			try {
				args = JSON.parse(accum.arguments)
			} catch {
				/* empty */
			}
			// Restore original tool name if it was prefixed during cloaking
			const originalName = state.toolNameMap?.get(accum.name) || accum.name
			parts.push({
				functionCall: {
					...(accum.id ? { id: accum.id } : {}),
					name: originalName,
					args,
				},
			})
		}
	}

	if (finishReason) {
		state._toolCallAccum = {}
		state._geminiFinished = true
	}

	// Skip empty non-finish chunks
	if (parts.length === 0 && !finishReason) return null

	// Ensure at least empty text part on finish with no content
	if (parts.length === 0 && finishReason) {
		parts.push({ text: "" })
	}

	// Build candidate
	const candidate: { content: { role: string; parts: unknown[] }; finishReason?: unknown } = {
		content: { role: GEMINI_ROLE.MODEL, parts },
	}

	// Finish reason mapping
	if (finishReason) {
		const reasonMap = {
			[OPENAI_FINISH.STOP]: GEMINI_FINISH.STOP,
			[OPENAI_FINISH.LENGTH]: GEMINI_FINISH.MAX_TOKENS,
			[OPENAI_FINISH.TOOL_CALLS]: GEMINI_FINISH.STOP,
			[OPENAI_FINISH.CONTENT_FILTER]: GEMINI_FINISH.SAFETY,
		}
		candidate.finishReason = reasonMap[finishReason] || GEMINI_FINISH.STOP
	}

	// Build response
	const response: {
		candidates: (typeof candidate)[]
		modelVersion: unknown
		responseId: unknown
		usageMetadata?: {
			promptTokenCount: unknown
			candidatesTokenCount: unknown
			totalTokenCount: unknown
			thoughtsTokenCount?: unknown
			cachedContentTokenCount?: unknown
		}
	} = {
		candidates: [candidate],
		modelVersion: state._modelVersion,
		responseId: state._responseId,
	}

	// Usage metadata
	const usage = chunk.usage || state._usage
	if (usage) response.usageMetadata = toGeminiUsage(usage)

	return { response }
}

// Register
register(FORMATS.OPENAI, FORMATS.ANTIGRAVITY, null, openaiToAntigravityResponse)

function toGeminiUsage(usage) {
	const thoughts = usage.completion_tokens_details?.reasoning_tokens || 0
	return {
		promptTokenCount: usage.prompt_tokens || 0,
		candidatesTokenCount: Math.max(0, (usage.completion_tokens || 0) - thoughts),
		totalTokenCount:
			usage.total_tokens ?? (usage.prompt_tokens || 0) + (usage.completion_tokens || 0),
		...(thoughts > 0 ? { thoughtsTokenCount: thoughts } : {}),
		...(usage.prompt_tokens_details?.cached_tokens > 0
			? { cachedContentTokenCount: usage.prompt_tokens_details.cached_tokens }
			: {}),
	}
}

// Native Gemini clients expect the GenerateContentResponse without the Cloud Code wrapper.
export function openaiToGeminiResponse(chunk, state) {
	return openaiToAntigravityResponse(chunk, state)?.response || null
}
register(FORMATS.OPENAI, FORMATS.GEMINI, null, openaiToGeminiResponse)
register(FORMATS.OPENAI, FORMATS.GEMINI_CLI, null, openaiToGeminiResponse)
register(FORMATS.OPENAI, FORMATS.VERTEX, null, openaiToGeminiResponse)
