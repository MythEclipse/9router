import { describe, expect, it, vi } from "vitest"

const mocks = vi.hoisted(() => {
	const listeners = new Map<string, Set<unknown>>()
	const emitter = {
		on(ev: string, fn: unknown) {
			if (!listeners.has(ev)) listeners.set(ev, new Set())
			listeners.get(ev)!.add(fn)
		},
		off(ev: string, fn: unknown) {
			listeners.get(ev)?.delete(fn)
		},
		listenerCount(ev: string) {
			return listeners.get(ev)?.size ?? 0
		},
	}
	let resolveStats: (() => void) | null = null
	const getUsageStats = vi.fn(
		() =>
			new Promise((resolve) => {
				resolveStats = () => resolve({ totalRequests: 0 })
			}),
	)
	return { emitter, getUsageStats, finishStats: () => resolveStats?.() }
})

vi.mock("../../apps/web/src/lib/usageDb.js", () => ({
	getUsageStats: mocks.getUsageStats,
	getActiveRequests: vi.fn().mockResolvedValue({
		activeRequests: [],
		recentRequests: [],
		errorProvider: null,
	}),
	statsEmitter: mocks.emitter,
}))

vi.mock("@9router/auth/dashboardPermissions", () => ({
	getSessionContext: vi.fn().mockResolvedValue({
		session: null,
		permissions: { allowedModels: "*" },
		apiKeyFilter: null,
		allowedModels: "*",
	}),
}))

import { GET } from "../../apps/web/src/app/api/usage/stream/route.js"

describe("GET /api/usage/stream cancel during initial send", () => {
	it("does not leak statsEmitter listeners if cancelled before initial getUsageStats resolves", async () => {
		const res = await GET(new Request("http://localhost/api/usage/stream?period=24h"))
		const reader = res.body!.getReader()
		await reader.cancel("client_closed")

		mocks.finishStats()
		await new Promise((r) => setTimeout(r, 15))

		expect(mocks.emitter.listenerCount("update")).toBe(0)
		expect(mocks.emitter.listenerCount("pending")).toBe(0)
	})
})
