import { describe, expect, it, vi } from "vitest"
import { transformCreateResponseStreamToSSE } from "../../apps/web/open-sse/utils/kiroCreateResponse.js"

describe("kiroCreateResponse transformCreateResponseStreamToSSE", () => {
	it("cancels the locked upstream reader when downstream cancels", async () => {
		const upstreamCancel = vi.fn()
		const encoder = new TextEncoder()
		const upstream = new ReadableStream<Uint8Array>({
			start(controller) {
				controller.enqueue(
					encoder.encode('data: {"type":"response.output_text.delta","delta":"hello"}\n\n'),
				)
			},
			cancel(reason) {
				upstreamCancel(reason)
			},
		})

		const sse = transformCreateResponseStreamToSSE(upstream, "gpt-5")
		const reader = sse.getReader()
		const first = await reader.read()
		expect(first.done).toBe(false)

		await reader.cancel("client aborted")
		expect(upstreamCancel).toHaveBeenCalledTimes(1)
		expect(upstreamCancel).toHaveBeenCalledWith("client aborted")
	})

	it("translates text delta and completion into OpenAI SSE chunks", async () => {
		const encoder = new TextEncoder()
		const upstream = new ReadableStream<Uint8Array>({
			start(controller) {
				controller.enqueue(
					encoder.encode(
						'data: {"type":"response.output_text.delta","delta":"hi"}\n\n' +
							'data: {"type":"response.completed","response":{"usage":{"input_tokens":2,"output_tokens":3}}}\n\n',
					),
				)
				controller.close()
			},
		})

		const text = await new Response(transformCreateResponseStreamToSSE(upstream, "gpt-5")).text()
		expect(text).toContain('"content":"hi"')
		expect(text).toContain('"finish_reason":"stop"')
		expect(text).toContain('"total_tokens":5')
		expect(text).toContain("data: [DONE]\n\n")
	})
})
