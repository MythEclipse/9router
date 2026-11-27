import { afterEach, describe, expect, it, vi } from "vitest"
import { waitForOAuthCallback } from "../../apps/web/src/lib/oauth/utils/waitForCallback.js"

describe("waitForOAuthCallback", () => {
	afterEach(() => {
		vi.useRealTimers()
	})

	it("clears the polling interval and closes the server on timeout", async () => {
		vi.useFakeTimers()
		const close = vi.fn()
		const promise = waitForOAuthCallback(() => null, close, 500)
		const assertion = expect(promise).rejects.toThrow("Authentication timeout")

		await vi.advanceTimersByTimeAsync(500)
		await assertion

		expect(close).toHaveBeenCalledTimes(1)
		expect(vi.getTimerCount()).toBe(0)
	})

	it("resolves with callback params and closes the server", async () => {
		vi.useFakeTimers()
		let params: { code: string } | null = null
		const close = vi.fn()

		const promise = waitForOAuthCallback(() => params, close, 5000)
		params = { code: "abc" }
		await vi.advanceTimersByTimeAsync(100)

		await expect(promise).resolves.toEqual({ code: "abc" })
		expect(close).toHaveBeenCalledTimes(1)
		expect(vi.getTimerCount()).toBe(0)
	})
})
