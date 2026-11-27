import { afterEach, describe, expect, it, vi } from "vitest"
import { KimiWebExecutor } from "../../apps/web/open-sse/executors/kimi-web.js"

const originalFetch = globalThis.fetch

afterEach(() => {
	globalThis.fetch = originalFetch
	vi.restoreAllMocks()
})

describe("KimiWebExecutor stream cancellation", () => {
	it("cancels upstream sourceStream reader when client cancels SSE stream", async () => {
		const upstreamCancel = vi.fn().mockResolvedValue(undefined)
		globalThis.fetch = vi.fn().mockResolvedValueOnce(
			new Response(
				new ReadableStream({
					cancel: upstreamCancel,
				}),
				{ status: 200 },
			),
		) as unknown as typeof fetch

		const ex = new KimiWebExecutor()
		const result = await ex.execute({
			model: "k3",
			body: { messages: [{ role: "user", content: "hi" }] },
			stream: true,
			credentials: { apiKey: "tok", providerSpecificData: {} },
			signal: undefined,
			log: undefined,
		})

		const reader = result.response.body!.getReader()
		await reader.cancel("client_abort")
		await new Promise((r) => setTimeout(r, 15))

		expect(upstreamCancel).toHaveBeenCalled()
	})

	it("cancels upstream sourceStream reader when client cancels toolMode SSE stream", async () => {
		const upstreamCancel = vi.fn().mockResolvedValue(undefined)
		globalThis.fetch = vi.fn().mockResolvedValueOnce(
			new Response(
				new ReadableStream({
					cancel: upstreamCancel,
				}),
				{ status: 200 },
			),
		) as unknown as typeof fetch

		const ex = new KimiWebExecutor()
		const result = await ex.execute({
			model: "k3",
			body: {
				messages: [{ role: "user", content: "hi" }],
				tools: [{ type: "function", function: { name: "ping", parameters: {} } }],
			},
			stream: true,
			credentials: { apiKey: "tok", providerSpecificData: {} },
			signal: undefined,
			log: undefined,
		})

		const reader = result.response.body!.getReader()
		await reader.cancel("client_abort")
		await new Promise((r) => setTimeout(r, 15))

		expect(upstreamCancel).toHaveBeenCalled()
	})
})
