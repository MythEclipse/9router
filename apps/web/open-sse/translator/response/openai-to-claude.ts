import {
	appendToolArgsText,
	parseClaudeToolArgs,
	resolveOpenAIToolFinishReason,
	sanitizeClaudeToolId,
} from "../concerns/claudeMessage.ts"
import { fromOpenAIFinish } from "../concerns/finishReason.ts"
import { extractReasoningText } from "../concerns/reasoning.ts"
import { fallbackToolCallId } from "../concerns/toolCall.ts"
import { coerceDeclaredTypes } from "../concerns/toolCallRescue.ts"
import { extractTextContent } from "../formats/gemini.ts"
import { FORMATS } from "../formats.ts"
import { register } from "../index.ts"
import { CLAUDE_BLOCK, MODEL_FALLBACK, ROLE } from "../schema/index.ts"

// Legacy "proxy_" prefix used by older request translators. Response strips it
// defensively so tool names from such turns resolve back (e.g. proxy_Read → Read
// for arg sanitization). Current request translator emits no prefix ("") - strip
// is then a no-op. Kept intentionally; do NOT couple to request's empty prefix.
const CLAUDE_OAUTH_TOOL_PREFIX = "proxy_"

function stripToolPrefix(name) {
	if (!name || typeof name !== "string") return ""
	return name.startsWith(CLAUDE_OAUTH_TOOL_PREFIX)
		? name.slice(CLAUDE_OAUTH_TOOL_PREFIX.length)
		: name
}

// Sanitize tool call arguments to fix bad params from non-Anthropic models
function sanitizeToolArgs(toolName, argsJson, schema) {
	const name = stripToolPrefix(toolName)
	let args = parseClaudeToolArgs(argsJson)
	if (name === "Read" || name.toLowerCase() === "read") sanitizeReadArgs(args)
	// The client validates this call against the schema it declared, so that
	// schema is the authority on shape. A parameter the model serialised as a
	// JSON string where an array/object was declared is un-stringified here —
	// otherwise the client rejects the call and retries it forever.
	args = coerceDeclaredTypes(args, schema)
	return JSON.stringify(args)
}

function sanitizeReadArgs(args) {
	if (typeof args.limit === "string" && /^\d+$/.test(args.limit)) args.limit = Number(args.limit)
	if (typeof args.offset === "string" && /^-?\d+$/.test(args.offset))
		args.offset = Number(args.offset)

	if (typeof args.limit === "number") {
		if (args.limit > 2000) args.limit = 2000
		if (args.limit < 1) delete args.limit
	}
	if (typeof args.offset === "number" && args.offset < 0) args.offset = 0

	if ("pages" in args && !isValidPdfPagesArg(args.file_path, args.pages)) {
		delete args.pages
	}
}

function isValidPdfPagesArg(filePath, pages) {
	return (
		typeof filePath === "string" &&
		filePath.toLowerCase().endsWith(".pdf") &&
		typeof pages === "string" &&
		/^\d+(?:-\d+)?$/.test(pages)
	)
}

// Helper: stop thinking block if started
function stopThinkingBlock(state, results) {
	if (!state.thinkingBlockStarted) return
	results.push({
		type: "content_block_stop",
		index: state.thinkingBlockIndex,
	})
	state.thinkingBlockStarted = false
	state.thinkingBlockClosed = true
}

// Helper: stop text block if started
function stopTextBlock(state, results) {
	if (!state.textBlockStarted || state.textBlockClosed) return
	state.textBlockClosed = true
	results.push({
		type: "content_block_stop",
		index: state.textBlockIndex,
	})
	state.textBlockStarted = false
}

