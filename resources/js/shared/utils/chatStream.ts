import { extractAssistantText, formatGatewayError } from "./modelResponse.ts"

// One streaming chat-completions client, so Compare Models talks to the gateway through
// exactly the same code as any other client.

/** Error thrown by the gateway, carrying the parsed detail for the UI. */
export interface ChatStreamError extends Error {
	detail?: string
	status?: string
	cooldown?: unknown
	model?: string
}

/** Gateway error shape returned by `formatGatewayError`. */
interface GatewayErrorInfo {
	message: string
	detail?: string
	status?: string | number
	cooldown?: unknown
	model?: string
}

function buildError(info: GatewayErrorInfo, status: number | string | null): ChatStreamError {
	const err = new Error(info.message) as ChatStreamError
	err.detail = info.detail
	err.status = info.status != null ? String(info.status) : String(status || "")
	err.cooldown = info.cooldown
	err.model = info.model || ""
	return err
}

/** Options accepted by {@link streamChatCompletion}. */
export interface StreamChatCompletionOptions {
	model: string
	messages: unknown[]
	apiKey?: string
	signal?: AbortSignal
	onDelta?: (delta: string) => void
	onThinking?: (delta: string) => void
	maxTokens?: number
	stream?: boolean
	endpoint?: string
	resumable?: boolean
	readTimeoutMs?: number
	maxReconnectAttempts?: number
	reconnectBaseDelayMs?: number
}

/** Aggregated result of one streamed chat request. */
export interface StreamChatCompletionResult {
	kind: "text" | "thinking" | "tool" | "empty"
	text: string
	thinking: string
	toolCalls: unknown[]
	finishReason: string
	usage: unknown
	ms: number
	ttftMs: number | null
}

function collectUsage(seen: unknown, candidate: unknown): unknown {
	if (!candidate || typeof candidate !== "object") return seen
	const record = candidate as Record<string, unknown>
	const hasTokens = record.prompt_tokens ?? record.completion_tokens ?? record.total_tokens
	return hasTokens ? candidate : seen
}

/**
 * Sends one chat request and streams the answer.
 * Resolves with `{ text, thinking, kind, usage, ms, ttftMs }`; throws an Error
 * carrying `.detail`, `.status` and `.cooldown` when the gateway reports failure.
 */
