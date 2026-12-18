import { mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"
import { makeAdmissionGate } from "9router-api/application/batches/admission"
import { afterEach, describe, expect, it, vi } from "vitest"

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms))

describe("concurrency and non-blocking optimizations", () => {
	afterEach(() => {
		vi.unstubAllEnvs()
		vi.restoreAllMocks()
	})

	it("makeAdmissionGate handles 100 parallel tasks with O(1) Set FIFO queue and abort eviction", async () => {
		const gate = makeAdmissionGate({ concurrency: 64, queueCap: 128 })
		let inFlight = 0
		let peak = 0

		await Promise.all(
			Array.from({ length: 100 }, () =>
				gate.run(async () => {
					inFlight += 1
					peak = Math.max(peak, inFlight)
					await sleep(5)
					inFlight -= 1
				}),
			),
		)

		expect(peak).toBe(64)
		expect(gate.snapshot().inFlight).toBe(0)
		expect(gate.snapshot().waiting).toBe(0)

		// Verify strict FIFO order and O(1) abort eviction
		const smallGate = makeAdmissionGate({ concurrency: 1, queueCap: 4 })
		const release1 = await smallGate.acquire()
		const order: number[] = []
		const ac = new AbortController()

		const w1 = smallGate.acquire().then((rel) => {
			order.push(1)
			rel()
		})
		const w2 = smallGate.acquire(ac.signal)
		const w3 = smallGate.acquire().then((rel) => {
			order.push(3)
			rel()
		})

		ac.abort()
		await expect(w2).rejects.toMatchObject({ name: "AbortError" })
		expect(smallGate.snapshot().waiting).toBe(2)

		release1()
		await Promise.all([w1, w3])
		expect(order).toEqual([1, 3])
	})

	it("getApiKeyByKey caches lookups and invalidates immediately on update/delete", async () => {
		vi.resetModules()
		delete global._dbAdapter
		const { createApiKey, getApiKeyByKey, updateApiKey, deleteApiKey, invalidateApiKeyCache } =
			await import("@9router/db/repos/apiKeysRepo")
		invalidateApiKeyCache()

		const created = await createApiKey(`cache-key-${Date.now()}`, "machine-1")
		const first = await getApiKeyByKey(created.key)
		const second = await getApiKeyByKey(created.key)
		expect(first?.id).toBe(created.id)
		expect(second?.id).toBe(created.id)
		// Returns a shallow copy so caller mutation cannot corrupt the cache
		expect(first).not.toBe(second)

		await updateApiKey(created.id, { isActive: false })
		const afterUpdate = await getApiKeyByKey(created.key)
		expect(afterUpdate?.isActive).toBe(false)

		await deleteApiKey(created.id)
		const afterDelete = await getApiKeyByKey(created.key)
		expect(afterDelete).toBeNull()
	})

	it("requestLogger async appendProviderChunk preserves exact order across rapid bursts", async () => {
		const cwdBefore = process.cwd()
		const tempCwd = mkdtempSync(path.join(tmpdir(), "9r-async-reqlog-"))
		process.chdir(tempCwd)
		vi.stubEnv("ENABLE_REQUEST_LOGS", "true")

		try {
			vi.resetModules()
			const { createRequestLogger } = await import("../../apps/web/open-sse/utils/requestLogger.js")
			const logger = await createRequestLogger("openai", "openai", "async-burst")
			expect(logger.sessionPath).toBeTruthy()

			const total = 25
			for (let i = 0; i < total; i++) {
				logger.appendProviderChunk(`chunk-${i}\n`)
			}

			// Wait for async append queue to drain
			await sleep(80)
			const content = readFileSync(path.join(logger.sessionPath!, "5_res_provider.txt"), "utf8")
			const expected = Array.from({ length: total }, (_, i) => `chunk-${i}\n`).join("")
			expect(content).toBe(expected)
		} finally {
			process.chdir(cwdBefore)
			rmSync(tempCwd, { recursive: true, force: true })
		}
	})

	it("errorPayloadLogger writes and rotates files asynchronously in parallel", async () => {
		const tempDir = mkdtempSync(path.join(tmpdir(), "9r-async-errlog-"))
		vi.stubEnv("ERROR_PAYLOAD_LOG_DIR", tempDir)
		vi.stubEnv("ENABLE_ERROR_PAYLOAD_LOGS", "true")
		vi.stubEnv("ERROR_PAYLOAD_MAX_FILES", "10")

		try {
			const { captureUpstreamErrorPayload } = await import(
				"../../apps/web/open-sse/utils/errorPayloadLogger.ts"
			)
			const results = await Promise.all(
				Array.from({ length: 12 }, (_, i) =>
					captureUpstreamErrorPayload({
						provider: "openai",
						model: `model-${i}`,
						statusCode: 500,
						rawMessage: `err-${i}`,
					}),
				),
			)
			expect(results.every((r) => Boolean(r.dumpFile))).toBe(true)
			const files = readdirSync(tempDir).filter((f) => f.endsWith(".json"))
			expect(files.length).toBeLessThanOrEqual(10)
		} finally {
			rmSync(tempDir, { recursive: true, force: true })
		}
	})

	it("GET /api/usage/stream coalesces concurrent getUsageStats calls across simultaneous clients", async () => {
		vi.resetModules()
		let resolveStats!: (v: unknown) => void
		const getUsageStats = vi.fn(
			() =>
				new Promise((resolve) => {
					resolveStats = resolve
				}),
		)
		const listeners = new Map<string, Set<unknown>>()
		vi.doMock("../../apps/web/src/lib/usageDb.js", () => ({
			getUsageStats,
			getActiveRequests: vi.fn().mockResolvedValue({
				activeRequests: [],
				recentRequests: [],
				errorProvider: null,
			}),
			statsEmitter: {
				on(ev: string, fn: unknown) {
					if (!listeners.has(ev)) listeners.set(ev, new Set())
					listeners.get(ev)!.add(fn)
				},
				off(ev: string, fn: unknown) {
					listeners.get(ev)?.delete(fn)
				},
			},
		}))
		vi.doMock("@9router/auth/dashboardPermissions", () => ({
			getSessionContext: vi.fn().mockResolvedValue({
				session: null,
				permissions: { allowedModels: "*" },
				apiKeyFilter: null,
				allowedModels: "*",
			}),
		}))

		const { GET } = await import("../../apps/web/src/app/api/usage/stream/route.js")
		const [res1, res2] = await Promise.all([
			GET(new Request("http://localhost/api/usage/stream?period=today")),
			GET(new Request("http://localhost/api/usage/stream?period=today")),
		])

		expect(getUsageStats).toHaveBeenCalledTimes(1)
		resolveStats({ totalRequests: 42 })
		await sleep(20)

		await res1.body?.cancel()
		await res2.body?.cancel()
	})

	it("caches providerConnections and proxyPools and invalidates immediately on writes", async () => {
		vi.resetModules()
		delete global._dbAdapter
		const { invalidateAllScopeCaches } = await import("../../packages/db/src/helpers/scopeCache.ts")
		invalidateAllScopeCaches()

		const {
			createProviderConnection,
			getProviderConnections,
			getProviderConnectionById,
			updateProviderConnection,
			deleteProviderConnection,
		} = await import("@9router/db/repos/connectionsRepo")
		const { createProxyPool, getProxyPools, getProxyPoolById, updateProxyPool, deleteProxyPool } =
			await import("@9router/db/repos/proxyPoolsRepo")

		const conn = await createProviderConnection({
			provider: "openai",
			authType: "apikey",
			name: `conn-${Date.now()}`,
			apiKey: "sk-test",
		})
		expect(conn).toBeTruthy()
		const list1 = await getProviderConnections({ provider: "openai", isActive: true })
		const list2 = await getProviderConnections({ provider: "openai", isActive: true })
		expect(list1.some((c) => c.id === conn!.id)).toBe(true)
		expect(list2.some((c) => c.id === conn!.id)).toBe(true)
		expect((await getProviderConnectionById(conn!.id))?.name).toBe(conn!.name)

		await updateProviderConnection(conn!.id, { name: "conn-updated" })
		expect((await getProviderConnectionById(conn!.id))?.name).toBe("conn-updated")

		await deleteProviderConnection(conn!.id)
		expect(await getProviderConnectionById(conn!.id)).toBeNull()

		const pool = await createProxyPool({
			name: `pool-${Date.now()}`,
			proxyUrl: "http://127.0.0.1:8080",
		})
		expect((await getProxyPools({ isActive: true })).some((p) => p.id === pool.id)).toBe(true)
		expect((await getProxyPoolById(pool.id))?.name).toBe(pool.name)

		await updateProxyPool(pool.id, { name: "pool-updated" })
		expect((await getProxyPoolById(pool.id))?.name).toBe("pool-updated")

		await deleteProxyPool(pool.id)
		expect(await getProxyPoolById(pool.id)).toBeNull()
	})

	it("clears PENDING row by indexed requestId and updates apiKey counters in one statement", async () => {
		vi.resetModules()
		delete global._dbAdapter
		const { getAdapter } = await import("../../packages/db/src/driver.ts")
		const { createApiKey, getApiKeyByKey, invalidateApiKeyCache } = await import(
			"@9router/db/repos/apiKeysRepo"
		)
		const { appendRequestLog, saveRequestUsage } = await import("@9router/db/repos/usageRepo")
		invalidateApiKeyCache()

		const key = await createApiKey(`usage-${Date.now()}`, "machine-1")
		const reqId = `req-${Date.now()}`

		await appendRequestLog({
			model: "gpt-4o",
			provider: "openai",
			status: "PENDING",
			requestId: reqId,
		})

		await saveRequestUsage({
			provider: "openai",
			model: "gpt-4o",
			apiKey: key.key,
			tokens: { prompt_tokens: 10, completion_tokens: 20 },
			status: "ok",
			requestId: reqId,
		})

		const db = await getAdapter()
		const pendingLeft = db.all<{ id: number }>(
			`SELECT id FROM usageHistory WHERE requestId = ? AND status = 'pending'`,
			[reqId],
		)
		expect(pendingLeft).toHaveLength(0)

		invalidateApiKeyCache()
		const updatedKey = await getApiKeyByKey(key.key)
		expect(updatedKey?.usedTokens).toBe(30)
		expect(updatedKey?.usedRequests).toBe(1)
	})
})