function trackOpenAIUsage(chunk, state) {
	if (!chunk.usage || typeof chunk.usage !== "object") return
	const promptTokens = typeof chunk.usage.prompt_tokens === "number" ? chunk.usage.prompt_tokens : 0
	const outputTokens =
		typeof chunk.usage.completion_tokens === "number" ? chunk.usage.completion_tokens : 0

	// Extract cache tokens from prompt_tokens_details
	const cachedTokens = chunk.usage.prompt_tokens_details?.cached_tokens
	const cacheCreationTokens = chunk.usage.prompt_tokens_details?.cache_creation_tokens
	const cacheReadTokens = typeof cachedTokens === "number" ? cachedTokens : 0
	const cacheCreateTokens = typeof cacheCreationTokens === "number" ? cacheCreationTokens : 0

	// input_tokens = prompt_tokens - cached_tokens - cache_creation_tokens
	// Because OpenAI's prompt_tokens includes all prompt-side tokens
	const inputTokens = promptTokens - cacheReadTokens - cacheCreateTokens

	state.usage = {
		input_tokens: inputTokens,
		output_tokens: outputTokens,
		...(cacheReadTokens > 0 ? { cache_read_input_tokens: cacheReadTokens } : {}),
		...(cacheCreateTokens > 0 ? { cache_creation_input_tokens: cacheCreateTokens } : {}),
	}
}

function ensureMessageStarted(chunk, state, results) {
	if (state.messageStartSent) return
	state.messageStartSent = true
	state.messageId = chunk.id?.replace("chatcmpl-", "") || `msg_${Date.now()}`
	if (!state.messageId || state.messageId === "chat" || state.messageId.length < 8) {
		state.messageId =
			chunk.extend_fields?.requestId || chunk.extend_fields?.traceId || `msg_${Date.now()}`
	}
	state.model = chunk.model || MODEL_FALLBACK
	state.nextBlockIndex = state.nextBlockIndex ?? 0
	results.push({
		type: "message_start",
		message: {
			id: state.messageId,
			type: "message",
			role: ROLE.ASSISTANT,
			model: state.model,
			content: [],
			stop_reason: null,
			stop_sequence: null,
			usage: { input_tokens: 0, output_tokens: 0 },
		},
	})
}

function ensureToolBlockStarted(toolInfo, state, results) {
	if (toolInfo.blockStarted) return
	stopThinkingBlock(state, results)
	stopTextBlock(state, results)
	state.nextBlockIndex = state.nextBlockIndex ?? 0
	const toolBlockIndex = state.nextBlockIndex++
	toolInfo.blockIndex = toolBlockIndex
	toolInfo.blockStarted = true
	results.push({
		type: "content_block_start",
		index: toolBlockIndex,
		content_block: {
			type: CLAUDE_BLOCK.TOOL_USE,
			id: toolInfo.id,
			name: stripToolPrefix(toolInfo.name),
			input: {},
		},
	})
}

function flushToolCall(idx, state, results) {
	const toolInfo = state.toolCalls?.get(idx)
	if (!toolInfo) return false
	ensureToolBlockStarted(toolInfo, state, results)

	const buffered = state.toolArgBuffers?.get(idx)
	const trimmed = typeof buffered === "string" ? buffered.trim() : ""
	const declared = state.toolSchemas?.get(String(toolInfo.name).toLowerCase())
	const partialJson = trimmed ? sanitizeToolArgs(toolInfo.name, buffered, declared?.schema) : "{}"

	results.push({
		type: "content_block_delta",
		index: toolInfo.blockIndex,
		delta: { type: "input_json_delta", partial_json: partialJson },
	})
	results.push({
		type: "content_block_stop",
		index: toolInfo.blockIndex,
	})

	state.toolCalls.delete(idx)
	state.toolArgBuffers?.delete(idx)
	return true
}

function flushAllToolCalls(state, results) {
	if (!state.toolCalls || state.toolCalls.size === 0) return false
	let flushedAny = false
	for (const idx of [...state.toolCalls.keys()]) {
		if (flushToolCall(idx, state, results)) flushedAny = true
	}
	return flushedAny
}

function emitMessageFinish(state, results, finishReason) {
	const resolvedReason = resolveOpenAIToolFinishReason(finishReason, state.hadToolCalls) || "stop"
	state.finishReason = resolvedReason
	state.messageStopped = true
	const finalUsage = state.usage || { input_tokens: 0, output_tokens: 0 }
	results.push({
		type: "message_delta",
		delta: { stop_reason: convertFinishReason(resolvedReason) },
		usage: finalUsage,
	})
	results.push({ type: "message_stop" })
}

