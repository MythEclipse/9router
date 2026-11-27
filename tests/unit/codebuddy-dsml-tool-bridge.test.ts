/**
 * Regression test: a CodeBuddy reply that declares a tool in the model's DSML dialect must
 * reach the client as `tool_calls`, not as assistant text.
 *
 * Background:
 *   CodeBuddy's gateway is OpenAI-compatible, but a DeepSeek model behind it has no
 *   function calling there and answers in the model's own dialect:
 *
 *     <｜｜DSML｜｜ calls>
 *     <｜｜DSML｜｜ invoke name="Bash">
 *     <｜｜DSML｜｜ parameter name="command" string="true">ls</｜｜DSML｜｜ parameter>
 *     </｜｜DSML｜｜ invoke>
 *     </｜｜DSML｜｜ calls>
 *
 *   On the Anthropic protocol the client received that markup as a `text` block with
 *   `stop_reason: end_turn`, ran no tool, and the turn stalled.
 */

import { describe, expect, it } from "vitest"
import {
	bridgeCodebuddyToolCalls,
	bridgeTextToolCalls,
} from "../../apps/web/open-sse/translator/concerns/streamToolBridge.js"
import { applyOpenAIToolBridge } from "../../apps/web/open-sse/translator/concerns/toolBridge.js"
import { FORMATS } from "../../apps/web/open-sse/translator/formats.js"
import { createSSEStream } from "../../apps/web/open-sse/utils/stream.js"

const BASH_TOOL = {
	type: "function",
	function: {
		name: "Bash",
		parameters: {
			type: "object",
			properties: { command: { type: "string" } },
			required: ["command"],
		},
	},
}

const F = "｜｜DSML｜｜"

/** One upstream content delta, shaped like CodeBuddy's OpenAI-compatible SSE. */
const deltaFrame = (content: string) =>
	`data: ${JSON.stringify({
		id: "chatcmpl-1",
		object: "chat.completion.chunk",
		created: 1700000000,
		model: "deepseek-v4-pro",
		choices: [{ index: 0, delta: { content }, finish_reason: null }],
	})}`

const sseResponse = (frames: string[]) =>
	new Response(`${frames.join("\n\n")}\n\ndata: [DONE]\n\n`, {
		status: 200,
		headers: { "Content-Type": "text/event-stream" },
	})

/** Split an SSE body back into its decoded `data:` payloads. */
const payloads = (body: string) =>
	body
		.split("\n\n")
		.map((frame) => frame.trim())
		.filter((frame) => frame.startsWith("data:"))
		.map((frame) => frame.slice(5).trim())
		.filter((data) => data !== "[DONE]")
		.map((data) => JSON.parse(data))

const textOf = (body: string) =>
	payloads(body)
		.map((payload) => payload?.choices?.[0]?.delta?.content ?? "")
		.join("")

const callsOf = (body: string) =>
	payloads(body).flatMap((payload) => payload?.choices?.[0]?.delta?.tool_calls ?? [])

const finishOf = (body: string) =>
	payloads(body)
		.map((payload) => payload?.choices?.[0]?.finish_reason)
		.filter(Boolean)
		.pop()

async function run(frames: string[], tools = [BASH_TOOL]) {
	const result = await bridgeCodebuddyToolCalls(
		{ response: sseResponse(frames), url: "u", headers: {}, transformedBody: {} },
		{ tools },
		"cbai",
	)
	return await result.response.text()
}