export async function streamChatCompletion({
	model,
	messages,
	apiKey,
	signal,
	onDelta,
	onThinking,
	maxTokens,
	stream = true,
	endpoint = "/v1/chat/completions",
	resumable = true,
	readTimeoutMs = 35_000,
	maxReconnectAttempts = 5,
	reconnectBaseDelayMs = 1_000,
}: StreamChatCompletionOptions): Promise<StreamChatCompletionResult> {
	const started = Date.now()
	const headers: Record<string, string> = { "Content-Type": "application/json" }
	if (apiKey) headers.Authorization = `Bearer ${apiKey}`
	if (stream && resumable) headers["X-9Router-Stream-Resume"] = "1"

	const body: Record<string, unknown> & { stream?: boolean } = {
		model,
		messages,
		...(Number(maxTokens) > 0 ? { max_tokens: Number(maxTokens) } : {}),
	}
	if (stream) body.stream = true

	let res
	try {
		res = await fetch(endpoint, { method: "POST", headers, signal, body: JSON.stringify(body) })
	} catch (err) {
		const error = err as Error | undefined
		if (error?.name === "AbortError") throw err
		throw buildError(formatGatewayError(error?.message || "Request failed"), "")
	}

	if (!res.ok) {
		const bad = await res.json().catch(() => ({}))
		throw buildError(formatGatewayError(bad?.error || bad?.message || bad), res.status)
	}

	const contentType = res.headers.get("content-type") || ""
	if (!stream || !res.body || !contentType.includes("event-stream")) {
		const json = await res.json().catch(() => ({}))
		const answer = extractAssistantText(json)
		const out = answer.kind === "thinking" ? answer.thinking : answer.text
		if (out && onDelta) onDelta(out)
		return {
			...answer,
			usage: json?.usage || null,
			ms: Date.now() - started,
			ttftMs: answer.kind === "empty" ? null : Date.now() - started,
		}
	}

	const streamId = res.headers?.get?.("x-9router-stream-id") || null
	let lastEventId = 0

	const buildStreamResumeUrl = (id: string) => {
		if (/^https?:\/\//i.test(endpoint)) {
			return new URL(`/v1/streams/${id}`, endpoint).toString()
		}
		return `/v1/streams/${id}`
	}

	const cancelRemoteStream = (id: string) => {
		const deleteHeaders: Record<string, string> = {}
		if (apiKey) deleteHeaders.Authorization = `Bearer ${apiKey}`
		fetch(buildStreamResumeUrl(id), { method: "DELETE", headers: deleteHeaders }).catch(() => {})
	}

	const waitReconnectDelay = (ms: number) =>
		new Promise<void>((resolve, reject) => {
			if (signal?.aborted) {
				const err = new Error("Aborted")
				err.name = "AbortError"
				reject(err)
				return
			}
			let timer: ReturnType<typeof setTimeout> | null = null
			const done = () => {
				if (timer) clearTimeout(timer)
				signal?.removeEventListener("abort", onAbort)
				if (typeof window !== "undefined") window.removeEventListener("online", done)
				resolve()
			}
			const onAbort = () => {
				if (timer) clearTimeout(timer)
				if (typeof window !== "undefined") window.removeEventListener("online", done)
				const err = new Error("Aborted")
				err.name = "AbortError"
				reject(err)
			}
			timer = setTimeout(done, ms)
			signal?.addEventListener("abort", onAbort, { once: true })
			if (typeof window !== "undefined") window.addEventListener("online", done, { once: true })
		})

	const readWithTimeout = async (activeReader: ReadableStreamDefaultReader<Uint8Array>) => {
		if (!readTimeoutMs || readTimeoutMs <= 0) return activeReader.read()
		let timer: ReturnType<typeof setTimeout> | null = null
		try {
			return await Promise.race([
				activeReader.read(),
				new Promise<never>((_, reject) => {
					timer = setTimeout(() => {
						reject(new Error(`Stream read inactivity timeout after ${readTimeoutMs}ms`))
					}, readTimeoutMs)
				}),
			])
		} finally {
			if (timer) clearTimeout(timer)
		}
	}

	let reader = res.body.getReader()
	const decoder = new TextDecoder()
	let buffer = ""
	let text = ""
	let thinking = ""
	let usage: unknown = null
	let finishReason = ""
	let ttftMs: number | null = null

	const emit = (chunk: string, sink: (value: string) => void) => {
		if (!chunk) return
		if (ttftMs === null) ttftMs = Date.now() - started
		sink(chunk)
	}

	let streamError: ChatStreamError | null = null

	const processLine = (rawLine: string): boolean => {
		const line = rawLine.trim()
		if (line.startsWith("id:")) {
			const seq = Number.parseInt(line.slice(3).trim(), 10)
			if (Number.isSafeInteger(seq) && seq > lastEventId) lastEventId = seq
			return false
		}
		if (!line.startsWith("data:")) return false
		const payload = line.slice(5).trim()
		if (payload === "[DONE]") return true
		let parsed: Record<string, unknown> | null = null
		try {
			parsed = JSON.parse(payload)
		} catch {
			/* keep-alive and non-JSON frames are ignored */
			return false
		}
		if (parsed?.error) {
			const errObj = parsed.error as Record<string, unknown>
			const code = typeof errObj?.code === "string" ? errObj.code : ""
			const status = code === "stream_stalled" ? 504 : 502
			streamError = buildError(formatGatewayError(parsed.error), status)
			throw streamError
		}
		const choices = Array.isArray(parsed?.choices)
			? (parsed.choices as Array<Record<string, unknown>>)
			: []
		const choice0 = choices[0]
		const delta = (choice0?.delta || choice0 || {}) as Record<string, unknown>
		const piece = typeof delta.content === "string" ? delta.content : ""
		const think = typeof delta.reasoning_content === "string" ? delta.reasoning_content : ""
		if (piece) {
			text += piece
			emit(piece, (v) => onDelta && onDelta(v))
		}
		if (think) {
			thinking += think
			if (ttftMs === null) ttftMs = Date.now() - started
			if (onThinking) onThinking(think)
			else if (onDelta) onDelta(think)
		}
		if (typeof choice0?.finish_reason === "string" && choice0.finish_reason) {
			finishReason = choice0.finish_reason
		}
		usage = collectUsage(usage, parsed?.usage)
		return false
	}

	let reconnectAttempts = 0
	const onSignalAbort = () => {
		if (streamId) cancelRemoteStream(streamId)
	}
	signal?.addEventListener("abort", onSignalAbort, { once: true })

	try {
		let streamDone = false
		while (!streamDone) {
			try {
				const { done, value } = await readWithTimeout(reader)
				if (done) break
				reconnectAttempts = 0
				buffer += decoder.decode(value, { stream: true })
				let nl = buffer.indexOf("\n")
				while (nl !== -1) {
					const line = buffer.slice(0, nl)
					buffer = buffer.slice(nl + 1)
					if (processLine(line)) {
						streamDone = true
						break
					}
					nl = buffer.indexOf("\n")
				}
			} catch (readErr) {
				if (readErr === streamError || signal?.aborted || (readErr as Error)?.name === "AbortError")
					throw readErr
				if (!streamId || reconnectAttempts >= maxReconnectAttempts) throw readErr

				await reader.cancel().catch(() => {})
				const delay = Math.min(10_000, reconnectBaseDelayMs * 2 ** reconnectAttempts)
				reconnectAttempts++
				await waitReconnectDelay(delay)

				const resumeHeaders: Record<string, string> = {
					Accept: "text/event-stream",
					"Last-Event-ID": String(lastEventId),
				}
				if (apiKey) resumeHeaders.Authorization = `Bearer ${apiKey}`
				const resumeRes = await fetch(buildStreamResumeUrl(streamId), {
					method: "GET",
					headers: resumeHeaders,
					signal,
				})
				if (!resumeRes.ok || !resumeRes.body) {
					const bad = await resumeRes.json().catch(() => ({}))
					throw buildError(
						formatGatewayError(
							bad?.error || bad?.message || `Stream resume failed (${resumeRes.status})`,
						),
						resumeRes.status,
					)
				}
				buffer = ""
				reader = resumeRes.body.getReader()
			}
		}
		if (!streamDone) {
			buffer += decoder.decode()
			if (buffer.trim()) {
				if (processLine(buffer)) streamDone = true
			}
		}
	} finally {
		signal?.removeEventListener("abort", onSignalAbort)
		await reader.cancel().catch(() => {})
	}

	if (!streamDone && !finishReason) {
		throw buildError(
			formatGatewayError("Upstream stream ended unexpectedly before completion"),
			502,
		)
	}

	const kind = text.trim() ? "text" : thinking.trim() ? "thinking" : "empty"
	return {
		kind,
		text,
		thinking,
		toolCalls: [],
		finishReason,
		usage,
		ms: Date.now() - started,
		ttftMs,
	}
}
