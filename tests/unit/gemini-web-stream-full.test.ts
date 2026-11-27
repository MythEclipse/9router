import { describe, expect, it, vi } from "vitest"

const { fetchMock } = vi.hoisted(() => ({ fetchMock: vi.fn() }))

vi.mock("../../apps/web/open-sse/utils/proxyFetch.js", () => ({
	default: fetchMock,
	proxyAwareFetch: fetchMock,
}))

import {
	GeminiWebExecutor,
	readGeminiStream,
	streamGeminiResponse,
} from "../../apps/web/open-sse/executors/gemini-web.js"

/** A wrb.fr frame whose `inner[4][0][1]` is the answer so far. */
function answerFrame(text: string): string {
	const inner = JSON.stringify({ 4: [{ 1: [text] }] })
	return `${JSON.stringify([["wrb.fr", null, inner]])}\n`
}

/** Google's own terminator: `[["e",<code>,...]]`. */
const TERMINAL_FRAME = `${JSON.stringify([["e", 4, null, null, 12345]])}\n`

function streamOf(...chunks: string[]): Response {
	const encoder = new TextEncoder()
	return new Response(
		new ReadableStream({
			start(controller) {
				for (const chunk of chunks) controller.enqueue(encoder.encode(chunk))
				controller.close()
			},
		}),
	)
}

describe("gemini-web stream read", () => {
	it("keeps reading past the first parseable frame", async () => {
		// The pre-fix reader stopped here, because `answerFrame` parses. The
		// terminal frame is the only signal that the reply is complete.
		const raw = await readGeminiStream(streamOf(answerFrame("Hel"), TERMINAL_FRAME))

		expect(raw).toContain("Hel")
		expect(raw).toContain('[["e"')
	})

	it("stops at the terminal frame instead of draining the connection", async () => {
		const raw = await readGeminiStream(
			streamOf(answerFrame("Hello"), TERMINAL_FRAME, answerFrame("SHOULD-NOT-APPEAR")),
		)

		expect(raw).toContain('[["e"')
		expect(raw).not.toContain("SHOULD-NOT-APPEAR")
	})

	it("returns what arrived when the stream closes with no terminal frame", async () => {
		const raw = await readGeminiStream(streamOf(answerFrame("partial")))

		expect(raw).toContain("partial")
	})

	it("answers an empty body with an empty string", async () => {
		expect(await readGeminiStream(new Response(null))).toBe("")
	})

	it("flushes trailing TextDecoder state when stream ends with truncated multibyte UTF-8", async () => {
		const res = new Response(
			new ReadableStream({
				start(controller) {
					controller.enqueue(new Uint8Array([0x61, 0xe2, 0x82])) // "a" + incomplete "€"
					controller.close()
				},
			}),
		)
		const raw = await readGeminiStream(res)
		expect(raw).toBe("a\ufffd")
	})
})

describe("gemini-web live incremental streaming", () => {
	it("emits first token before terminal frame and spreads arrivals over time", async () => {
		const encoder = new TextEncoder()
		const decoder = new TextDecoder()
		const GAP_MS = 120
		let releaseEnd: (() => void) | undefined

		const upstreamBody = new ReadableStream<Uint8Array>({
			async start(controller) {
				controller.enqueue(encoder.encode(answerFrame("Hello")))
				await new Promise((r) => setTimeout(r, GAP_MS))
				controller.enqueue(encoder.encode(answerFrame("Hello world")))
				await new Promise((r) => setTimeout(r, GAP_MS))
				controller.enqueue(encoder.encode(answerFrame("Hello world!")))
				// Park before TERMINAL_FRAME to prove we don't wait for completion.
				await new Promise<void>((resolve) => {
					releaseEnd = resolve
				})
				controller.enqueue(encoder.encode(TERMINAL_FRAME))
				controller.close()
			},
		})

		fetchMock.mockImplementation(async (url: string) => {
			if (String(url).includes("StreamGenerate")) {
				return new Response(upstreamBody, { status: 200 })
			}
			return new Response('<html>"SNlM0e":"test-at","cfb2h":"test-bl"</html>', { status: 200 })
		})

		const executor = new GeminiWebExecutor()
		const t0 = Date.now()
		const result = await executor.execute({
			model: "gemini-3.0-flash",
			stream: true,
			body: { model: "gemini-3.0-flash", stream: true, messages: [{ role: "user", content: "hi" }] },
			credentials: { cookie: "__Secure-1PSID=test-cookie-1" },
			signal: undefined,
			log: undefined,
		})

		expect(result.response.status).toBe(200)
		const reader = result.response.body!.getReader()
		const arrivals: Array<{ t: number; text: string }> = []
		while (arrivals.length < 3) {
			const { done, value } = await reader.read()
			if (done) break
			arrivals.push({ t: Date.now() - t0, text: decoder.decode(value) })
		}

		expect(arrivals.length).toBe(3)
		expect(arrivals[0].text).toContain('"content":"Hello"')
		expect(arrivals[1].text).toContain('"content":" world"')
		expect(arrivals[2].text).toContain('"content":"!"')
		// Arrivals must be spread out, not delivered in one burst at the end.
		expect(arrivals[2].t - arrivals[0].t).toBeGreaterThanOrEqual(GAP_MS)

		releaseEnd?.()
		// Drain terminator
		while (true) {
			const { done } = await reader.read()
			if (done) break
		}
	})

	it("aborts a stalled reader.read() once idleMs elapses", async () => {
		const encoder = new TextEncoder()
		const decoder = new TextDecoder()
		const stalledBody = new ReadableStream<Uint8Array>({
			start(controller) {
				controller.enqueue(encoder.encode(answerFrame("Hello")))
				// Never close and never send another byte.
			},
		})

		const started = Date.now()
		const streamed = await streamGeminiResponse(
			new Response(stalledBody, { status: 200 }),
			"gemini-3.0-flash",
			undefined,
			{ hardMs: 1000, idleMs: 60 },
		)
		expect(streamed.ok).toBe(true)
		if (!streamed.ok) return

		const reader = streamed.response.body!.getReader()
		let fullText = ""
		while (true) {
			const { done, value } = await reader.read()
			if (done) break
			fullText += decoder.decode(value)
		}
		expect(Date.now() - started).toBeLessThan(800)
		expect(fullText).toContain('"content":"Hello"')
		expect(fullText).toContain("[DONE]")
	})

	it("does not duplicate the shared prefix when Gemini revises text", async () => {
		const decoder = new TextDecoder()
		const streamed = await streamGeminiResponse(
			streamOf(answerFrame("Hello world"), answerFrame("Hello brave new world"), TERMINAL_FRAME),
			"gemini-3.0-flash",
		)
		expect(streamed.ok).toBe(true)
		if (!streamed.ok) return

		const reader = streamed.response.body!.getReader()
		let fullText = ""
		while (true) {
			const { done, value } = await reader.read()
			if (done) break
			fullText += decoder.decode(value)
		}
		expect(fullText).toContain('"content":"Hello world"')
		expect(fullText).toContain('"content":"brave new world"')
		expect(fullText).not.toContain('"content":"Hello brave new world"')
	})
})
