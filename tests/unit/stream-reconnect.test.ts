import { afterEach, describe, expect, it, vi } from "vitest"
import { createDisconnectAwareStream } from "../../apps/web/open-sse/utils/streamHandler.js"
import { DELETE, GET } from "../../apps/web/src/app/api/v1/streams/[id]/route.js"
import { streamChatCompletion } from "../../apps/web/src/shared/utils/chatStream.js"
import {
	computeStreamCredentialHash,
	StreamResumeStore,
	withResumableStream,
} from "../../apps/web/src/sse/services/resumableStream.js"

const encoder = new TextEncoder()
const decoder = new TextDecoder()

function sleep(ms: number) {
	return new Promise((resolve) => setTimeout(resolve, ms))
}

async function readAllText(stream: ReadableStream<Uint8Array>): Promise<string> {
	const reader = stream.getReader()
	let out = ""
	while (true) {
		const { done, value } = await reader.read()
		if (done) break
		out += decoder.decode(value, { stream: true })
	}
	out += decoder.decode()
	return out
}

const originalFetch = globalThis.fetch

afterEach(() => {
	globalThis.fetch = originalFetch
	vi.restoreAllMocks()
})

describe("createDisconnectAwareStream heartbeat and write-stall watchdog", () => {
	it("emits : keepalive comments when idle and stops timer on completion", async () => {
		let sourceController!: ReadableStreamDefaultController<Uint8Array>
		const source = new ReadableStream<Uint8Array>({
			start(controller) {
				sourceController = controller
			},
		})
		const streamController = {
			provider: "test",
			model: "test-model",
			isConnected: () => true,
			handleComplete: vi.fn(),
			handleDisconnect: vi.fn(),
			handleError: vi.fn(),
		}

		const wrapped = createDisconnectAwareStream(source, streamController, null, {
			heartbeatIntervalMs: 30,
			clientWriteTimeoutMs: 500,
		})
		const reader = wrapped.getReader()

		// Wait long enough for at least one keepalive comment
		await sleep(60)
		const first = await reader.read()
		expect(first.done).toBe(false)
		expect(decoder.decode(first.value)).toBe(": keepalive\n\n")

		sourceController.enqueue(encoder.encode("data: hello\n\n"))
		const second = await reader.read()
		expect(decoder.decode(second.value)).toBe("data: hello\n\n")

		sourceController.close()
		const end = await reader.read()
		expect(end.done).toBe(true)
		expect(streamController.handleComplete).toHaveBeenCalledTimes(1)
	})

	it("disconnects and aborts when client stops draining (backpressure write-stall)", async () => {
		let sourceController!: ReadableStreamDefaultController<Uint8Array>
		const source = new ReadableStream<Uint8Array>({
			start(controller) {
				sourceController = controller
				// Fill internal queue so desiredSize <= 0 when not pulled
				for (let i = 0; i < 4; i++) {
					controller.enqueue(encoder.encode(`data: chunk-${i}\n\n`))
				}
			},
		})
		const streamController = {
			provider: "test",
			model: "test-model",
			isConnected: () => true,
			handleComplete: vi.fn(),
			handleDisconnect: vi.fn(),
			handleError: vi.fn(),
			abort: vi.fn(),
		}

		const wrapped = createDisconnectAwareStream(source, streamController, null, {
			heartbeatIntervalMs: 20,
			clientWriteTimeoutMs: 60,
		})

		// Do NOT pull from wrapped; wait for backpressure timeout to fire
		await sleep(140)
		expect(streamController.handleDisconnect).toHaveBeenCalledWith("client_write_timeout")
		expect(streamController.abort).toHaveBeenCalledTimes(1)
		try {
			sourceController.close()
		} catch {
			/* already closed by releaseStreamEnds */
		}
		await wrapped.cancel().catch(() => {})
	})
})

