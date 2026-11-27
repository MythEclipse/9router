import { afterEach, describe, expect, it, vi } from "vitest"
import OpenrouterTts from "../../apps/web/open-sse/handlers/ttsProviders/openrouter.js"

const originalFetch = globalThis.fetch

afterEach(() => {
	globalThis.fetch = originalFetch
	vi.restoreAllMocks()
})

describe("Openrouter TTS provider", () => {
	it("flushes trailing SSE data line without final newline", async () => {
		const enc = new TextEncoder()
		globalThis.fetch = vi.fn().mockResolvedValue(
			new Response(
				new ReadableStream({
					start(controller) {
						controller.enqueue(enc.encode('data: {"choices":[{"delta":{"audio":{"data":"AQID"}}}]}\n'))
						controller.enqueue(enc.encode('data:{"choices":[{"delta":{"audio":{"data":"BAUG"}}}]}'))
						controller.close()
					},
				}),
				{ status: 200 },
			),
		) as unknown as typeof fetch

		const res = await OpenrouterTts.synthesize("hello", "openai/gpt-4o-mini-tts/alloy", {
			apiKey: "or-key",
		})
		expect(res).toEqual({ base64: "AQIDBAUG", format: "wav" })
	})

	it("cancels reader in finally if stream read throws", async () => {
		const cancel = vi.fn().mockResolvedValue(undefined)
		globalThis.fetch = vi.fn().mockResolvedValue({
			ok: true,
			status: 200,
			body: {
				getReader: () => ({
					read: async () => {
						throw new Error("stream read failed")
					},
					cancel,
				}),
			},
		}) as unknown as typeof fetch

		await expect(
			OpenrouterTts.synthesize("hello", "openai/gpt-4o-mini-tts/alloy", { apiKey: "or-key" }),
		).rejects.toThrow("stream read failed")
		expect(cancel).toHaveBeenCalled()
	})
})
