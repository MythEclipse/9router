import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import {
	isRotatablePool,
	resetVpnRotation,
	rotateVpnExit,
	VPN_ROTATE_COOLDOWN_MS,
} from "../../apps/web/src/lib/network/vpnRotation.ts"

const POOL = { id: "p1", vpnRotateUrl: "http://127.0.0.1:18889/rotate" }

function okResponse(body: Record<string, unknown> = { ok: true }) {
	return { ok: true, json: async () => body }
}

describe("isRotatablePool", () => {
	it("accepts a pool that declares a rotator", () => {
		expect(isRotatablePool(POOL)).toBe(true)
	})

	it("rejects a pool without one", () => {
		expect(isRotatablePool({ id: "p1", proxyUrl: "http://x:1" })).toBe(false)
	})

	it("rejects a blank rotator url", () => {
		expect(isRotatablePool({ id: "p1", vpnRotateUrl: "   " })).toBe(false)
	})

	it("rejects null and undefined", () => {
		expect(isRotatablePool(null)).toBe(false)
		expect(isRotatablePool(undefined)).toBe(false)
	})
})

describe("rotateVpnExit", () => {
	beforeEach(() => {
		resetVpnRotation()
		vi.unstubAllGlobals()
	})
	afterEach(() => {
		vi.unstubAllGlobals()
		resetVpnRotation()
	})

	it("posts to the rotator and reports success", async () => {
		const calls: Array<{ url: unknown; init: any }> = []
		vi.stubGlobal("fetch", async (url: unknown, init: any) => {
			calls.push({ url, init })
			return okResponse()
		})
		await expect(rotateVpnExit(POOL, "rate_limit_429")).resolves.toBe(true)
		expect(calls).toHaveLength(1)
		expect(calls[0].url).toBe(POOL.vpnRotateUrl)
		expect(calls[0].init.method).toBe("POST")
		expect(JSON.parse(calls[0].init.body).reason).toBe("rate_limit_429")
	})

	it("does not rotate a pool without a rotator", async () => {
		const fetchSpy = vi.fn()
		vi.stubGlobal("fetch", fetchSpy)
		await expect(rotateVpnExit({ id: "p1" })).resolves.toBe(false)
		expect(fetchSpy).not.toHaveBeenCalled()
	})

	// Fail-open: a broken rotator must not turn a rate limit into a hang, and must not
	// report success — the caller uses true to decide the pool is worth retrying, and a
	// false success retries an exit that never changed.
	it("reports false when the rotator is unreachable", async () => {
		vi.stubGlobal("fetch", async () => {
			throw new Error("ECONNREFUSED")
		})
		await expect(rotateVpnExit(POOL)).resolves.toBe(false)
	})

	it("reports false on a non-2xx", async () => {
		vi.stubGlobal("fetch", async () => ({ ok: false, status: 502, json: async () => ({}) }))
		await expect(rotateVpnExit(POOL)).resolves.toBe(false)
	})

	it("reports false when the rotator answers ok:false", async () => {
		vi.stubGlobal("fetch", async () => okResponse({ ok: false, error: "no profiles" }))
		await expect(rotateVpnExit(POOL)).resolves.toBe(false)
	})

	it("reports false when the body is not json", async () => {
		vi.stubGlobal("fetch", async () => ({
			ok: true,
			json: async () => {
				throw new Error("not json")
			},
		}))
		await expect(rotateVpnExit(POOL)).resolves.toBe(false)
	})

	// A burst of 429s is the normal case, not the exception: parallel requests hit the
	// limit together. Each dialling its own tunnel would leave the last one to arrive
	// invalidating the exit the earlier ones already validated, so they share one dial.
	it("dedupes concurrent rotations into one dial", async () => {
		let dials = 0
		vi.stubGlobal("fetch", async () => {
			dials += 1
			await new Promise((r) => setTimeout(r, 20))
			return okResponse()
		})
		const results = await Promise.all([
			rotateVpnExit(POOL),
			rotateVpnExit(POOL),
			rotateVpnExit(POOL),
			rotateVpnExit(POOL),
		])
		expect(dials).toBe(1)
		expect(results).toEqual([true, true, true, true])
	})

	it("does not re-dial inside the cooldown", async () => {
		let dials = 0
		vi.stubGlobal("fetch", async () => {
			dials += 1
			return okResponse()
		})
		await rotateVpnExit(POOL)
		await rotateVpnExit(POOL)
		await rotateVpnExit(POOL)
		expect(dials).toBe(1)
	})

	// Inside the cooldown the answer is true on purpose: the caller then retries on the
	// exit that was just dialled instead of excluding the pool over a limit the new exit
	// may not share. False here would make a healthy rotation look like a failure.
	it("reports true inside the cooldown so the caller retries the fresh exit", async () => {
		vi.stubGlobal("fetch", async () => okResponse())
		await rotateVpnExit(POOL)
		await expect(rotateVpnExit(POOL)).resolves.toBe(true)
	})

	it("re-dials after the cooldown expires", async () => {
		let dials = 0
		vi.stubGlobal("fetch", async () => {
			dials += 1
			return okResponse()
		})
		const nowSpy = vi.spyOn(Date, "now")
		const t0 = 1_000_000
		nowSpy.mockReturnValue(t0)
		await rotateVpnExit(POOL)
		nowSpy.mockReturnValue(t0 + VPN_ROTATE_COOLDOWN_MS + 1)
		await rotateVpnExit(POOL)
		expect(dials).toBe(2)
		nowSpy.mockRestore()
	})

	it("tracks pools independently", async () => {
		const seen: unknown[] = []
		vi.stubGlobal("fetch", async (url: unknown) => {
			seen.push(url)
			return okResponse()
		})
		await rotateVpnExit({ id: "a", vpnRotateUrl: "http://r/a" })
		await rotateVpnExit({ id: "b", vpnRotateUrl: "http://r/b" })
		expect(seen).toEqual(["http://r/a", "http://r/b"])
	})

	it("allows a retry after a failed dial instead of cooling down", async () => {
		let dials = 0
		vi.stubGlobal("fetch", async () => {
			dials += 1
			if (dials === 1) throw new Error("boom")
			return okResponse()
		})
		await expect(rotateVpnExit(POOL)).resolves.toBe(false)
		await expect(rotateVpnExit(POOL)).resolves.toBe(true)
		expect(dials).toBe(2)
	})
})
