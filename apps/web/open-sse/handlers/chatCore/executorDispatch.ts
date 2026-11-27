import { BODY_SNIFF_DEADLINE_MS } from "../../config/runtimeConfig.ts"
import {
	collectJsonFrames,
	isEventStreamResponse,
	looksLikeSseText,
	sniffResponseBody,
} from "../../transformer/jsonToStreamConverter.ts"
import { isToolCallRejection } from "../../translator/concerns/toolCallFallback.ts"
import { parseUpstreamError } from "../../utils/error.ts"
import { takeRenamedToolNames } from "../../utils/opencodeFingerprint.ts"
import { tryToolFallback } from "./executorDispatchFallback.ts"
import { recordUpstreamError } from "./executorDispatchRecord.ts"
import { tryRefreshRetry } from "./executorDispatchRefresh.ts"
import { retryMalformedResponse } from "./executorDispatchRetry.ts"
import { executorThrowResult } from "./executorDispatchThrow.ts"
import type { LogSink } from "./options.ts"

const MAX_PARSE_RETRY_JSON_BYTES = 5 * 1024 * 1024

async function readRemainingTextBounded(
	response: Response,
	maxBytes: number,
): Promise<{ text: string; tooLarge: boolean } | null> {
	const reader = response.body?.getReader?.()
	if (!reader) return null
	const decoder = new TextDecoder()
	let totalBytes = 0
	let text = ""
	try {
		while (true) {
			const { done, value } = await reader.read()
			if (done) {
				text += decoder.decode()
				return { text, tooLarge: false }
			}
			totalBytes += value?.byteLength || 0
			if (totalBytes > maxBytes) {
				await reader.cancel().catch(() => {})
				return { text: "", tooLarge: true }
			}
			text += decoder.decode(value, { stream: true })
		}
	} catch {
		return null
	}
}

function isValidJsonOrNdjson(text: string): boolean {
	try {
		JSON.parse(text)
		return true
	} catch {
		const lines = text
			.split("\n")
			.map((line) => line.trim())
			.filter(Boolean)
		if (lines.length <= 1) return false
		try {
			for (const line of lines) JSON.parse(line)
			return true
		} catch {
			return false
		}
	}
}

/**
 * Check a successful buffered upstream response before handing it to a parser.
 * Streaming responses are deliberately checked only when the client has not
 * received a stream yet; once bytes are sent, replaying the request would
 * duplicate a partial answer.
 *
 * The inspection is BOUNDED and operates on a clone so the caller's response
 * body is never locked or consumed.
 */
export async function responseBodyNeedsParseRetry(response) {
	// HTTP failures (including rate limits and upstream 5xx responses) must
	// follow the normal error/fallback path, never the malformed-body replay.
	if (!response?.ok || response.status >= 400) return false
	if (!response || typeof response.clone !== "function") return true
	if (isEventStreamResponse(response)) {
		// A declared SSE body is never malformed for being a stream. Whether it
		// carries usable frames is decided downstream by the stream parser, which
		// can still fall back - and doing it here would mean draining the stream.
		return false
	}
	const cloned = response.clone()
	let sniffed: Awaited<ReturnType<typeof sniffResponseBody>> | null = null
	let text = ""
	try {
		sniffed = await sniffResponseBody(cloned, { deadlineMs: BODY_SNIFF_DEADLINE_MS })
		text = sniffed.prefix
	} catch {
		return true
	}
	try {
		if (!text.trim()) return true
		if (looksLikeSseText(text)) {
			const frames = collectJsonFrames(text)
			if (frames.some((frame) => frame?.error || frame?.type === "error")) return false
			return frames.length === 0
		}
		try {
			JSON.parse(text)
			// Valid JSON (including HTTP 200 error envelopes): preserve for the regular parser.
			return false
		} catch {
			if (sniffed?.kind === "json") {
				const full = await readRemainingTextBounded(sniffed.response, MAX_PARSE_RETRY_JSON_BYTES)
				if (full?.tooLarge) return false
				if (!full) return true
				return !isValidJsonOrNdjson(full.text)
			}
			return true
		}
	} finally {
		await sniffed?.response?.body?.cancel?.().catch(() => {})
	}
}

