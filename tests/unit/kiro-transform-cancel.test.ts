import { describe, expect, it, vi } from "vitest"
import { transformEventStreamToSSE } from "../../apps/web/open-sse/executors/kiroTransform.js"

describe("transformEventStreamToSSE cancel safety", () => {
	it("does not throw or call controller.enqueue/close after client cancels stream", async () => {
		const upstreamCancel = vi.fn().mockResolvedValue(undefined)
		const response = new Response(
			new ReadableStream({
				cancel: upstreamCancel,
			}),
			{ status: 200 },
		)

		const transformed = transformEventStreamToSSE(response, "claude-sonnet-4-5")
		const reader = transformed.body!.getReader()
		await reader.cancel("client_abort")
		await new Promise((r) => setTimeout(r, 15))

		expect(upstreamCancel).toHaveBeenCalled()
	})
})