// Convert OpenAI stream chunk to Claude format
export function openaiToClaudeResponse(chunk, state) {
	// End-of-stream flush: stream.js calls translateResponse(..., null, state)
	// when the upstream body closes ([DONE], final buffer flush, or a relay that
	// dropped the connection mid-stream — e.g. the Vercel relays' 25s
	// FUNCTION_INVOCATION_TIMEOUT). If the upstream never sent a finish frame,
	// close any open text/thinking/tool blocks and emit message_delta + message_stop
	// so buffered tool arguments are never lost.
	if (!chunk) {
		if (!state?.messageStartSent || state.messageStopped) return null

		const results = []
		stopThinkingBlock(state, results)
		stopTextBlock(state, results)
		flushAllToolCalls(state, results)
		emitMessageFinish(state, results, state.finishReason || "stop")
		return results
	}

	// Usage-only terminal frame (choices: []) or delta-less keep-alive frame
	// (choices[0].delta == null with no finish_reason). Frames that DO carry
	// choices[0].finish_reason fall through to the main path below even when
	// delta is null so buffered tool calls and stop_reason are flushed properly.
	if (!chunk.choices?.length || (!chunk.choices[0].delta && !chunk.choices[0].finish_reason)) {
		const results = []
		trackOpenAIUsage(chunk, state)

		const emptyChoicesTerminal = !chunk.choices?.length
		const alreadyStopped = state.finishReason || state.messageStopped

		// First chunk - ALWAYS send message_start first
		ensureMessageStarted(chunk, state, results)

		// Empty-choices = terminal usage frame: close any open blocks (including
		// buffered tool calls), or synthesize an empty text block if nothing was emitted.
		if (emptyChoicesTerminal && !alreadyStopped) {
			const hadAnyBlock = Boolean(
				state.textBlockStarted ||
					state.textBlockClosed ||
					state.thinkingBlockStarted ||
					state.thinkingBlockClosed ||
					state.toolCalls?.size ||
					state.hadToolCalls,
			)
			stopThinkingBlock(state, results)
			stopTextBlock(state, results)
			flushAllToolCalls(state, results)

			if (!hadAnyBlock) {
				state.nextBlockIndex = state.nextBlockIndex ?? 0
				state.textBlockIndex = state.nextBlockIndex++
				state.textBlockStarted = true
				state.textBlockClosed = false
				results.push({
					type: "content_block_start",
					index: state.textBlockIndex,
					content_block: { type: CLAUDE_BLOCK.TEXT, text: "" },
				})
				stopTextBlock(state, results)
			}

			emitMessageFinish(state, results, "stop")
		}

		return results.length > 0 ? results : null
	}

	const results = []
	const choice = chunk.choices[0]
	const delta = choice.delta || {}

	// Track usage from OpenAI chunk if available
	trackOpenAIUsage(chunk, state)

	// First chunk - ALWAYS send message_start first
	ensureMessageStarted(chunk, state, results)

	// Handle reasoning (thinking) across vendor shapes - GLM/DeepSeek/Qwen/MiniMax/etc.
	const reasoningContent = extractReasoningText(delta)
	if (reasoningContent) {
		stopTextBlock(state, results)

		if (!state.thinkingBlockStarted) {
			state.nextBlockIndex = state.nextBlockIndex ?? 0
			state.thinkingBlockIndex = state.nextBlockIndex++
			state.thinkingBlockStarted = true
			results.push({
				type: "content_block_start",
				index: state.thinkingBlockIndex,
				content_block: { type: CLAUDE_BLOCK.THINKING, thinking: "" },
			})
		}

		results.push({
			type: "content_block_delta",
			index: state.thinkingBlockIndex,
			delta: { type: "thinking_delta", thinking: reasoningContent },
		})
	}

	// Handle regular content. Mistral streams `content` as an array of parts with thinking
	// next to text, and the Anthropic stream protocol requires a string in text_delta —
	// copying the array through gave Claude-format clients an array and leaked reasoning
	// into visible text.
	const textContent = extractTextContent(delta?.content)
	if (textContent) {
		stopThinkingBlock(state, results)

		// A provider that separates turns with a bare "\n" used to open a text
		// block for it. The client renders a whitespace-only text block as "…",
		// so Claude Code showed one between every pair of tool calls. Hold the
		// leading whitespace until something visible arrives; whitespace that
		// follows real text is forwarded untouched, so "a" + " b" still reads
		// as "a b".
		let contentToEmit: string | null = textContent
		if (!state.textBlockStarted) {
			const pending = `${state.pendingText || ""}${textContent}`
			if (!/\S/.test(pending)) {
				state.pendingText = pending
				contentToEmit = null
			} else {
				state.pendingText = ""
				contentToEmit = pending
			}
		}

		if (contentToEmit !== null) {
			if (!state.textBlockStarted) {
				state.nextBlockIndex = state.nextBlockIndex ?? 0
				state.textBlockIndex = state.nextBlockIndex++
				state.textBlockStarted = true
				state.textBlockClosed = false
				results.push({
					type: "content_block_start",
					index: state.textBlockIndex,
					content_block: { type: CLAUDE_BLOCK.TEXT, text: "" },
				})
			}

			results.push({
				type: "content_block_delta",
				index: state.textBlockIndex,
				delta: { type: "text_delta", text: contentToEmit },
			})
		}
	}

	// Tool calls
	if (Array.isArray(delta?.tool_calls)) {
		if (!state.toolCalls) state.toolCalls = new Map()
		if (!state.toolArgBuffers) state.toolArgBuffers = new Map()

		for (const tc of delta.tool_calls) {
			if (!tc || typeof tc !== "object") continue
			const idx = tc.index ?? 0
			const existing = state.toolCalls.get(idx)

			// Some OpenAI-compatible providers reuse index 0 across sequential tool calls
			// with a new tc.id; close the prior tool block before opening the next one so
			// their argument JSON strings never concatenate into corrupted JSON.
			if (existing && tc.id && existing.rawId && existing.rawId !== tc.id) {
				flushToolCall(idx, state, results)
			}

			let toolInfo = state.toolCalls.get(idx)
			if (!toolInfo) {
				const rawName = tc.function?.name || tc.name || ""
				const cleanName = stripToolPrefix(rawName)
				toolInfo = {
					id: sanitizeClaudeToolId(tc.id, fallbackToolCallId(idx)),
					rawId: tc.id || null,
					name: cleanName,
					blockIndex: null,
					blockStarted: false,
				}
				state.toolCalls.set(idx, toolInfo)
				state.hadToolCalls = true
				if (cleanName) {
					ensureToolBlockStarted(toolInfo, state, results)
				}
			} else {
				if (tc.id && !toolInfo.rawId) {
					toolInfo.rawId = tc.id
					if (!toolInfo.blockStarted) {
						toolInfo.id = sanitizeClaudeToolId(tc.id, toolInfo.id)
					}
				}
				const rawName = tc.function?.name || tc.name || ""
				if (rawName && !toolInfo.blockStarted) {
					toolInfo.name = stripToolPrefix(`${toolInfo.name}${rawName}`)
					if (toolInfo.name) {
						ensureToolBlockStarted(toolInfo, state, results)
					}
				}
			}

			const rawArgs = tc.function?.arguments !== undefined ? tc.function.arguments : tc.arguments
			if (rawArgs !== undefined && rawArgs !== null) {
				state.toolArgBuffers.set(idx, appendToolArgsText(state.toolArgBuffers.get(idx), rawArgs))
			}
		}
	}

	// Finish
	if (choice.finish_reason && !state.messageStopped) {
		stopThinkingBlock(state, results)
		stopTextBlock(state, results)
		flushAllToolCalls(state, results)
		emitMessageFinish(state, results, choice.finish_reason)
	}

	return results.length > 0 ? results : null
}

const convertFinishReason = (reason) => fromOpenAIFinish(reason, "claude")

// Register
register(FORMATS.OPENAI, FORMATS.CLAUDE, null, openaiToClaudeResponse)
