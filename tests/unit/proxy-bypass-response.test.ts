import { Readable } from "node:stream"
import { describe, expect, it } from "vitest"
import {
	buildNodeIncomingResponse,
	createBypassRequest,
} from "../../apps/web/open-sse/utils/proxyFetch.js"

describe("proxyFetch MITM bypass response", () => {
	it("returns a standard Response with clone() and case-insensitive headers", async () => {
		const incoming = Readable.from([Buffer.from('{"ok":true}')]) as Readable & {
			statusCode: number
			statusMessage: string
			headers: Record<string, string | string[]>
		}
		incoming.statusCode = 200
		incoming.statusMessage = "OK"
		incoming.headers = {
			"content-type": "application/json",
			"set-cookie": ["a=1", "b=2"],
		}

		const response = buildNodeIncomingResponse(incoming)
		expect(response).toBeInstanceOf(Response)
		expect(typeof response.clone).toBe("function")
		expect(response.headers.get("Content-Type")).toBe("application/json")

		const cloned = response.clone()
		expect(await cloned.json()).toEqual({ ok: true })
		expect(await response.json()).toEqual({ ok: true })
	})

	it("rejects immediately with AbortError when signal is already aborted", async () => {
		const ac = new AbortController()
		ac.abort()
		await expect(
			createBypassRequest(new URL("https://example.com/v1/chat"), "127.0.0.1", {
				signal: ac.signal,
			}),
		).rejects.toMatchObject({ name: "AbortError" })
	})
})
