import { FORMATS } from "../formats.ts"
import { CLAUDE_BLOCK, MODEL_FALLBACK, RESPONSES_ITEM, ROLE } from "../schema/index.ts"
import { fromOpenAIFinish } from "./finishReason.ts"
import { coerceJsonOutput } from "./jsonGuard.ts"

/**
 * Sanitize an upstream tool call ID to match Anthropic's `^[a-zA-Z0-9_-]+$` constraint.
 */
export function sanitizeClaudeToolId(rawId, fallback) {
	if (typeof rawId === "string" && rawId.trim()) {
		const cleaned = rawId.trim().replace(/[^a-zA-Z0-9_-]/g, "_")
		if (cleaned) return cleaned
	}
	return fallback
}

/**
 * Append a streaming tool-call argument fragment, replacing empty placeholder
 * objects (`"{}"` / `"null"`) that some OpenAI gateways send on the first chunk.
 */
export function appendToolArgsText(current, extra) {
	if (extra === undefined || extra === null) return current || ""
	const fragment = typeof extra === "string" ? extra : JSON.stringify(extra)
	if (!fragment) return current || ""
	const base = current || ""
	const trimmed = base.trim()
	if ((trimmed === "{}" || trimmed === "null") && fragment.trim()) {
		return fragment
	}
	return base + fragment
}

/**
 * Promote `"stop"` (or missing reason) to `"tool_calls"` when tool calls are present
 * so Claude clients receive `stop_reason: "tool_use"` instead of `"end_turn"`.
 */
export function resolveOpenAIToolFinishReason(finishReason, hasToolCalls) {
	if (hasToolCalls && (!finishReason || finishReason === "stop")) {
		return "tool_calls"
	}
	return finishReason
}

/**
 * Parse OpenAI tool-call arguments into a plain object for Claude `tool_use.input`.
 * Unwraps double-serialized JSON strings and repairs malformed/truncated JSON via
 * jsonGuard, failing open to `{}` when unrecoverable.
 */
export function parseClaudeToolArgs(value) {
	if (!value) return {}
	if (typeof value === "object") {
		return Array.isArray(value) ? {} : value
	}
	if (typeof value !== "string") return {}

	let current = value
	for (let depth = 0; depth < 2; depth++) {
		try {
			const parsed = JSON.parse(current)
			if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
				return parsed
			}
			if (typeof parsed === "string" && parsed.trim()) {
				current = parsed
				continue
			}
			return {}
		} catch {
			const coerced = coerceJsonOutput(current)
			if (!coerced) return {}
			if (coerced.value && typeof coerced.value === "object" && !Array.isArray(coerced.value)) {
				return coerced.value
			}
			if (typeof coerced.value === "string" && coerced.value.trim()) {
				current = coerced.value
				continue
			}
			return {}
		}
	}
	return {}
}

export function openAICompletionToClaudeMessage(responseBody) {
	if (!responseBody?.choices?.[0]) return responseBody
	const choice = responseBody.choices[0]
	const message = choice.message || {}
	const content = []

	// `reasoning` (string) is the vendor alias some OpenAI-compatible upstreams use (SenseNova, OpenRouter).
	const reasoning =
		message.reasoning_content ||
		message.provider_specific_fields?.reasoning_content ||
		(typeof message.reasoning === "string" ? message.reasoning : "")
	if (reasoning) {
		content.push({ type: CLAUDE_BLOCK.THINKING, thinking: reasoning })
	}
	if (typeof message.content === "string" && message.content.length > 0) {
		content.push({ type: CLAUDE_BLOCK.TEXT, text: message.content })
	}
	const toolCalls = Array.isArray(message.tool_calls) ? message.tool_calls : []
	for (const toolCall of toolCalls) {
		const fn = toolCall.function || {}
		content.push({
			type: CLAUDE_BLOCK.TOOL_USE,
			id: sanitizeClaudeToolId(toolCall.id, `toolu_${Date.now()}_${content.length}`),
			name: fn.name || toolCall.name || "",
			input: parseClaudeToolArgs(fn.arguments ?? toolCall.arguments),
		})
	}
	if (content.length === 0) content.push({ type: CLAUDE_BLOCK.TEXT, text: "" })

	const usage = responseBody.usage || {}
	const inputTokens = usage.prompt_tokens ?? usage.input_tokens ?? 0
	const cacheReadTokens =
		usage.prompt_tokens_details?.cached_tokens ??
		usage.cache_read_input_tokens ??
		usage.cached_tokens ??
		0
	const cacheCreationTokens =
		usage.prompt_tokens_details?.cache_creation_tokens ?? usage.cache_creation_input_tokens ?? 0
	const effectiveFinish = resolveOpenAIToolFinishReason(choice.finish_reason, toolCalls.length > 0)
	return {
		id: String(responseBody.id || `msg_${Date.now()}`).replace(/^chatcmpl-/, ""),
		type: RESPONSES_ITEM.MESSAGE,
		role: ROLE.ASSISTANT,
		model: responseBody.model || MODEL_FALLBACK,
		content,
		stop_reason: fromOpenAIFinish(effectiveFinish, FORMATS.CLAUDE),
		stop_sequence: null,
		usage: {
			input_tokens: Math.max(0, inputTokens - cacheReadTokens - cacheCreationTokens),
			output_tokens: usage.completion_tokens || usage.output_tokens || 0,
			...(cacheReadTokens > 0 ? { cache_read_input_tokens: cacheReadTokens } : {}),
			...(cacheCreationTokens > 0 ? { cache_creation_input_tokens: cacheCreationTokens } : {}),
			// A provider that never reports counts (Kiro) leaves an estimate here.
			// Say so, or the client prices a guess as a measurement.
			...(usage.estimated === true ? { estimated: true } : {}),
		},
	}
}
