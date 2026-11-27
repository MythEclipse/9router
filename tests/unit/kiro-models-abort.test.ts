import { afterEach, describe, expect, it, vi } from "vitest"
import {
	clearKiroModelCache,
	resolveKiroModels,
} from "../../apps/web/open-sse/services/kiroModels.js"

const originalFetch = globalThis.fetch

afterEach(() => {
	globalThis.fetch = originalFetch
	clearKiroModelCache()
	vi.restoreAllMocks()
})

describe("resolveKiroModels abort signal handling", () => {
	it("removes abort listener after fetch completes", async () => {
		const ctrl = new AbortController()
		const removeSpy = vi.spyOn(ctrl.signal, "removeEventListener")
		globalThis.fetch = vi.fn().mockResolvedValueOnce(
			new Response(JSON.stringify({ models: [{ modelId: "claude-sonnet-4-5" }] }), {
				status: 200,
				headers: { "Content-Type": "application/json" },
			}),
		) as unknown as typeof fetch

		const res = await resolveKiroModels(
			{
				accessToken: "tok",
				providerSpecificData: { profileArn: "arn:aws:codewhisperer:us-east-1:123:profile/abc" },
			},
			{ signal: ctrl.signal, forceRefresh: true },
		)

		expect(res?.models.length).toBeGreaterThanOrEqual(1)
		expect(removeSpy).toHaveBeenCalledWith("abort", expect.any(Function))
	})

	it("aborts immediately when passed an already-aborted signal", async () => {
		const ctrl = new AbortController()
		ctrl.abort("already_aborted")
		let seenSignal: AbortSignal | undefined
		globalThis.fetch = vi.fn().mockImplementation((_url: string, init?: RequestInit) => {
			seenSignal = init?.signal ?? undefined
			return Promise.reject(new DOMException("Aborted", "AbortError"))
		}) as unknown as typeof fetch

		const res = await resolveKiroModels(
			{
				accessToken: "tok",
				providerSpecificData: { profileArn: "arn:aws:codewhisperer:us-east-1:123:profile/abc" },
			},
			{ signal: ctrl.signal, forceRefresh: true },
		)

		expect(res).toBeNull()
		expect(seenSignal?.aborted).toBe(true)
	})
})
