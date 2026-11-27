import { describe, expect, it } from "vitest"
import { transformToOllama } from "../../apps/web/open-sse/utils/ollamaTransform.js"

describe("transformToOllama", () => {
	it("decodes split multi-byte UTF-8 characters without corruption", async () => {
		const encoder = new TextEncoder()
		const payload = encoder.encode(
			`data: ${JSON.stringify({ choices: [{ delta: { content: "Halo 🚀" } }] })}\n\n` +
				`data: ${JSON.stringify({ choices: [{ delta: {}, finish_reason: "stop" }] })}\n\n` +
				`data: [DONE]\n\n`,
		)
		const splitAt = payload.indexOf(0xf0) + 2
		const response = new Response(
			new ReadableStream({
				start(controller) {
					controller.enqueue(payload.slice(0, splitAt))
					controller.enqueue(payload.slice(splitAt))
					controller.close()
				},
			}),
		)

		const out = await transformToOllama(response, "llama3").text()
		const lines = out
			.trim()
			.split("\n")
			.map((l) => JSON.parse(l))

		expect(lines[0].message.content).toBe("Halo 🚀")
		expect(lines.filter((l) => l.done === true)).toHaveLength(1)
	})

	it("emits done: true only once for tool calls followed by [DONE]", async () => {
		const encoder = new TextEncoder()
		const body =
			`data: ${JSON.stringify({
				choices: [
					{
						delta: {
							tool_calls: [
								{ index: 0, id: "call_1", function: { name: "Bash", arguments: '{"cmd":"ls"}' } },
							],
						},
					},
				],
			})}\n\n` +
			`data: ${JSON.stringify({ choices: [{ delta: {}, finish_reason: "tool_calls" }] })}\n\n` +
			`data: [DONE]\n\n`
		const response = new Response(encoder.encode(body))

		const out = await transformToOllama(response, "llama3").text()
		const lines = out
			.trim()
			.split("\n")
			.map((l) => JSON.parse(l))

		const doneLines = lines.filter((l) => l.done === true)
		expect(doneLines).toHaveLength(1)
		expect(doneLines[0].message.tool_calls[0].function).toEqual({
			name: "Bash",
			arguments: { cmd: "ls" },
		})
	})
})