/** Everything the dispatch step needs to call the executor and interpret the answer. */
export interface ExecutorDispatchContext {
	executor: any
	provider: string
	model: string
	trackedModel: string
	translatedBody: Record<string, unknown>
	stream: boolean
	credentials: Record<string, unknown>
	/** The resolved per-session id; forwarded to the executor on every retry. */
	sessionSeed: string
	clientTool: string | null
	proxyOptions: Record<string, unknown>
	providerOverrides: unknown
	targetFormat: string
	reqLogger: any
	reqTag: string
	log?: LogSink
	requestStartTime: number
	connectionId?: string
	requestedModel?: string
	apiKey?: string
	clientRawRequest?: { endpoint?: string; [key: string]: unknown }
	body: Record<string, unknown>
	pxpipeSummary: Record<string, unknown> | null
	toolCallFallbackEnabled?: boolean
	/** Set by the dispatch step when a refresh/re-dispatch renamed tools. */
	toolNameMap?: Map<string, unknown>
	/** Non-streaming clients (or streaming requests that never asked for SSE). */
	clientRequestedStreaming: boolean
	onCredentialsRefreshed?: (credentials: Record<string, unknown>) => void | Promise<void>
	streamController: {
		signal: AbortSignal
		handleError(error: unknown): void
		[key: string]: unknown
	}
	hideError?: boolean
}

type DispatchSuccess = {
	kind: "response"
	providerResponse: any
	providerUrl: any
	providerHeaders: any
	finalBody: any
	providerResponseFormat: string
	toolNameMap: any
}

/** The executor threw, the client aborted, or the upstream answered with an error. */
export type ExecutorDispatchResult = DispatchSuccess | { kind: "return"; result: unknown }

/**
 * Dispatch → refresh-retry → malformed-body retry → tool-fallback retry.
 *
 * Returns either a usable upstream `Response` or `{ kind: "return" }` carrying
 * the exact `Result` the handler must hand back to its caller. Every usage /
 * pending / request-log write that belongs to a failure happens here so the
 * caller's remaining job is purely response shaping.
 */
