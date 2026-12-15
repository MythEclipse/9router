import { fileURLToPath } from "node:url"
import { afterAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import {
	MODEL_LOCK_CODEBUDDY_FREE,
	MODEL_LOCK_CODEBUDDY_PAID,
} from "../../apps/web/open-sse/services/accountFallback.js"

const productConfigPath = fileURLToPath(
	new URL("../fixtures/codebuddy-product.json", import.meta.url),
)
vi.stubEnv("ACC_PRODUCT_CONFIG_PATH", productConfigPath)
afterAll(() => vi.unstubAllEnvs())

const db = vi.hoisted(() => ({
	getProviderConnections: vi.fn(),
	updateProviderConnection: vi.fn(),
	getSettings: vi.fn(),
	getProxyPools: vi.fn(),
	validateApiKey: vi.fn(),
}))

vi.mock("@/lib/localDb", () => db)
vi.mock("@/lib/network/connectionProxy", () => ({
	pickProxyPoolId: vi.fn(),
	resolveConnectionProxyConfig: vi.fn().mockResolvedValue({}),
}))
vi.mock("@/sse/utils/logger.js", () => ({ debug: vi.fn(), info: vi.fn(), warn: vi.fn() }))
vi.mock("open-sse/services/usage.js", () => ({
	getUsageForProvider: vi.fn().mockResolvedValue({}),
	supportsUsage: vi.fn().mockReturnValue(true),
}))

const { clearQuotaObservations, primeQuotaObservation } = await import(
	"open-sse/services/quotaExhaustion.js"
)
const { resetQuotaPreflight } = await import("@/sse/services/quotaPreflight.js")
const { clearAccountError, getProviderCredentials, markAccountUnavailable } = await import(
	"@/sse/services/auth.js"
)

const NOW = new Date("2026-12-15T10:00:00.000Z")
const IN_ONE_HOUR = "2026-12-15T11:00:00.000Z"
const IN_SIX_DAYS = "2026-12-21T10:00:00.000Z"

beforeEach(() => {
	vi.clearAllMocks()
	clearQuotaObservations()
	resetQuotaPreflight()
	vi.useFakeTimers()
	vi.setSystemTime(NOW)
	db.getSettings.mockResolvedValue({})
	db.updateProviderConnection.mockResolvedValue({})
})

afterEach(() => {
	vi.useRealTimers()
})

describe("CodeBuddy two-tier locking (0x free vs <5% paid)", () => {
	it("locks only 0x free tier on frequency-limit 429 while keeping paid models usable", async () => {
		const resetsAtMs = new Date("2026-12-15T19:10:12+08:00").getTime()
		db.getProviderConnections.mockResolvedValue([
			{ id: "cb-1", email: "user@example.com", isActive: true, backoffLevel: 0 },
		])

		const res = await markAccountUnavailable(
			"cb-1",
			429,
			"usage exceeds frequency limit, but don't worry, your usage will reset at 2026-12-15 19:10:12 UTC+8, alternatively, you can switch to the other models to continue using it.",
			"codebuddy-intl",
			"deepseek-v4.1-flash",
			resetsAtMs,
		)

		expect(res.shouldFallback).toBe(true)
		expect(res.cooldownMs).toBe(resetsAtMs - NOW.getTime())
		const patch = db.updateProviderConnection.mock.calls[0][1]
		expect(patch[MODEL_LOCK_CODEBUDDY_FREE]).toBe(new Date(resetsAtMs).toISOString())
		expect(patch["modelLock_deepseek-v4.1-flash"]).toBe(new Date(resetsAtMs).toISOString())
		expect(patch).not.toHaveProperty("testStatus")
		expect(patch).not.toHaveProperty(MODEL_LOCK_CODEBUDDY_PAID)

		// Now simulate cb-1 with that active 0x free lock
		db.getProviderConnections.mockResolvedValue([
			{
				id: "cb-1",
				email: "user@example.com",
				isActive: true,
				[MODEL_LOCK_CODEBUDDY_FREE]: new Date(resetsAtMs).toISOString(),
				"modelLock_deepseek-v4.1-flash": new Date(resetsAtMs).toISOString(),
			},
		])

		// Free 0x model (hy3 or deepseek-v4.1-flash) is blocked
		await expect(
			getProviderCredentials("codebuddy-intl", null, "deepseek-v4.1-flash"),
		).resolves.toMatchObject({ allRateLimited: true })

		// Paid model (glm-5.2) on the EXACT SAME account is still usable!
		await expect(getProviderCredentials("codebuddy-intl", null, "glm-5.2")).resolves.toMatchObject({
			connectionId: "cb-1",
		})
	})

	it("locks paid models when remaining quota is < 5%, while keeping 0x free models usable", async () => {
		db.getProviderConnections.mockResolvedValue([
			{ id: "cb-low", email: "low@example.com", isActive: true },
			{ id: "cb-ok", email: "ok@example.com", isActive: true },
		])
		// cb-low has 2.5% pooled quota remaining (< 5%)
		primeQuotaObservation("cb-low", "codebuddy-intl", {
			Monthly: { name: "Monthly", used: 490, total: 500, resetAt: IN_SIX_DAYS, pooled: true },
			"Bonus Pack 1": {
				name: "Bonus Pack 1",
				used: 95,
				total: 100,
				resetAt: IN_ONE_HOUR,
				pooled: true,
			},
		})
		// cb-ok has 5% exactly (25/500) — must NOT be locked
		primeQuotaObservation("cb-ok", "codebuddy-intl", {
			Monthly: { name: "Monthly", used: 475, total: 500, resetAt: IN_SIX_DAYS, pooled: true },
		})

		// Paid model skips cb-low (< 5%) and selects cb-ok (5%)
		await expect(getProviderCredentials("codebuddy-intl", null, "glm-5.2")).resolves.toMatchObject({
			connectionId: "cb-ok",
		})
		expect(db.updateProviderConnection).toHaveBeenCalledWith("cb-low", {
			[MODEL_LOCK_CODEBUDDY_PAID]: IN_SIX_DAYS,
		})

		// Free 0x model on cb-low ONLY is still usable even with < 5% (or 0%) paid quota!
		db.getProviderConnections.mockResolvedValue([
			{ id: "cb-low", email: "low@example.com", isActive: true },
		])
		await expect(
			getProviderCredentials("codebuddy-intl", null, "deepseek-v4.1-flash"),
		).resolves.toMatchObject({ connectionId: "cb-low" })
	})

	it("locks only paid tier on non-frequency-limit 429 for paid models", async () => {
		db.getProviderConnections.mockResolvedValue([
			{ id: "cb-1", email: "user@example.com", isActive: true, backoffLevel: 0 },
		])

		const res = await markAccountUnavailable(
			"cb-1",
			429,
			JSON.stringify({ code: 14018, msg: "UsageLimitUserExhausted" }),
			"codebuddy-intl",
			"glm-5.2",
		)

		expect(res.shouldFallback).toBe(true)
		const patch = db.updateProviderConnection.mock.calls[0][1]
		expect(patch[MODEL_LOCK_CODEBUDDY_PAID]).toBeTruthy()
		expect(patch).not.toHaveProperty("testStatus")
		expect(patch).not.toHaveProperty(MODEL_LOCK_CODEBUDDY_FREE)
	})

	it("clears only the matching tier lock on clearAccountError", async () => {
		const future = new Date(NOW.getTime() + 600_000).toISOString()
		await clearAccountError(
			"cb-1",
			{
				id: "cb-1",
				provider: "codebuddy-intl",
				[MODEL_LOCK_CODEBUDDY_FREE]: future,
				[MODEL_LOCK_CODEBUDDY_PAID]: future,
				"modelLock_deepseek-v4.1-flash": future,
			} as any,
			"deepseek-v4.1-flash",
			"codebuddy-intl",
		)

		const patch = db.updateProviderConnection.mock.calls[0][1]
		expect(patch[MODEL_LOCK_CODEBUDDY_FREE]).toBeNull()
		expect(patch["modelLock_deepseek-v4.1-flash"]).toBeNull()
		expect(patch).not.toHaveProperty(MODEL_LOCK_CODEBUDDY_PAID)
	})
})
