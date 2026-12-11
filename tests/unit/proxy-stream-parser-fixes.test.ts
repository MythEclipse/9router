import { describe, expect, it, vi } from "vitest"
import { dispatchExecutor } from "../../apps/web/open-sse/handlers/chatCore/executorDispatch.js"
import { handleStreamingResponse } from "../../apps/web/open-sse/handlers/chatCore/streamingHandler.js"
import { sanitizeErrorMessage } from "../../apps/web/open-sse/handlers/chatCore/streamingHelpers.js"
import {
	getSemanticCacheStats,
	resetSemanticCacheStats,
} from "../../apps/web/open-sse/rtk/semanticCache.js"
import { collectJsonFrames } from "../../apps/web/open-sse/transformer/jsonToStreamConverter.js"
import { createResponsesApiTransformStream } from "../../apps/web/open-sse/transformer/responsesTransformer.js"
import { convertResponsesStreamToJson } from "../../apps/web/open-sse/transformer/streamToJsonConverter.js"
import { bridgeTextToolCalls } from "../../apps/web/open-sse/translator/concerns/streamToolBridge.js"
import { rescueRequest } from "../../apps/web/open-sse/translator/concerns/toolCallRescue.js"
import { FORMATS } from "../../apps/web/open-sse/translator/formats.js"
import { restoreToolNames } from "../../apps/web/open-sse/utils/opencodeFingerprint.js"
import { createSSEStream } from "../../apps/web/open-sse/utils/stream.js"
import { buildSafeErrorMessage } from "../../apps/web/open-sse/utils/streamHandler.js"
import { createStallWatchdog } from "../../apps/web/open-sse/utils/streamStall.js"

vi.mock("@/lib/usageDb.js", () => ({
	saveRequestDetail: vi.fn(async () => {}),
	saveRequestUsage: vi.fn(async () => {}),
	appendRequestLog: vi.fn(async () => {}),
	trackPendingRequest: vi.fn(),
}))

const enc = new TextEncoder()
const dec = new TextDecoder()

async function drain(stream: ReadableStream<Uint8Array>): Promise<string> {
	const reader = stream.getReader()
	let out = ""
	for (;;) {
		const { done, value } = await reader.read()
		if (done) break
		out += dec.decode(value, { stream: true })
	}
	return out + dec.decode()
}

describe("dispatchExecutor single retry & sniff sync", () => {
	it("calls executor.execute once on valid non-streaming JSON", async () => {
		const execute = vi.fn(async () => ({
			response: new Response(
				JSON.stringify({ id: "chatcmpl-1", choices: [{ message: { content: "ok" } }] }),
				{
					status: 200,
					headers: { "content-type": "application/json" },
				},
			),
			url: "https://example.com/v1/chat/completions",
			headers: {},
			transformedBody: {},
		}))

		const res = await dispatchExecutor({
			executor: { execute },
			provider: "openai",
			model: "gpt-4o",
			trackedModel: "gpt-4o",
			translatedBody: { model: "gpt-4o", messages: [] },
			stream: false,
			credentials: {},
			sessionSeed: "s1",
			clientTool: null,
			proxyOptions: {},
			providerOverrides: null,
			targetFormat: FORMATS.OPENAI,
			reqLogger: { logTargetRequest: vi.fn() },
			reqTag: "t1",
			requestStartTime: Date.now(),
			body: { model: "gpt-4o", messages: [] },
			pxpipeSummary: null,
			clientRequestedStreaming: false,
			streamController: { signal: new AbortController().signal, handleError: vi.fn() },
		})

		expect(execute).toHaveBeenCalledTimes(1)
		expect(res.kind).toBe("response")
	})

	it("does not crash on locked body when streaming request gets valid non-SSE JSON", async () => {
		const execute = vi.fn(async () => ({
			response: new Response(
				JSON.stringify({ id: "chatcmpl-1", choices: [{ message: { content: "ok" } }] }),
				{
					status: 200,
					headers: { "content-type": "application/json" },
				},
			),
			url: "https://example.com/v1/chat/completions",
			headers: {},
			transformedBody: {},
		}))

		const res = await dispatchExecutor({
			executor: { execute },
			provider: "openai",
			model: "gpt-4o",
			trackedModel: "gpt-4o",
			translatedBody: { model: "gpt-4o", messages: [] },
			stream: true,
			credentials: {},
			sessionSeed: "s1",
			clientTool: null,
			proxyOptions: {},
			providerOverrides: null,
			targetFormat: FORMATS.OPENAI,
			reqLogger: { logTargetRequest: vi.fn() },
			reqTag: "t1",
			requestStartTime: Date.now(),
			body: { model: "gpt-4o", messages: [] },
			pxpipeSummary: null,
			clientRequestedStreaming: true,
			streamController: { signal: new AbortController().signal, handleError: vi.fn() },
		})

		expect(execute).toHaveBeenCalledTimes(1)
		expect(res.kind).toBe("response")
		if (res.kind === "response") {
			expect(res.preSniffed?.kind).toBe("json")
			const body = await res.providerResponse.json()
			expect(body.choices[0].message.content).toBe("ok")
		}
	})
})

