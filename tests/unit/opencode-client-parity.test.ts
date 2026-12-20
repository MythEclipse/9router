import { describe, expect, it } from "vitest"
import { OPENCODE_AGENT_PREAMBLE } from "../../apps/web/open-sse/assets/opencodeAgentPreamble.js"
import { OPENCODE_AGENT_TOOLS } from "../../apps/web/open-sse/assets/opencodeAgentTools.js"
import { getExecutor } from "../../apps/web/open-sse/executors/index.js"
import { buildTransformStream } from "../../apps/web/open-sse/handlers/chatCore/streamingHelpers.js"
import { FORMATS } from "../../apps/web/open-sse/translator/formats.js"

// An OpenCode CLI pointed at 9router must reach opencode.ai exactly as it would
// when pointed at opencode.ai directly: same preamble model block, no invented
// body/header fields, and an untouched response stream.

const CLIENT_UA = "opencode/latest/2.6.6/cli"

function clientPreamble() {
	return OPENCODE_AGENT_PREAMBLE.replace("- Name: Big Pickle", "- Name: opencode/big-pickle")
		.replace("- Provider ID: opencode", "- Provider ID: 9router")
		.replace("- Model ID: big-pickle", "- Model ID: opencode/big-pickle")
}

function cliBody() {
	return {
		model: "big-pickle",
		messages: [
			{ role: "system", content: clientPreamble() },
			{ role: "user", content: "hi" },
		],
		tools: JSON.parse(JSON.stringify(OPENCODE_AGENT_TOOLS)),
		stream: true,
		stream_options: { include_usage: true },
		max_completion_tokens: 32000,
	}
}

describe("OpenCode CLI → 9router → opencode.ai parity", () => {
	it("restates the CLI preamble's model block as the direct request would", () => {
		const out = getExecutor("opencode").transformRequest("big-pickle", cliBody(), true, {
			connectionId: "parity-test",
		})
		const system = out.messages[0].content

		expect(system).toContain(
			"# Your Model\n- Name: Big Pickle\n- Provider ID: opencode\n- Model ID: big-pickle\n",
		)
		expect(system).not.toContain("9router")
		expect(system).not.toContain("opencode/big-pickle")
		// Date and <env> blocks stay as the client wrote them.
		expect(system).toContain("Today's date:")
		expect(system).toContain("<env>")
	})

	it("does not add body fields the CLI does not send", () => {
		const out = getExecutor("opencode").transformRequest("big-pickle", cliBody(), true, {
			connectionId: "parity-test",
		})

		expect(out.prompt_cache_key).toBeUndefined()
		expect(Object.keys(out).sort()).toEqual(
			["max_completion_tokens", "messages", "model", "stream", "stream_options", "tools"].sort(),
		)
		expect(out.max_completion_tokens).toBe(32000)
		expect(out.stream_options).toEqual({ include_usage: true })
		expect(out.tools.map((t: { function?: { name?: string } }) => t.function?.name)).toEqual(
			OPENCODE_AGENT_TOOLS.map((t) => t.function.name),
		)
	})

	it("sends the CLI's header set without invented trace headers", () => {
		const headers = getExecutor("opencode").buildHeaders(
			{ rawHeaders: { "user-agent": CLIENT_UA } },
			true,
			"https://opencode.ai/inference/openai/v1/chat/completions",
		)

		expect(headers["User-Agent"]).toBe(CLIENT_UA)
		expect(headers.Accept).toBe("*/*")
		expect(headers.b3).toBeUndefined()
		expect(headers.traceparent).toBeUndefined()
	})

	it("passes upstream SSE frames through untouched for the CLI client", async () => {
		const frames = [
			{
				id: "gen-1766239000-abc123xyz",
				object: "chat.completion.chunk",
				created: 1766239000,
				model: "big-pickle",
				choices: [
					{ index: 0, delta: { role: "assistant", reasoning: "thinking" }, finish_reason: null },
				],
			},
			{
				id: "gen-1766239000-abc123xyz",
				object: "chat.completion.chunk",
				created: 1766239000,
				model: "big-pickle",
				choices: [{ index: 0, delta: { content: "hi" }, finish_reason: null }],
			},
			{
				id: "gen-1766239000-abc123xyz",
				object: "chat.completion.chunk",
				created: 1766239000,
				model: "big-pickle",
				choices: [{ index: 0, delta: {}, finish_reason: "stop" }],
			},
			{
				id: "gen-1766239000-abc123xyz",
				object: "chat.completion.chunk",
				created: 1766239000,
				model: "big-pickle",
				choices: [],
				usage: { prompt_tokens: 1000, completion_tokens: 2, total_tokens: 1002 },
			},
		]
		const upstream = frames.map((f) => `data: ${JSON.stringify(f)}\n\n`).join("") + "data: [DONE]\n\n"

		const run = async (userAgent: string) => {
			const stream = buildTransformStream({
				provider: "opencode",
				sourceFormat: FORMATS.OPENAI,
				targetFormat: FORMATS.OPENAI,
				userAgent,
				reqLogger: null,
				toolNameMap: null,
				customToolNames: null,
				model: "big-pickle",
				connectionId: "parity-test",
				body: { model: "big-pickle", messages: [], stream: true },
				onStreamComplete: () => {},
				apiKey: null,
				credentials: null,
				aliasModel: null,
			})
			const encoder = new TextEncoder()
			const source = new ReadableStream({
				start(controller) {
					controller.enqueue(encoder.encode(upstream))
					controller.close()
				},
			})
			const reader = source.pipeThrough(stream).getReader()
			const decoder = new TextDecoder()
			let text = ""
			while (true) {
				const { done, value } = await reader.read()
				if (done) break
				text += decoder.decode(value, { stream: true })
			}
			text += decoder.decode()
			return text
				.split("\n")
				.filter((l) => l.startsWith("data: ") && l.slice(6).trim() !== "[DONE]")
				.map((l) => JSON.parse(l.slice(6)))
		}

		const cliOut = await run(CLIENT_UA)
		expect(cliOut).toEqual(frames)
		// No reasoning_content lift for the CLI, and no injected estimated usage.
		expect(cliOut[0].choices[0].delta.reasoning_content).toBeUndefined()
		expect(cliOut[2].usage).toBeUndefined()
		expect(cliOut[3].usage).toEqual({
			prompt_tokens: 1000,
			completion_tokens: 2,
			total_tokens: 1002,
		})

		// Other clients on the lane still get the normal normalization.
		const otherOut = await run("Hermes/1.0")
		expect(otherOut[0].choices[0].delta.reasoning_content).toBe("thinking")
		expect(otherOut[2].usage).toBeDefined()
	})
})