describe("bridgeCodebuddyToolCalls - DSML reply", () => {
	it("turns the declared call into tool_calls", async () => {
		const body = await run([
			deltaFrame(`<${F} calls>\n<${F} invoke name="Bash">\n`),
			deltaFrame(`<${F} parameter name="command" string="true">free -h</${F} parameter>\n`),
			deltaFrame(`</${F} invoke>\n</${F} calls>`),
		])

		expect(callsOf(body)).toHaveLength(1)
		expect(callsOf(body)[0].function.name).toBe("Bash")
		expect(JSON.parse(callsOf(body)[0].function.arguments)).toEqual({ command: "free -h" })
		expect(finishOf(body)).toBe("tool_calls")
		expect(textOf(body)).not.toContain("DSML")
	})

	it("converts every invoke in one DSML calls envelope", async () => {
		const body = await run([
			deltaFrame(
				`<${F} calls>\n` +
					`<${F} invoke name="Bash">\n` +
					`<${F} parameter name="command" string="true">cd /tmp</${F} parameter>\n` +
					`<${F} invoke>\n` +
					`<${F} invoke name="Bash">\n` +
					`<${F} parameter name="command" string="true">ls</${F} parameter>\n` +
					`<${F} invoke>\n` +
					`</${F} calls>`,
			),
		])

		expect(callsOf(body)).toHaveLength(2)
		expect(callsOf(body).map((call) => JSON.parse(call.function.arguments))).toEqual([
			{ command: "cd /tmp" },
			{ command: "ls" },
		])
		expect(textOf(body)).not.toContain("DSML")
	})

	describe("global non-stream tool bridge - DSML reply", () => {
		it("recovers DSML calls before any provider-specific response translation", () => {
			const response = {
				content: [
					"Saya jalankan dulu.\n",
					`<${F} calls><${F} invoke name="Bash"><${F} parameter name="command" string="true">ls</${F} parameter><${F} invoke></${F} calls>`,
				].join(""),
			}

			const bridged = applyOpenAIToolBridge(response, { tools: [BASH_TOOL] })

			expect(bridged.tool_calls).toHaveLength(1)
			expect(bridged.tool_calls[0].function.name).toBe("Bash")
			expect(JSON.parse(bridged.tool_calls[0].function.arguments)).toEqual({ command: "ls" })
			expect(bridged.content).toBe("Saya jalankan dulu.")
			expect(bridged.content).not.toContain("DSML")
		})
	})

	it("keeps the prose the model wrote before the call, and only once", async () => {
		const body = await run([
			deltaFrame("Saya cek dulu.\n"),
			deltaFrame(`<${F} calls>\n<${F} invoke name="Bash">\n`),
			deltaFrame(`<${F} parameter name="command">ls</${F} parameter>\n</${F} invoke>\n</${F} calls>`),
		])

		expect(callsOf(body)).toHaveLength(1)
		expect(textOf(body)).toBe("Saya cek dulu.\n")
	})

	it("keeps prose sharing the frame that starts the DSML marker", async () => {
		const body = await run([
			deltaFrame(
				`Saya cek dulu.\n<${F} calls>\n<${F} invoke name="Bash">\n<${F} parameter name="command">ls</${F} parameter>\n</${F} invoke>\n</${F} calls>`,
			),
		])

		expect(callsOf(body)).toHaveLength(1)
		expect(textOf(body)).toBe("Saya cek dulu.")
		expect(textOf(body)).not.toContain("DSML")
	})

	it("keeps the call a truncated reply declared, and strips the markup", async () => {
		const body = await run([deltaFrame(`<${F} calls>\n<${F} invoke name="Bash">`)])

		// The invoke never finished, so there are no arguments to recover — but the name is
		// declared, and a call the client can reject on its schema beats markup it must read
		// as prose while the turn stalls.
		expect(callsOf(body)).toHaveLength(1)
		expect(callsOf(body)[0].function.name).toBe("Bash")
		expect(textOf(body)).not.toContain("DSML")
		expect(finishOf(body)).toBe("tool_calls")
	})

	it("strips marker debris that declares no invoke at all", async () => {
		const body = await run([deltaFrame(`<${F} calls>\n`)])

		expect(callsOf(body)).toEqual([])
		expect(textOf(body)).not.toContain("DSML")
		expect(finishOf(body)).toBe("stop")
	})
})

