import { afterEach, describe, expect, it, vi } from "vitest"
import { BaseExecutor, isTransientProxyTunnelError } from "../../apps/web/open-sse/executors/base"

const proxyAwareFetchMock = vi.hoisted(() => vi.fn())

vi.mock("../../apps/web/open-sse/utils/proxyFetch.ts", () => ({
	proxyAwareFetch: proxyAwareFetchMock,
}))

class TestExecutor extends BaseExecutor {
	constructor() {
		super("test-proxy-retry", {
			baseUrl: "https://example.com/v1/chat/completions",
			headers: {},
		})
	}
}

afterEach(() => {
	vi.clearAllMocks()
})

describe("isTransientProxyTunnelError", () => {
	it("matches transient 503/rotation proxy errors", () => {
		expect(
			isTransientProxyTunnelError(
				new Error(
					"[ProxyFetch] Proxy required but failed (Proxy refused to open a tunnel: 503 Service Unavailable); direct fallback blocked to protect main IP.",
				),
			),
		).toBe(true)
		expect(
			isTransientProxyTunnelError(
				new Error("[ProxyFetch] Proxy required but failed (ECONNREFUSED); direct fallback blocked."),
			),
		).toBe(true)
	})

	it("does not match 407 auth errors or non-proxy errors", () => {
		expect(
			isTransientProxyTunnelError(
				new Error(
					"[ProxyFetch] Proxy required but failed (HTTP 407 Proxy Authentication Required); direct fallback blocked.",
				),
			),
		).toBe(false)
		expect(isTransientProxyTunnelError(new Error("ECONNRESET"))).toBe(false)
	})
})

describe("BaseExecutor proxy tunnel retry", () => {
	it("keeps retrying beyond the default 3 attempts while the proxy returns 503", async () => {
		const transientErr = new Error(
			"[ProxyFetch] Proxy required but failed (Proxy refused to open a tunnel: 503 Service Unavailable); direct fallback blocked to protect main IP.",
		)
		proxyAwareFetchMock
			.mockRejectedValueOnce(transientErr)
			.mockRejectedValueOnce(transientErr)
			.mockRejectedValueOnce(transientErr)
			.mockRejectedValueOnce(transientErr)
			.mockResolvedValueOnce(new Response(JSON.stringify({ ok: true }), { status: 200 }))

		vi.useFakeTimers()
		const executor = new TestExecutor()
		const promise = executor.execute({
			model: "test-model",
			body: { messages: [] },
			stream: false,
			credentials: {},
		})

		for (let i = 0; i < 4; i++) {
			await vi.advanceTimersByTimeAsync(3000)
		}
		const result = await promise
		vi.useRealTimers()

		expect(result.response.status).toBe(200)
		expect(proxyAwareFetchMock).toHaveBeenCalledTimes(5)
	})

	it("aborts immediately when signal is aborted during proxy retry backoff", async () => {
		const transientErr = new Error(
			"[ProxyFetch] Proxy required but failed (Proxy refused to open a tunnel: 503 Service Unavailable); direct fallback blocked to protect main IP.",
		)
		proxyAwareFetchMock.mockRejectedValue(transientErr)

		const ctrl = new AbortController()
		const executor = new TestExecutor()
		const promise = executor.execute({
			model: "test-model",
			body: { messages: [] },
			stream: false,
			credentials: {},
			signal: ctrl.signal,
		})

		await Promise.resolve()
		await Promise.resolve()
		ctrl.abort()

		await expect(promise).rejects.toMatchObject({ name: "AbortError" })
	})
})
