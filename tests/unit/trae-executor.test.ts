import { afterEach, describe, expect, it, vi } from "vitest"

const { proxyAwareFetch } = vi.hoisted(() => ({
	proxyAwareFetch: vi.fn(),
}))

vi.mock("../../apps/web/open-sse/utils/proxyFetch.js", () => ({
	proxyAwareFetch,
}))

const { default: TraeExecutor } = await import("../../apps/web/open-sse/executors/trae.js")

afterEach(() => {
	proxyAwareFetch.mockReset()
	vi.restoreAllMocks()
})

describe("TraeExecutor streaming", () => {
	it("flushes trailing event line without final newline in streamEvents", async () => {
		const enc = new TextEncoder()
		proxyAwareFetch.mockResolvedValueOnce(
			new Response(
				new ReadableStream({
					start(controller) {
						controller.enqueue(enc.encode('event: done\ndata: {"ok":true}'))
						controller.close()
					},
				}),
				{ status: 200 },
			),
		)

		const ex = new TraeExecutor()
		const events: Array<[string | null, unknown]> = []
		await ex.streamEvents(
			{},
			"sess-1",
			"msg-1",
			(ev: string | null, data: unknown) => {
				events.push([ev, data])
				return ev === "done"
			},
			undefined,
		)

		expect(events).toEqual([["done", { ok: true }]])
	})

	it("cancels upstream streamEvents reader when client cancels SSE stream", async () => {
		const upstreamCancel = vi.fn().mockResolvedValue(undefined)
		const upstreamBody = new ReadableStream({
			cancel: upstreamCancel,
		})

		proxyAwareFetch
			.mockResolvedValueOnce(
				new Response(
					JSON.stringify({ code: 0, data: { chat_session_id: "sess-1", message_id: "msg-1" } }),
					{
						status: 200,
						headers: { "Content-Type": "application/json" },
					},
				),
			)
			.mockResolvedValueOnce(new Response(upstreamBody, { status: 200 }))

		const ex = new TraeExecutor()
		const result = await ex.execute({
			model: "trae-model",
			body: { messages: [{ role: "user", content: "hi" }] },
			stream: true,
			credentials: { apiKey: "tok", providerSpecificData: {} },
			signal: undefined,
		})

		const reader = result.response.body!.getReader()
		const first = await reader.read()
		expect(first.done).toBe(false)

		await new Promise((r) => setTimeout(r, 15))
		await reader.cancel("client_abort")
		await new Promise((r) => setTimeout(r, 15))

		expect(upstreamCancel).toHaveBeenCalled()
	})
})