describe("bridgeCodebuddyToolCalls - passthrough", () => {
	it("streams a reply with no DSML byte for byte", async () => {
		const frames = [deltaFrame("Halo, "), deltaFrame("ada yang bisa dibantu?")]
		const result = await bridgeCodebuddyToolCalls(
			{ response: sseResponse(frames), url: "u", headers: {}, transformedBody: {} },
			{ tools: [BASH_TOOL] },
			"cbai",
		)

		expect(await result.response.text()).toBe(`${frames.join("\n\n")}\n\ndata: [DONE]\n\n`)
	})

	it("does not truncate a normal reply ending with a possible marker prefix", async () => {
		const frame = deltaFrame("Contoh operator perbandingan: <")
		const result = await bridgeCodebuddyToolCalls(
			{ response: sseResponse([frame]), url: "u", headers: {}, transformedBody: {} },
			{ tools: [BASH_TOOL] },
			"cbai",
		)

		expect(await result.response.text()).toBe(`${frame}\n\ndata: [DONE]\n\n`)
	})

	it("returns the response untouched when the request carries no tools", async () => {
		const result = { response: sseResponse([deltaFrame(`<${F} calls>`)]), url: "u" }
		const bridged = await bridgeCodebuddyToolCalls(result, { tools: [] }, "cbai")

		expect(bridged).toBe(result)
	})

	it("does not require an event-stream content type when the streaming handler supplies a body", async () => {
		const result = {
			response: new Response(`${deltaFrame(`<${F} calls>`)}\n\ndata: [DONE]\n\n`, {
				status: 200,
				headers: { "Content-Type": "application/json" },
			}),
			url: "u",
		}
		const bridged = await bridgeCodebuddyToolCalls(result, { tools: [BASH_TOOL] }, "cbai")

		expect(bridged).not.toBe(result)
		expect(await bridged.response.text()).not.toContain("DSML")
	})
})

describe("global bridge export", () => {
	it("parses DSML for a Kiro-normalized OpenAI stream", async () => {
		const result = await bridgeTextToolCalls(
			{ response: sseResponse([deltaFrame(`<${F} calls>`)]), url: "u" },
			{ tools: [BASH_TOOL] },
			"kiro",
		)

		expect(await result.response.text()).not.toContain("DSML")
	})

	it("keeps the outer stream active while buffering a long DSML envelope", async () => {
		const original = globalThis.setInterval
		const intervals: (() => void)[] = []
		globalThis.setInterval = ((callback: () => void) => {
			intervals.push(callback)
			return 1 as unknown as ReturnType<typeof setInterval>
		}) as typeof setInterval

		// The keepalive only exists to prove the stream is alive *while* the reply is
		// held back waiting for the envelope to close. So the upstream has to stall
		// mid-envelope: a body that delivers everything at once closes the buffering
		// window before the timer can fire, and the tick is then correctly a no-op.
		let releaseUpstream: () => void = () => {}
		const stalled = new Promise<void>((resolve) => {
			releaseUpstream = resolve
		})
		const upstream = new Response(
			new ReadableStream({
				async start(controller) {
					const enc = new TextEncoder()
					controller.enqueue(enc.encode(`${deltaFrame(`<${F} calls>\n<${F} invoke name="Bash">`)}\n\n`))
					await stalled
					controller.enqueue(
						enc.encode(
							`${deltaFrame(
								`<${F} parameter name="command" string="true">free -h</${F} parameter>\n</${F} invoke>\n</${F} calls>`,
							)}\n\ndata: [DONE]\n\n`,
						),
					)
					controller.close()
				},
			}),
			{ status: 200, headers: { "Content-Type": "text/event-stream" } },
		)

		try {
			const result = await bridgeTextToolCalls(
				{ response: upstream, url: "u" },
				{ tools: [BASH_TOOL] },
				"kiro",
			)
			expect(intervals).toHaveLength(1)

			// Let the marker frame be absorbed so buffering is on, then let the timer
			// tick - this is the state the keepalive is for.
			await new Promise((resolve) => setTimeout(resolve, 20))
			intervals[0]()
			releaseUpstream()

			const output = await result.response.text()
			expect(output).toContain(": 9router-stream-active")
			// The comment must not disturb the reply: the call still arrives intact.
			expect(callsOf(output)).toHaveLength(1)
			expect(callsOf(output)[0].function.name).toBe("Bash")
			expect(finishOf(output)).toBe("tool_calls")
		} finally {
			globalThis.setInterval = original
		}
	})

	it("cancels the upstream reader and stops keepalive when the client cancels", async () => {
		const encoder = new TextEncoder()
		const original = globalThis.setInterval
		const intervals: Array<() => void> = []
		globalThis.setInterval = ((fn: () => void) => {
			intervals.push(fn)
			return 123 as unknown as ReturnType<typeof setInterval>
		}) as unknown as typeof setInterval

		let upstreamCancelled = false
		const upstream = new Response(
			new ReadableStream({
				start(controller) {
					controller.enqueue(encoder.encode(deltaFrame(`<${F} calls>\n`)))
				},
				cancel() {
					upstreamCancelled = true
				},
			}),
			{ status: 200, headers: { "Content-Type": "text/event-stream" } },
		)

		try {
			const result = await bridgeTextToolCalls(
				{ response: upstream, url: "u" },
				{ tools: [BASH_TOOL] },
				"kiro",
			)
			await new Promise((resolve) => setTimeout(resolve, 10))
			await result.response.body!.cancel("client aborted")
			expect(upstreamCancelled).toBe(true)
			expect(() => intervals[0]?.()).not.toThrow()
		} finally {
			globalThis.setInterval = original
		}
	})
})

