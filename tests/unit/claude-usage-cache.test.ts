import { beforeEach, describe, expect, it, vi } from "vitest"

const proxyAwareFetchMock = vi.fn()
vi.mock("../../apps/web/open-sse/utils/proxyFetch.js", () => ({
	proxyAwareFetch: proxyAwareFetchMock,
}))

const { getClaudeUsage } = await import("../../apps/web/open-sse/services/usage/claude.js")

describe("claude usage cache", () => {
	beforeEach(() => {
		proxyAwareFetchMock.mockReset()
	})

	it("does not pin a failed in-flight promise in usageCache after a soft failure", async () => {
		proxyAwareFetchMock
			.mockResolvedValueOnce({
				ok: false,
				status: 500,
				json: async () => ({ error: { message: "temp failure" } }),
			})
			.mockResolvedValueOnce({
				ok: false,
				status: 500,
			})
			.mockResolvedValueOnce({
				ok: true,
				status: 200,
				json: async () => ({
					five_hour: { utilization: 12, resets_at: "2026-11-28T00:00:00Z" },
				}),
			})

		const first = await getClaudeUsage("tok-soft-fail-1")
		expect(first.quotas).toBeUndefined()

		const second = await getClaudeUsage("tok-soft-fail-1")
		expect(second.quotas).toBeDefined()
		expect(second.quotas["session (5h)"].used).toBe(12)
	})
})
