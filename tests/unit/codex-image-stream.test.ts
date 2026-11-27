import { describe, expect, it, vi } from "vitest"
import codexImageAdapter from "../../apps/web/open-sse/handlers/imageProviders/codex.js"

describe("Codex image provider streaming", () => {
	it("flushes trailing SSE block without final double newline in parseResponse", async () => {
		const enc = new TextEncoder()
		const payload = JSON.stringify({
			response: {
				output: [{ type: "image_generation_call", result: "AQID" }],
			},
		})
		const response = new Response(
			new ReadableStream({
				start(controller) {
					controller.enqueue(enc.encode(`event: response.completed\ndata: ${payload}`))
					controller.close()
				},
			}),
			{ status: 200, headers: { "Content-Type": "text/event-stream" } },
		)

		const res = await codexImageAdapter.parseResponse(response, {
			log: null,
			streamToClient: false,
			onRequestSuccess: undefined,
			onUsage: undefined,
			requestBody: { input: [] },
		})

		expect(res).toMatchObject({ data: [{ b64_json: "AQID" }] })
	})

	it("cancels upstream reader when client cancels SSE response", async () => {
		const upstreamCancel = vi.fn().mockResolvedValue(undefined)
		const response = new Response(
			new ReadableStream({
				cancel: upstreamCancel,
			}),
			{ status: 200, headers: { "Content-Type": "text/event-stream" } },
		)

		const result = (await codexImageAdapter.parseResponse(response, {
			log: null,
			streamToClient: true,
			onRequestSuccess: undefined,
			onUsage: undefined,
			requestBody: { input: [] },
		})) as { sseResponse: Response }

		expect(result.sseResponse).toBeInstanceOf(Response)
		const reader = result.sseResponse.body!.getReader()
		await reader.cancel("client_abort")
		await new Promise((r) => setTimeout(r, 15))

		expect(upstreamCancel).toHaveBeenCalled()
	})
})