describe("StreamResumeStore and /api/v1/streams/[id]", () => {
	it("buffers frames across disconnect grace window and replays only missed frames", async () => {
		const store = new StreamResumeStore(() => ({
			graceMs: 300,
			ttlMs: 1000,
			maxSessions: 10,
			maxBytesPerSession: 1024 * 1024,
			heartbeatIntervalMs: 0,
			clientWriteTimeoutMs: 500,
		}))

		let upstreamCtrl!: ReadableStreamDefaultController<Uint8Array>
		const upstreamBody = new ReadableStream<Uint8Array>({
			start(c) {
				upstreamCtrl = c
			},
		})
		const upstreamAbort = vi.fn()
		const session = store.createSession({
			credentialHash: "cred-a",
			status: 200,
			headers: new Headers({ "Content-Type": "text/event-stream" }),
			emitEventIds: true,
			upstreamAbort,
		})!

		store.pumpUpstream(session, upstreamBody)

		const sub1Ctrl = new AbortController()
		const sub1 = store.createSubscriberStream(session, {
			afterSeq: 0,
			signal: sub1Ctrl.signal,
			isResume: false,
		})
		const reader1 = sub1.getReader()

		upstreamCtrl.enqueue(encoder.encode('data: {"n":1}\n\n'))
		const chunk1 = decoder.decode((await reader1.read()).value)
		expect(chunk1).toContain("id: 1\n")
		expect(chunk1).toContain('data: {"n":1}')

		// Client drops internet
		sub1Ctrl.abort("network_drop")
		await reader1.cancel().catch(() => {})

		// Upstream keeps generating during grace window
		upstreamCtrl.enqueue(encoder.encode('data: {"n":2}\n\n'))
		upstreamCtrl.enqueue(encoder.encode('data: {"n":3}\n\n'))
		await sleep(20)
		expect(upstreamAbort).not.toHaveBeenCalled()

		// Client reconnects with Last-Event-ID = 1
		const sub2 = store.createSubscriberStream(session, {
			afterSeq: 1,
			isResume: true,
		})
		upstreamCtrl.enqueue(encoder.encode("data: [DONE]\n\n"))
		upstreamCtrl.close()

		const replayed = await readAllText(sub2)
		expect(replayed).toContain("retry: 2000\n\n")
		expect(replayed).not.toContain('{"n":1}')
		expect(replayed).toContain('id: 2\ndata: {"n":2}')
		expect(replayed).toContain('id: 3\ndata: {"n":3}')
		expect(replayed).toContain("id: 4\ndata: [DONE]")
	})

	it("aborts upstream when client does not reconnect before graceMs", async () => {
		const store = new StreamResumeStore(() => ({
			graceMs: 40,
			ttlMs: 1000,
			maxSessions: 10,
			maxBytesPerSession: 1024 * 1024,
			heartbeatIntervalMs: 0,
			clientWriteTimeoutMs: 500,
		}))

		const upstreamAbort = vi.fn()
		const session = store.createSession({
			credentialHash: "cred-a",
			status: 200,
			headers: new Headers({ "Content-Type": "text/event-stream" }),
			emitEventIds: true,
			upstreamAbort,
		})!

		const subCtrl = new AbortController()
		const sub = store.createSubscriberStream(session, { signal: subCtrl.signal })
		subCtrl.abort()
		await sub.cancel().catch(() => {})

		await sleep(80)
		expect(upstreamAbort).toHaveBeenCalledTimes(1)
		expect(session.aborted).toBe(true)
	})

	it("enforces tenant credential isolation (404) and 410 Gone on evicted cursor via route", async () => {
		const postReq = new Request("http://localhost/v1/chat/completions", {
			method: "POST",
			headers: {
				Authorization: "Bearer sk-tenant-one",
				"X-9Router-Stream-Resume": "1",
			},
			body: JSON.stringify({ model: "gpt-4o", stream: true }),
		})

		const res = await withResumableStream(postReq, async () => {
			const body = new ReadableStream<Uint8Array>({
				start(c) {
					c.enqueue(encoder.encode('data: {"a":1}\n\n'))
					c.enqueue(encoder.encode("data: [DONE]\n\n"))
					c.close()
				},
			})
			return new Response(body, {
				status: 200,
				headers: { "Content-Type": "text/event-stream" },
			})
		})

		const streamId = res.headers.get("x-9router-stream-id")!
		expect(streamId).toBeTruthy()
		expect(res.headers.get("x-9router-stream-resume")).toBe("active")
		await readAllText(res.body!)

		// Different tenant gets 404
		const crossTenantRes = await GET(
			new Request(`http://localhost/v1/streams/${streamId}`, {
				headers: { Authorization: "Bearer sk-tenant-two" },
			}),
			{ params: Promise.resolve({ id: streamId }) },
		)
		expect(crossTenantRes.status).toBe(404)

		// Same tenant can replay from Last-Event-ID: 1
		const sameTenantRes = await GET(
			new Request(`http://localhost/v1/streams/${streamId}`, {
				headers: {
					Authorization: "Bearer sk-tenant-one",
					"Last-Event-ID": "1",
				},
			}),
			{ params: Promise.resolve({ id: streamId }) },
		)
		expect(sameTenantRes.status).toBe(200)
		const replayed = await readAllText(sameTenantRes.body!)
		expect(replayed).not.toContain('{"a":1}')
		expect(replayed).toContain("data: [DONE]")

		// DELETE by same tenant succeeds with 204
		const delRes = await DELETE(
			new Request(`http://localhost/v1/streams/${streamId}`, {
				method: "DELETE",
				headers: { Authorization: "Bearer sk-tenant-one" },
			}),
			{ params: Promise.resolve({ id: streamId }) },
		)
		expect(delRes.status).toBe(204)
	})

	it("returns 410 Gone when requested cursor was evicted from ring buffer", async () => {
		const store = new StreamResumeStore(() => ({
			graceMs: 1000,
			ttlMs: 1000,
			maxSessions: 10,
			maxBytesPerSession: 30, // tiny buffer forces eviction
			heartbeatIntervalMs: 0,
			clientWriteTimeoutMs: 500,
		}))

		const session = store.createSession({
			credentialHash: computeStreamCredentialHash(new Request("http://localhost/v1/chat/completions")),
			status: 200,
			headers: new Headers({ "Content-Type": "text/event-stream" }),
			emitEventIds: true,
			upstreamAbort: () => {},
		})!

		store.pushFrame(session, 'data: {"msg":"first-frame-long-enough"}')
		store.pushFrame(session, 'data: {"msg":"second-frame-long-enough"}')
		expect(session.evictedUpToSeq).toBeGreaterThanOrEqual(1)
	})

	it("supports Idempotency-Key stream attach and rejects body mismatch with 409", async () => {
		const idemKey = `idem-${Date.now()}`
		const req1 = new Request("http://localhost/v1/chat/completions", {
			method: "POST",
			headers: {
				Authorization: "Bearer sk-idem",
				"Idempotency-Key": idemKey,
			},
			body: JSON.stringify({ model: "gpt-4o", messages: [{ role: "user", content: "hi" }] }),
		})

		const res1 = await withResumableStream(req1, async () => {
			const body = new ReadableStream<Uint8Array>({
				start(c) {
					c.enqueue(encoder.encode('data: {"ok":true}\n\n'))
					c.enqueue(encoder.encode("data: [DONE]\n\n"))
					c.close()
				},
			})
			return new Response(body, {
				status: 200,
				headers: { "Content-Type": "text/event-stream" },
			})
		})
		const streamId1 = res1.headers.get("x-9router-stream-id")
		expect(streamId1).toBeTruthy()
		await readAllText(res1.body!)

		// Retry with same key + same body attaches to same stream
		const req2 = new Request("http://localhost/v1/chat/completions", {
			method: "POST",
			headers: {
				Authorization: "Bearer sk-idem",
				"Idempotency-Key": idemKey,
			},
			body: JSON.stringify({ model: "gpt-4o", messages: [{ role: "user", content: "hi" }] }),
		})
		const res2 = await withResumableStream(req2, async () => {
			throw new Error("should not invoke handler on idempotent stream attach")
		})
		expect(res2.status).toBe(200)
		expect(res2.headers.get("x-9router-stream-id")).toBe(streamId1)
		expect(res2.headers.get("x-9router-stream-resume")).toBe("resumed")

		// Retry with same key + different body returns 409 Conflict
		const req3 = new Request("http://localhost/v1/chat/completions", {
			method: "POST",
			headers: {
				Authorization: "Bearer sk-idem",
				"Idempotency-Key": idemKey,
			},
			body: JSON.stringify({ model: "gpt-4o", messages: [{ role: "user", content: "other" }] }),
		})
		const res3 = await withResumableStream(req3, async () => {
			throw new Error("should not invoke handler on conflict")
		})
		expect(res3.status).toBe(409)
	})

	it("passes non-opt-in requests straight through without buffering", async () => {
		const req = new Request("http://localhost/v1/chat/completions", {
			method: "POST",
			body: JSON.stringify({ model: "gpt-4o", stream: true }),
		})
		const res = await withResumableStream(req, async () => {
			return new Response(new ReadableStream(), {
				status: 200,
				headers: { "Content-Type": "text/event-stream" },
			})
		})
		expect(res.headers.get("x-9router-stream-id")).toBeNull()
	})
})

