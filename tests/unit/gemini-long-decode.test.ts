import { describe, expect, it, vi } from "vitest"
import { continueGeminiStream } from "../../apps/web/open-sse/utils/geminiLongDecode.js"

describe("geminiLongDecode continueGeminiStream", () => {
	it("cancels hop-2 response body if stream is cancelled while nextHop is in flight", async () => {
		const enc = new TextEncoder()
		const hop1Body = new ReadableStream({
			start(controller) {
				controller.enqueue(
					enc.encode(
						'data: {"candidates":[{"finishReason":"CONTINUATION","continuationToken":"tok-2"}]}\n\n',
					),
				)
				controller.close()
			},
		})
		const hop2Cancel = vi.fn().mockResolvedValue(undefined)
		const hop2Body = new ReadableStream({
			cancel: hop2Cancel,
		})

		let resolveHop2!: (res: Response) => void
		const nextHop = vi.fn(
			() =>
				new Promise<Response>((resolve) => {
					resolveHop2 = resolve
				}),
		)

		const out = continueGeminiStream(new Response(hop1Body, { status: 200 }), nextHop)
		const reader = out.getReader()

		const first = await reader.read()
		expect(first.done).toBe(false)

		const pendingSecond = reader.read()
		await new Promise((r) => setTimeout(r, 10))
		expect(nextHop).toHaveBeenCalledWith("tok-2")

		await reader.cancel("client_abort")
		resolveHop2(new Response(hop2Body, { status: 200 }))
		await pendingSecond
		await new Promise((r) => setTimeout(r, 10))

		expect(hop2Cancel).toHaveBeenCalledWith("client_abort")
	})

	it("closes cleanly when firstResponse.body is null", async () => {
		const out = continueGeminiStream(new Response(null, { status: 200 }), vi.fn())
		const reader = out.getReader()
		const res = await reader.read()
		expect(res.done).toBe(true)
	})
})
