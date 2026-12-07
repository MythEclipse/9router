import { describe, expect, test } from "vitest"
import {
	buildProxiedInit,
	egressChanged,
	isBunRuntime,
} from "../../apps/api/src/domain/proxy-egress"

// The proxy test used `undici.ProxyAgent` on every runtime. Under Bun, `fetch` ignores
// a dispatcher, so the probe dialled the target directly and reported a healthy 200 for
// a proxy that was not there at all — confirmed against a dead proxy
// (`http://127.0.0.1:1` answered `{ok:true,status:200}`) before the fix.
//
// The decision is pinned as a pure function so it holds on whichever engine runs the
// tests; the probe only supplies the values.

describe("isBunRuntime", () => {
	test("detects Bun by its global", () => {
		expect(isBunRuntime({ Bun: {} })).toBe(true)
	})

	test("treats anything else as Node", () => {
		expect(isBunRuntime({})).toBe(false)
	})
})

describe("buildProxiedInit", () => {
	test("on Bun it carries the native proxy option and drops the dispatcher", () => {
		// A dispatcher here would be silently ignored while suggesting the proxy is
		// honoured — the exact shape of the bug.
		const init = { method: "GET", dispatcher: { fake: true }, headers: { a: "b" } }
		const built = buildProxiedInit(init, "http://127.0.0.1:9999", true)

		expect(built.proxy).toBe("http://127.0.0.1:9999")
		expect(built).not.toHaveProperty("dispatcher")
		// Everything else survives: the probe's method and headers must not be lost.
		expect(built.method).toBe("GET")
		expect(built.headers).toEqual({ a: "b" })
	})

	test("on Node it leaves the init alone, so the caller's dispatcher carries the proxy", () => {
		const dispatcher = { fake: true }
		const init = { method: "GET", dispatcher }
		const built = buildProxiedInit(init, "http://127.0.0.1:9999", false)

		expect(built).toBe(init)
		expect(built.dispatcher).toBe(dispatcher)
		expect(built).not.toHaveProperty("proxy")
	})

	test("never mutates the init it was given", () => {
		const init = { method: "GET", dispatcher: { fake: true } }
		buildProxiedInit(init, "http://127.0.0.1:9999", true)
		expect(init).toHaveProperty("dispatcher")
		expect(init).not.toHaveProperty("proxy")
	})
})

describe("the egress comparison the probe reports", () => {
	test("an unchanged address is the failure a status code cannot see", () => {
		// 200, but from the host's own IP: the proxy answered and did not carry it.
		expect(egressChanged("198.51.100.4", "198.51.100.4")).toBe(false)
	})

	test("a different address proves the proxy carried the traffic", () => {
		expect(egressChanged("203.0.113.7", "198.51.100.4")).toBe(true)
	})

	test("unknown on either side is not a claim", () => {
		expect(egressChanged(null, "198.51.100.4")).toBeNull()
		expect(egressChanged("203.0.113.7", null)).toBeNull()
	})
})
