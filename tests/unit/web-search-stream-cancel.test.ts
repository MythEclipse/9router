import { describe, expect, it, vi } from "vitest"
import { injectWebSearchIntoStream } from "../../apps/web/open-sse/handlers/webSearchStream.js"

describe("injectWebSearchIntoStream cancel", () => {
	it("calls terminate() and cancels upstream reader when client cancels", async () => {
		const upstreamCancel = vi.fn().mockResolvedValue(undefined)
		const terminate = vi.fn()
		const stream = new ReadableStream({
			cancel: upstreamCancel,
		})

		const wrapped = injectWebSearchIntoStream({
			stream,
			webSearchPlan: { active: true, lane: "inject" },
			log: null,
			runSearch: vi.fn(),
			terminate,
		})

		const reader = wrapped.getReader()
		await reader.cancel("client_abort")

		expect(terminate).toHaveBeenCalledTimes(1)
		expect(upstreamCancel).toHaveBeenCalledWith("client_abort")
	})
})