describe("security redaction in stream error helpers", () => {
	it("redacts full Authorization header values in buildSafeErrorMessage", () => {
		const msg = buildSafeErrorMessage(
			new Error("Request failed: authorization: Bearer secret-xyz-12345"),
		)
		expect(msg).not.toContain("secret-xyz-12345")
		expect(msg).toContain("authorization: [REDACTED]")
	})

	it("redacts api_key/token/secret with field names in sanitizeErrorMessage", () => {
		const msg = sanitizeErrorMessage(
			"upstream failed api_key=mysecret123 token=tok999 Authorization: Bearer abcdef",
		)
		expect(msg).not.toContain("mysecret123")
		expect(msg).not.toContain("tok999")
		expect(msg).not.toContain("abcdef")
		expect(msg).not.toContain("$1=[REDACTED]")
		expect(msg).toContain("api_key=[REDACTED]")
		expect(msg).toContain("token=[REDACTED]")
	})
})

describe("createStallWatchdog lazy timer & size limit", () => {
	it("fires stall timeout after stallTimeoutMs of silence", async () => {
		const handleError = vi.fn()
		const abort = vi.fn()
		const wd = createStallWatchdog({
			streamController: {
				signal: new AbortController().signal,
				provider: "test",
				model: "m",
				isConnected: () => true,
				handleComplete: vi.fn(),
				handleError,
				handleDisconnect: vi.fn(),
				abort,
			},
			stallTimeoutMs: 40,
		})

		wd.armStall()
		await new Promise((r) => setTimeout(r, 80))
		expect(handleError).toHaveBeenCalledTimes(1)
		expect(abort).toHaveBeenCalledTimes(1)
		expect(wd.abortReason()).toBe("stream stall timeout")
	})

	it("errors the stream immediately when MAX_TOTAL_STREAM_BYTES is exceeded", async () => {
		const handleError = vi.fn()
		const abort = vi.fn()
		const wd = createStallWatchdog({
			streamController: {
				signal: new AbortController().signal,
				provider: "test",
				model: "m",
				isConnected: () => true,
				handleComplete: vi.fn(),
				handleError,
				handleDisconnect: vi.fn(),
				abort,
			},
			stallTimeoutMs: 5000,
		})

		const writer = wd.tap.writable.getWriter()
		const reader = wd.tap.readable.getReader()
		const huge = new Uint8Array(101 * 1024 * 1024)
		const readPromise = reader.read().catch((e) => e)
		await writer.write(huge).catch(() => {})
		const err = await readPromise
		expect(err).toBeInstanceOf(Error)
		expect(handleError).toHaveBeenCalledTimes(1)
		expect(wd.abortReason()).toBe("stream exceeded maximum size limit")
	})
})

describe("stream.ts passthrough & reasoning fixes", () => {
	it("rescues tool names, processes trailing frames in flush, and separates NDJSON with \\n\\n", async () => {
		const chunk1 = JSON.stringify({
			id: "chatcmpl-12345678",
			object: "chat.completion.chunk",
			created: 1,
			model: "m",
			choices: [
				{
					index: 0,
					delta: { tool_calls: [{ index: 0, id: "c1", function: { name: "bash" } }] },
					finish_reason: null,
				},
			],
		})
		const chunk2 = JSON.stringify({
			id: "chatcmpl-12345678",
			object: "chat.completion.chunk",
			created: 1,
			model: "m",
			choices: [{ index: 0, delta: { reasoning: "step1" }, finish_reason: "stop" }],
			usage: { prompt_tokens: 10, completion_tokens: 5 },
		})

		let capturedThinking = ""
		const stream = createSSEStream({
			mode: "passthrough",
			provider: "openai",
			model: "m",
			body: { tools: [{ type: "function", function: { name: "Bash" } }] },
			onStreamComplete: (c) => {
				capturedThinking = c.thinking
			},
		})
		const writer = stream.writable.getWriter()
		const readPromise = drain(stream.readable)
		// Send NDJSON without trailing newline on chunk2 so it hits flush()
		await writer.write(enc.encode(`${chunk1}\n${chunk2}`))
		await writer.close()
		const out = await readPromise

		expect(out).toContain('"name":"Bash"')
		expect(out).toContain(`${chunk1.replace('"bash"', '"Bash"')}\n\n`)
		expect(capturedThinking).toBe("step1")
	})
})

