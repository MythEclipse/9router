import { describe, expect, it } from "vitest"
import { handleComboChat } from "../../apps/web/open-sse/services/combo.js"

describe("handleComboChat drainResponse on fallback", () => {
	it("cancels and releases empty SSE response without hanging on fallback", async () => {
		const emptySseStream = new ReadableStream<Uint8Array>({
			start(controller) {
				controller.enqueue(new TextEncoder().encode("data: [DONE]\n\n"))
				controller.close()
			},
		})

		const okResponse = Response.json({ choices: [{ message: { content: "ok" } }] })

		let calls = 0
		const res = await handleComboChat({
			body: { model: "combo-a", stream: true, messages: [{ role: "user", content: "hi" }] },
			models: ["p1/m1", "p2/m2"],
			comboName: "combo-a",
			comboStrategy: "fallback",
			handleSingleModel: async () => {
				calls++
				if (calls === 1) {
					return new Response(emptySseStream, {
						status: 200,
						headers: { "Content-Type": "text/event-stream" },
					})
				}
				return okResponse
			},
			log: { info: () => {}, warn: () => {}, error: () => {} },
		})

		expect(res.ok).toBe(true)
		expect(calls).toBe(2)
		const data = await res.json()
		expect(data.choices[0].message.content).toBe("ok")
	})
})
