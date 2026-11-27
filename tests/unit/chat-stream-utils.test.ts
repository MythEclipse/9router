import { afterEach, describe, expect, it, vi } from "vitest"
import { streamChatCompletion } from "../../apps/web/src/shared/utils/chatStream.js"

const originalFetch = globalThis.fetch

afterEach(() => {
	globalThis.fetch = originalFetch
	vi.restoreAllMocks()
})

describe("streamChatCompletion SSE reading", () => {
	it("stops immediately on [DONE] and cancels upstream reader without waiting for EOF", async () => {
		const enc = new TextEncoder()
		const upstreamCancel = vi.fn().mockResolvedValue(undefined)
		globalThis.fetch = vi.fn().mockResolvedValueOnce(
			new Response(
				new ReadableStream({
					start(controller) {
						controller.enqueue(
							enc.encode('data: {"choices":[{"delta":{"content":"hello"}}]}\n\ndata: [DONE]\n\n'),
						)
						// Intentionally do NOT close() so a loop that ignores [DONE] would hang.
					},
					cancel: upstreamCancel,
				}),
				{ status: 200, headers: { "Content-Type": "text/event-stream" } },
			),
		) as unknown as typeof fetch

		const res = await streamChatCompletion({
			model: "gpt-4o",
			messages: [{ role: "user", content: "hi" }],
			stream: true,
		})

		expect(res.text).toBe("hello")
		expect(upstreamCancel).toHaveBeenCalled()
	})

	it("flushes trailing SSE line without final newline at EOF", async () => {
		const enc = new TextEncoder()
		globalThis.fetch = vi.fn().mockResolvedValueOnce(
			new Response(
				new ReadableStream({
					start(controller) {
						controller.enqueue(enc.encode('data: {"choices":[{"delta":{"content":"tail"}}]}'))
						controller.close()
					},
				}),
				{ status: 200, headers: { "Content-Type": "text/event-stream" } },
			),
		) as unknown as typeof fetch

		const res = await streamChatCompletion({
			model: "gpt-4o",
			messages: [{ role: "user", content: "hi" }],
			stream: true,
		})

		expect(res.text).toBe("tail")
	})

	it("cancels reader in finally if onDelta throws", async () => {
		const enc = new TextEncoder()
		const upstreamCancel = vi.fn().mockResolvedValue(undefined)
		globalThis.fetch = vi.fn().mockResolvedValueOnce(
			new Response(
				new ReadableStream({
					start(controller) {
						controller.enqueue(enc.encode('data: {"choices":[{"delta":{"content":"boom"}}]}\n\n'))
					},
					cancel: upstreamCancel,
				}),
				{ status: 200, headers: { "Content-Type": "text/event-stream" } },
			),
		) as unknown as typeof fetch

		await expect(
			streamChatCompletion({
				model: "gpt-4o",
				messages: [{ role: "user", content: "hi" }],
				stream: true,
				onDelta: () => {
					throw new Error("consumer_abort")
				},
			}),
		).rejects.toThrow("consumer_abort")
		expect(upstreamCancel).toHaveBeenCalled()
	})
})