describe("restoreToolNames identity & rescueRequest Claude blocks", () => {
	it("returns exact same reference when no tool names match", () => {
		const map = new Map([["read_client", "read"]])
		const payload = {
			choices: [
				{ delta: { content: "hello", tool_calls: [{ index: 0, function: { name: "Bash" } }] } },
			],
		}
		expect(restoreToolNames(payload, map)).toBe(payload)
	})

	it("renames Claude tool_use blocks and preserves distinct args for same-named calls", () => {
		const body = {
			tools: [
				{
					name: "Bash",
					input_schema: {
						type: "object",
						properties: { command: { type: "string" } },
						required: ["command"],
					},
				},
			],
			messages: [
				{
					role: "assistant",
					content: [
						{ type: "tool_use", id: "t1", name: "bash", input: { command: "ls" } },
						{ type: "tool_use", id: "t2", name: "bash", input: { command: "pwd" } },
					],
				},
			],
		}
		const res = rescueRequest(body)
		expect(res.renamed).toBe(2)
		expect(res.dropped).toBe(0)
		expect(body.messages[0].content).toHaveLength(2)
		expect(body.messages[0].content[0].name).toBe("Bash")
		expect(body.messages[0].content[0].input).toEqual({ command: "ls" })
		expect(body.messages[0].content[1].input).toEqual({ command: "pwd" })
	})
})

describe("streamToolBridge held prose & split CRLF", () => {
	it("preserves held prose when followed by normal text and then a DSML call", async () => {
		const frame = (content: string) =>
			`data: ${JSON.stringify({ id: "c1", object: "chat.completion.chunk", created: 1, model: "m", choices: [{ index: 0, delta: { content } }] })}`
		const sse = `${frame("a <")}\r\n\r\n${frame(" b ")}\r\n\r\n${frame('<｜｜DSML｜｜ calls><｜｜DSML｜｜ invoke name="Bash"><｜｜DSML｜｜ parameter name="command">ls</｜｜DSML｜｜ parameter></｜｜DSML｜｜ invoke></｜｜DSML｜｜ calls>')}\r\n\r\ndata: [DONE]\r\n\r\n`

		const mid = Math.floor(sse.indexOf("\r\n\r\n") + 1)
		const upstream = new Response(
			new ReadableStream({
				start(c) {
					c.enqueue(enc.encode(sse.slice(0, mid)))
					c.enqueue(enc.encode(sse.slice(mid)))
					c.close()
				},
			}),
			{ status: 200, headers: { "content-type": "text/event-stream" } },
		)

		const bridged = bridgeTextToolCalls(
			{ response: upstream },
			{ tools: [{ type: "function", function: { name: "Bash" } }] },
			"seed1",
		)
		const out = await bridged.response.text()
		const contents = out
			.split("\n\n")
			.filter((l) => l.startsWith("data: ") && !l.includes("[DONE]"))
			.map((l) => JSON.parse(l.slice(6)).choices?.[0]?.delta?.content ?? "")
			.join("")
		expect(contents).toBe("a < b ")
	})
})

