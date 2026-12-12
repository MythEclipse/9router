import { beforeEach, describe, expect, it, vi } from "vitest"

const db = vi.hoisted(() => ({
	getProviderConnections: vi.fn(),
	getSettings: vi.fn(),
	updateProviderConnection: vi.fn(),
}))

vi.mock("@/lib/localDb", () => db)
vi.mock("@/lib/network/connectionProxy", () => ({
	pickProxyPoolId: vi.fn(),
	resolveConnectionProxyConfig: vi.fn().mockResolvedValue({}),
}))
vi.mock("@/shared/constants/providers.js", () => ({
	FREE_PROVIDERS: {},
	resolveProviderId: (provider) => provider,
}))
vi.mock("@/sse/utils/logger.js", () => ({
	debug: vi.fn(),
	info: vi.fn(),
	warn: vi.fn(),
}))

const { getProviderCredentials } = await import("../../apps/web/src/sse/services/auth.js")

describe("round-robin reaches the whole account pool", () => {
	const connections: Array<Record<string, unknown>> = []
	let tick = 0

	beforeEach(() => {
		vi.clearAllMocks()
		tick = 0
		connections.length = 0
		for (let i = 1; i <= 25; i++) {
			connections.push({
				id: `acc-${i}`,
				provider: "openai",
				priority: 1,
				// The exact shape reported by the user: seven accounts sit at zero
				// strikes, the other eighteen carry old ones. A hard "lowest
				// failure count" filter locks those eighteen out forever.
				rateLimitCount: i >= 11 && i <= 17 ? 0 : 2,
			})
		}
		db.getProviderConnections.mockImplementation(async () => connections)
		db.getSettings.mockResolvedValue({
			fallbackStrategy: "round-robin",
			stickyRoundRobinLimit: 1,
		})
		db.updateProviderConnection.mockImplementation(
			async (id: string, patch: Record<string, unknown>) => {
				const conn = connections.find((c) => c.id === id)
				if (conn && patch.lastUsedAt) {
					conn.lastUsedAt = new Date(Date.parse("2026-01-01T00:00:00Z") + ++tick * 1000).toISOString()
					conn.consecutiveUseCount = patch.consecutiveUseCount
				}
				return conn
			},
		)
	})

	it("does not strand 18 of 25 accounts behind seven low-strike accounts", async () => {
		const selected: string[] = []
		for (let i = 0; i < 25; i++) {
			const credentials = await getProviderCredentials("openai", null, "test")
			selected.push(credentials?.connectionId as string)
		}

		expect(new Set(selected).size).toBe(25)
		expect(selected).toContain("acc-1")
		expect(selected).toContain("acc-25")
	})
})