export async function dispatchExecutor(
	ctx: ExecutorDispatchContext,
): Promise<ExecutorDispatchResult> {
	const {
		executor,
		provider,
		model,
		trackedModel,
		translatedBody,
		stream,
		credentials,
		log,
		reqTag,
		reqLogger,
		proxyOptions,
		providerOverrides,
		clientTool,
		sessionSeed,
	} = ctx
	const {
		targetFormat,
		requestStartTime,
		connectionId,
		requestedModel,
		apiKey,
		clientRawRequest,
		body,
		pxpipeSummary,
		toolCallFallbackEnabled,
		hideError,
		streamController,
	} = ctx
	let { toolNameMap } = ctx

	// Execute request
	let providerResponse, providerUrl, providerHeaders, finalBody
	// Most executors return their registry format. Cursor AgentService is an
	// exception: it is decoded by the executor into OpenAI-compatible output.
	let providerResponseFormat = targetFormat
	try {
		const result = await executor.execute({
			model,
			body: translatedBody,
			stream,
			credentials,
			providerSessionId: sessionSeed,
			clientTool,
			signal: streamController.signal,
			log,
			reqTag,
			proxyOptions,
			providerOverrides,
		})
		providerResponse = result.response
		providerUrl = result.url
		providerHeaders = result.headers
		finalBody = result.transformedBody
		providerResponseFormat = result.responseFormat || targetFormat
		const renamedToolNames = takeRenamedToolNames(translatedBody)
		if (renamedToolNames?.size) {
			toolNameMap = new Map([...(toolNameMap || []), ...renamedToolNames])
		}
		reqLogger.logTargetRequest(providerUrl, providerHeaders, finalBody)
	} catch (error) {
		return await executorThrowResult(ctx, error as Error)
	}

	{
		const _refreshState = {
			ctx,
			executor,
			providerResponse,
			credentials,
			log,
			reqTag,
			provider,
			model,
			translatedBody,
			stream,
			sessionSeed,
			clientTool,
			streamController,
			proxyOptions,
			providerOverrides,
			targetFormat,
			providerUrl,
			providerResponseFormat,
		}
		const _refreshed = await tryRefreshRetry(_refreshState)
		providerResponse = _refreshed.providerResponse
		providerUrl = _refreshed.providerUrl
		providerResponseFormat = _refreshed.providerResponseFormat
	}
	const _retryState = {
		providerResponse,
		providerUrl,
		providerHeaders,
		finalBody,
		providerResponseFormat,
	}
	await retryMalformedResponse({
		..._retryState,
		executor,
		model,
		translatedBody,
		stream,
		credentials,
		sessionSeed,
		clientTool,
		streamController,
		log,
		proxyOptions,
		providerOverrides,
		reqLogger,
		provider,
		targetFormat,
		set providerResponse(v) {
			_retryState.providerResponse = v
		},
		set providerUrl(v) {
			_retryState.providerUrl = v
		},
		set providerHeaders(v) {
			_retryState.providerHeaders = v
		},
		set finalBody(v) {
			_retryState.finalBody = v
		},
		set providerResponseFormat(v) {
			_retryState.providerResponseFormat = v
		},
	})
	providerResponse = _retryState.providerResponse
	providerUrl = _retryState.providerUrl
	providerHeaders = _retryState.providerHeaders
	finalBody = _retryState.finalBody
	providerResponseFormat = _retryState.providerResponseFormat

	// Non-streaming responses are fully buffered before reaching the caller, so
	// an invalid document can be retried safely. For a streaming client, only
	// retry a non-SSE response before its first byte is forwarded.
	if (providerResponse?.ok && !ctx.clientRequestedStreaming) {
		await retryMalformedResponse({
			..._retryState,
			executor,
			model,
			translatedBody,
			stream,
			credentials,
			sessionSeed,
			clientTool,
			streamController,
			log,
			proxyOptions,
			providerOverrides,
			reqLogger,
			provider,
			targetFormat,
			set providerResponse(v) {
				_retryState.providerResponse = v
			},
			set providerUrl(v) {
				_retryState.providerUrl = v
			},
			set providerHeaders(v) {
				_retryState.providerHeaders = v
			},
			set finalBody(v) {
				_retryState.finalBody = v
			},
			set providerResponseFormat(v) {
				_retryState.providerResponseFormat = v
			},
		})
		providerResponse = _retryState.providerResponse
		providerUrl = _retryState.providerUrl
		providerHeaders = _retryState.providerHeaders
		finalBody = _retryState.finalBody
		providerResponseFormat = _retryState.providerResponseFormat
	} else if (providerResponse?.ok && stream) {
		// Bounded look, not a full drain: reading a clone to completion here would
		// buffer the whole generation before the client saw its first token.
		const sniffed = await sniffResponseBody(providerResponse)
		providerResponse = sniffed.response
		const looksLikeSse = sniffed.kind === "sse" || looksLikeSseText(sniffed.prefix)
		if (!looksLikeSse) {
			await retryMalformedResponse({
				..._retryState,
				executor,
				model,
				translatedBody,
				stream,
				credentials,
				sessionSeed,
				clientTool,
				streamController,
				log,
				proxyOptions,
				providerOverrides,
				reqLogger,
				provider,
				targetFormat,
				set providerResponse(v) {
					_retryState.providerResponse = v
				},
				set providerUrl(v) {
					_retryState.providerUrl = v
				},
				set providerHeaders(v) {
					_retryState.providerHeaders = v
				},
				set finalBody(v) {
					_retryState.finalBody = v
				},
				set providerResponseFormat(v) {
					_retryState.providerResponseFormat = v
				},
			})
			providerResponse = _retryState.providerResponse
			providerUrl = _retryState.providerUrl
			providerHeaders = _retryState.providerHeaders
			finalBody = _retryState.finalBody
			providerResponseFormat = _retryState.providerResponseFormat
		}
	}

	// Provider returned error
	if (!providerResponse.ok) {
		const firstFailure = await parseUpstreamError(providerResponse, executor)
		let toolFallbackRecovered = false
		if (
			toolCallFallbackEnabled &&
			Array.isArray(translatedBody.tools) &&
			translatedBody.tools.length > 0 &&
			isToolCallRejection(firstFailure.statusCode, firstFailure.message)
		) {
			const _fb = {
				providerResponse,
				providerUrl,
				finalBody,
				providerResponseFormat,
				toolNameMap,
				executor,
				model,
				translatedBody,
				stream,
				credentials,
				sessionSeed,
				clientTool,
				streamController,
				log,
				proxyOptions,
				provider,
				targetFormat,
				reqLogger,
				toolCallFallbackEnabled,
				firstFailure,
			}
			const fbResult = await tryToolFallback(_fb)
			providerResponse = _fb.providerResponse
			providerUrl = _fb.providerUrl
			finalBody = _fb.finalBody
			providerResponseFormat = _fb.providerResponseFormat
			toolNameMap = _fb.toolNameMap
			toolFallbackRecovered = fbResult.toolFallbackRecovered
		}
		const _rec = await recordUpstreamError({
			firstFailure,
			providerResponse,
			provider,
			connectionId,
			trackedModel,
			model,
			requestedModel,
			requestStartTime,
			body,
			stream,
			finalBody,
			translatedBody,
			pxpipeSummary,
			apiKey,
			clientRawRequest,
			log,
			reqTag,
			providerUrl,
			reqLogger,
			hideError,
		})
		if (_rec) return _rec
	}

	return {
		kind: "response",
		providerResponse,
		providerUrl,
		providerHeaders,
		finalBody,
		providerResponseFormat,
		toolNameMap,
	}
}