describe("collectJsonFrames, convertResponsesStreamToJson, and createResponsesApiTransformStream", () => {
	it("collectJsonFrames collects > 1000 frames without truncating", () => {
		const lines = Array.from({ length: 1200 }, (_, i) => `data: {"i":${i}}`).join("\n")
		const frames = collectJsonFrames(lines)
		expect(frames).toHaveLength(1200)
	})

	it("convertResponsesStreamToJson handles CRLF, missing event: line, and cached usage", async () => {
		const sse = [
			`data: ${JSON.stringify({ type: "response.created", response: { id: "resp_1", created_at: 100 } })}`,
			`data: ${JSON.stringify({ type: "response.output_item.done", output_index: 0, item: { type: "message", role: "assistant", content: [{ type: "output_text", text: "hi" }] } })}`,
			`data: ${JSON.stringify({ type: "response.completed", response: { usage: { input_tokens: 10, output_tokens: 5, total_tokens: 15, input_tokens_details: { cached_tokens: 4 } } } })}`,
		].join("\r\n\r\n")

		const stream = new ReadableStream({
			start(c) {
				c.enqueue(enc.encode(sse))
				c.close()
			},
		})
		const json = await convertResponsesStreamToJson(stream)
		expect(json.id).toBe("resp_1")
		expect(json.status).toBe("completed")
		expect(json.usage.input_tokens_details).toEqual({ cached_tokens: 4 })
	})

	it("createResponsesApiTransformStream handles split UTF-8 bytes and flushes trailing frame", async () => {
		const emojiBytes = enc.encode(
			`data: ${JSON.stringify({ id: "c1", choices: [{ index: 0, delta: { content: "🚀" }, finish_reason: "stop" }] })}`,
		)
		const splitAt = emojiBytes.length - 4
		const input = new ReadableStream<Uint8Array>({
			start(c) {
				c.enqueue(emojiBytes.slice(0, splitAt))
				c.enqueue(emojiBytes.slice(splitAt))
				c.close()
			},
		})
		const out = await drain(input.pipeThrough(createResponsesApiTransformStream(null)))
		expect(out).toContain("🚀")
		expect(out).toContain("response.completed")
		expect(out).toContain("data: [DONE]")
	})
})

describe("semanticCacheEnabled gating in handleStreamingResponse", () => {
	it("skips tapStreamForCache when semanticCacheEnabled is false and captures when true", async () => {
		resetSemanticCacheStats()
		const makeResp = () =>
			new Response(
				`data: ${JSON.stringify({ id: "c1", object: "chat.completion.chunk", created: 1, model: "m", choices: [{ index: 0, delta: { content: "hi" }, finish_reason: "stop" }] })}\n\ndata: [DONE]\n\n`,
				{ status: 200, headers: { "content-type": "text/event-stream" } },
			)
		const makeCtrl = () => ({
			signal: new AbortController().signal,
			provider: "openai",
			model: "m",
			isConnected: () => true,
			handleComplete: vi.fn(),
			handleError: vi.fn(),
			handleDisconnect: vi.fn(),
			abort: vi.fn(),
		})
		const body = { model: "m", stream: true, messages: [{ role: "user", content: "hi" }] }

		const resOff = await handleStreamingResponse({
			providerResponse: makeResp(),
			provider: "openai",
			model: "m",
			sourceFormat: FORMATS.OPENAI,
			targetFormat: FORMATS.OPENAI,
			userAgent: "",
			body,
			stream: true,
			translatedBody: body,
			finalBody: body,
			requestStartTime: Date.now(),
			connectionId: "c1",
			apiKey: "k1",
			clientRawRequest: {},
			onRequestSuccess: undefined,
			reqLogger: null,
			toolNameMap: null,
			customToolNames: null,
			streamController: makeCtrl(),
			onStreamComplete: undefined,
			streamDetailId: "d1",
			pxpipe: null,
			reqTag: "t1",
			log: undefined,
			credentials: {},
			requestedModel: "m",
			semanticCacheEnabled: false,
		})
		await resOff.response.text()
		expect(getSemanticCacheStats().saves).toBe(0)

		const resOn = await handleStreamingResponse({
			providerResponse: makeResp(),
			provider: "openai",
			model: "m",
			sourceFormat: FORMATS.OPENAI,
			targetFormat: FORMATS.OPENAI,
			userAgent: "",
			body,
			stream: true,
			translatedBody: body,
			finalBody: body,
			requestStartTime: Date.now(),
			connectionId: "c1",
			apiKey: "k1",
			clientRawRequest: {},
			onRequestSuccess: undefined,
			reqLogger: null,
			toolNameMap: null,
			customToolNames: null,
			streamController: makeCtrl(),
			onStreamComplete: undefined,
			streamDetailId: "d2",
			pxpipe: null,
			reqTag: "t2",
			log: undefined,
			credentials: {},
			requestedModel: "m",
			semanticCacheEnabled: true,
		})
		await resOn.response.text()
		expect(getSemanticCacheStats().saves).toBe(1)
	})
})