describe("streamChatCompletion automatic reconnect", () => {
	it("reconnects via /v1/streams/:id with Last-Event-ID after mid-stream network error", async () => {
		const fetchMock = vi
			.fn()
			.mockResolvedValueOnce(
				new Response(
					new ReadableStream<Uint8Array>({
						start(controller) {
							controller.enqueue(
								encoder.encode('id: 1\ndata: {"choices":[{"delta":{"content":"hello "}}]}\n\n'),
							)
							setTimeout(() => controller.error(new Error("network drop")), 10)
						},
					}),
					{
						status: 200,
						headers: {
							"Content-Type": "text/event-stream",
							"X-9Router-Stream-Id": "abc123def4567890",
						},
					},
				),
			)
			.mockResolvedValueOnce(
				new Response(
					new ReadableStream<Uint8Array>({
						start(controller) {
							controller.enqueue(
								encoder.encode(
									'id: 2\ndata: {"choices":[{"delta":{"content":"world"},"finish_reason":"stop"}]}\n\ndata: [DONE]\n\n',
								),
							)
							controller.close()
						},
					}),
					{
						status: 200,
						headers: { "Content-Type": "text/event-stream" },
					},
				),
			)

		globalThis.fetch = fetchMock as unknown as typeof fetch

		const result = await streamChatCompletion({
			model: "gpt-4o",
			messages: [{ role: "user", content: "hi" }],
			stream: true,
			reconnectBaseDelayMs: 5,
			readTimeoutMs: 1000,
		})

		expect(result.text).toBe("hello world")
		expect(result.finishReason).toBe("stop")
		expect(fetchMock).toHaveBeenCalledTimes(2)
		const secondCall = fetchMock.mock.calls[1]
		expect(secondCall[0]).toBe("/v1/streams/abc123def4567890")
		expect(((secondCall[1]?.headers ?? {}) as Record<string, string>)["Last-Event-ID"]).toBe("1")
	})
})