describe("a Claude client of CodeBuddy", () => {
	it("receives tool_use, not the markup", async () => {
		const bridged = await bridgeCodebuddyToolCalls(
			{
				response: sseResponse([
					deltaFrame(`<${F} calls>\n<${F} invoke name="Bash">\n`),
					deltaFrame(`<${F} parameter name="command">free -h</${F} parameter>\n`),
					deltaFrame(`</${F} invoke>\n</${F} calls>`),
				]),
				url: "u",
				headers: {},
				transformedBody: {},
			},
			{ tools: [BASH_TOOL] },
			"cbai",
		)

		// The real openai→claude pipeline the /v1/messages route runs.
		const transform = createSSEStream({
			mode: "translate",
			targetFormat: FORMATS.OPENAI,
			sourceFormat: FORMATS.CLAUDE,
			provider: "codebuddy-intl",
			model: "deepseek-v4-pro",
			body: { model: "deepseek-v4-pro", messages: [], tools: [BASH_TOOL] },
		})
		const reader = bridged.response.body.pipeThrough(transform).getReader()
		let out = ""
		for (;;) {
			const { done, value } = await reader.read()
			if (done) break
			out += new TextDecoder().decode(value, { stream: true })
		}

		expect(out).toContain('"type":"tool_use"')
		expect(out).toContain('"name":"Bash"')
		expect(out).toContain('"stop_reason":"tool_use"')
		expect(out).not.toContain("DSML")
	})
})

/**
 * The marker does not arrive in one frame. A real upstream stream sends a token at a time, so the
 * client is already being sent `<｜`, then `｜DSML｜`, before the whole marker is recognisable — and
 * those fragments used to reach it as assistant prose, ahead of the tool call. On the Anthropic
 * protocol that is a `text` block starting with `</｜｜DSML` next to the `tool_use` block.
 */
describe("bridgeCodebuddyToolCalls - a marker split across frames", () => {
	const INVOKE = `<${F} invoke name="Bash"><${F} parameter name="command" string="true">ls</${F} parameter></${F} invoke>`
	const oneTokenPerFrame = (text: string) => text.split("").map(deltaFrame)

	it("never forwards a marker fragment as prose", async () => {
		const body = await run(oneTokenPerFrame(INVOKE))

		expect(callsOf(body)).toHaveLength(1)
		expect(textOf(body)).toBe("")
	})

	it("keeps the prose that came before it, and only that", async () => {
		const body = await run(oneTokenPerFrame(`Sure:\n${INVOKE}`))

		expect(textOf(body)).toBe("Sure:\n")
		expect(callsOf(body)[0].function.arguments).toBe('{"command":"ls"}')
	})

	it("forwards prose ending in `<` unchanged when no marker follows", async () => {
		// The hold-back must not swallow legitimate text: `x <` is not the start of markup.
		const prose = "The value must satisfy x <"
		const body = await run(oneTokenPerFrame(prose))

		expect(textOf(body)).toBe(prose)
		expect(callsOf(body)).toEqual([])
		// No markup: the reply is untouched, so the upstream's own frames pass straight through.
		expect(body).not.toContain("tool_calls")
	})

	it("forwards a reply that only looks like markup unchanged", async () => {
		const prose = "<div>hello</div> and a literal <| on its own"
		const body = await run(oneTokenPerFrame(prose))

		expect(textOf(body)).toBe(prose)
		expect(callsOf(body)).toEqual([])
	})
})
