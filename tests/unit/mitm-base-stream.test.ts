import { EventEmitter } from "node:events"
import { describe, expect, it, vi } from "vitest"
import { pipeSSE, pipeTransformedEventStream } from "../../apps/web/src/mitm/handlers/base.js"

function makeFakeRes() {
	const res = new EventEmitter() as EventEmitter & {
		statusCode: number
		headers: Record<string, string>
		chunks: Array<string | Buffer>
		writableEnded: boolean
		writeHead: (status: number, headers: Record<string, string>) => void
		write: (chunk: string | Buffer) => void
		end: (chunk?: string | Buffer) => void
	}
	res.statusCode = 200
	res.headers = {}
	res.chunks = []
	res.writableEnded = false
	res.writeHead = (status, headers) => {
		res.statusCode = status
		res.headers = headers
	}
	res.write = (chunk) => {
		res.chunks.push(chunk)
	}
	res.end = (chunk) => {
		if (chunk) res.chunks.push(chunk)
		res.writableEnded = true
	}
	return res
}

describe("mitm base stream piping", () => {
	it("cancels upstream reader when client disconnects during pipeSSE", async () => {
		const cancel = vi.fn().mockResolvedValue(undefined)
		let pullCount = 0
		const body = new ReadableStream({
			pull(controller) {
				pullCount++
				if (pullCount === 1) {
					controller.enqueue(new TextEncoder().encode("data: first\n\n"))
				}
			},
			cancel,
		})
		const routerRes = new Response(body, {
			status: 200,
			headers: { "content-type": "text/event-stream" },
		})
		const res = makeFakeRes()

		const done = pipeSSE(routerRes, res, null)
		await new Promise((r) => setTimeout(r, 15))
		res.emit("close")
		await done

		expect(cancel).toHaveBeenCalled()
	})

	it("flushes trailing SSE line without final newline in pipeTransformedEventStream", async () => {
		const body = new ReadableStream({
			start(controller) {
				controller.enqueue(new TextEncoder().encode('data: {"text":"tail"}'))
				controller.close()
			},
		})
		const routerRes = new Response(body, {
			status: 200,
			headers: { "content-type": "text/event-stream" },
		})
		const res = makeFakeRes()

		await pipeTransformedEventStream(
			routerRes,
			res,
			(parsed: { text?: string } | null) =>
				parsed?.text ? new TextEncoder().encode(parsed.text) : null,
			{},
		)

		expect(Buffer.concat(res.chunks.map((c) => Buffer.from(c))).toString("utf8")).toBe("tail")
		expect(res.writableEnded).toBe(true)
	})
})
