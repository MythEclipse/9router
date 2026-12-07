// The integration that matters: when a request through a rotatable pool comes back
// rate-limited, does the pool get SPARED from exclusion so the retry can reach the exit
// that was just dialled?
//
// That is the seam the whole feature turns on. Excluding the pool on a limit is correct
// for a list of independent proxies and wrong for one VPN: with a single pool the
// exclusion leaves nothing to retry, and the request dies while a fresh exit was one
// re-dial away. So the assertion is not "a rotation happened" — vpn-rotation.test.ts
// covers that — but "the pool was not excluded, and the connection was".
import { beforeEach, describe, expect, it, vi } from "vitest"

const POOL = {
	id: "fastvpn-namecheap-sg",
	name: "fastvpn-namecheap",
	proxyUrl: "http://127.0.0.1:18888",
	vpnRotateUrl: "http://127.0.0.1:18889/rotate",
}

const m = vi.hoisted(() => ({
	handleChatCore: vi.fn(),
	getProxyPoolById: vi.fn(),
	rotateVpnExit: vi.fn(),
	getProviderCredentials: vi.fn(),
	markAccountUnavailable: vi.fn(),
}))

vi.mock("../../apps/web/open-sse/handlers/chatCore.js", () => ({
	handleChatCore: m.handleChatCore,
}))
vi.mock("../../apps/web/open-sse/services/projectId.js", () => ({
	getProjectIdForConnection: vi.fn(async () => null),
}))
vi.mock("../../apps/web/open-sse/translator/formats.js", () => ({
	detectFormatByEndpoint: vi.fn(() => "openai"),
}))
vi.mock("../../apps/web/open-sse/utils/upstreamHeaders.js", () => ({
	upstreamResponseHeaders: vi.fn(() => ({})),
}))
vi.mock("@/lib/headroom/detect", () => ({ DEFAULT_HEADROOM_URL: "http://localhost" }))
vi.mock("@/lib/pxpipe/events", () => ({ appendPxpipeEvent: vi.fn() }))
vi.mock("@/lib/pxpipe/loader", () => ({ getTransform: vi.fn(async () => null) }))
vi.mock("../../apps/web/src/sse/services/antigravityQuota.js", () => ({
	clearAntigravityStrikes: vi.fn(),
	handleAntigravityQuotaError: vi.fn(async () => null),
}))
vi.mock("../../apps/web/src/sse/services/auth.js", () => ({
	getProviderCredentials: m.getProviderCredentials,
	markAccountUnavailable: m.markAccountUnavailable,
	clearAccountError: vi.fn(),
}))
vi.mock("../../apps/web/src/sse/services/tokenRefresh.js", () => ({
	checkAndRefreshToken: vi.fn(async (_p: any, c: any) => c),
	updateProviderCredentials: vi.fn(),
}))
vi.mock("../../apps/web/src/sse/utils/logger.js", () => ({
	warn: vi.fn(),
	info: vi.fn(),
	debug: vi.fn(),
	error: vi.fn(),
}))
vi.mock("@/models", () => ({ getProxyPoolById: m.getProxyPoolById }))
vi.mock("@/lib/network/vpnRotation", () => ({
	isRotatablePool: (p: any) => Boolean(p?.vpnRotateUrl),
	rotateVpnExit: m.rotateVpnExit,
}))

const { tryNextAccount } = await import("../../apps/web/src/sse/handlers/chat/accountAttempt.ts")

const CREDENTIALS = {
	connectionId: "conn-1",
	connectionName: "Public",
	accessToken: "public",
	providerSpecificData: {
		connectionProxyPoolId: POOL.id,
		connectionProxyEnabled: true,
		connectionProxyUrl: POOL.proxyUrl,
	},
}

function rateLimitResponse() {
	return new Response(JSON.stringify({ error: { message: "rate limit reached" } }), {
		status: 429,
		headers: { "content-type": "application/json" },
	})
}

function makeCtx(provider = "kilocode") {
	const excludePoolIds = new Set<string>()
	const excludeConnectionIds = new Set<string>()
	const state = {
		excludePoolIds,
		excludeConnectionIds,
		lastError: null as string | null,
		lastStatus: null as number | null,
		recordFailure: vi.fn((f: any) => {
			if (f.proxyPoolId) excludePoolIds.add(f.proxyPoolId)
		}),
		shouldStopForBudget: vi.fn(() => false),
		logBudgetSpent: vi.fn(),
		noteAttemptStarted: vi.fn(),
	}
	return {
		ctx: {
			loop: {
				state,
				rotatePastFailure: vi.fn((f: any) => {
					excludeConnectionIds.add(f.connectionId)
					state.recordFailure(f)
				}),
			},
			body: { messages: [{ role: "user", content: "hi" }] },
			modelStr: `${provider}/big-pickle`,
			requestedModel: `${provider}/big-pickle`,
			calledModel: `${provider}/big-pickle`,
			provider,
			model: "big-pickle",
			effectiveModel: "big-pickle",
			modelMultipliers: null,
			isAntiProbe: false,
			chatSettings: {},
			clientRawRequest: null,
			request: null,
			apiKey: null,
			userAgent: "test",
		} as any,
		excludePoolIds,
		excludeConnectionIds,
	}
}

beforeEach(() => {
	vi.clearAllMocks()
	m.getProviderCredentials.mockResolvedValue(CREDENTIALS)
	m.getProxyPoolById.mockResolvedValue(POOL)
	m.rotateVpnExit.mockResolvedValue(true)
	m.markAccountUnavailable.mockResolvedValue({ shouldFallback: true, cooldownMs: 1000 })
	m.handleChatCore.mockResolvedValue({
		success: false,
		status: 429,
		error: "rate limit reached",
		response: rateLimitResponse(),
	})
})

describe("rate limit through a rotatable pool", () => {
	it("rotates the exit and spares the pool", async () => {
		const { ctx, excludePoolIds, excludeConnectionIds } = makeCtx()
		const outcome = await tryNextAccount(ctx)

		expect(m.rotateVpnExit).toHaveBeenCalledWith(POOL, "rate_limit_429")
		expect(excludePoolIds.has(POOL.id)).toBe(false)
		// The connection still goes: its session/credential state is what the limit
		// attached to. Only the pool is spared.
		expect(excludeConnectionIds.has(CREDENTIALS.connectionId)).toBe(true)
		expect(outcome.kind).toBe("continue")
	})

	it("excludes the pool when the rotator cannot deliver", async () => {
		m.rotateVpnExit.mockResolvedValue(false)
		const { ctx, excludePoolIds } = makeCtx()
		await tryNextAccount(ctx)
		expect(excludePoolIds.has(POOL.id)).toBe(true)
	})

	it("excludes the pool for a plain pool with no rotator", async () => {
		m.getProxyPoolById.mockResolvedValue({ id: POOL.id, proxyUrl: POOL.proxyUrl })
		const { ctx, excludePoolIds } = makeCtx()
		await tryNextAccount(ctx)
		expect(m.rotateVpnExit).not.toHaveBeenCalled()
		expect(excludePoolIds.has(POOL.id)).toBe(true)
	})

	// opencode's FreeUsageLimitError must NOT be gated off. An earlier version of this test
	// asserted the opposite, on the theory that the limit followed the session id. That
	// theory came from rotating the exit with an identical payload and reading the
	// identical 429 as proof the address was irrelevant — which does not follow, because a
	// spent session and a rejected payload predict the same result. The real cause of the
	// 429 in that experiment was `stream: false` in the body.
	it("rotates for opencode's FreeUsageLimitError, which is also what a rejected payload answers", async () => {
		m.handleChatCore.mockResolvedValue({
			success: false,
			status: 429,
			error: "Free usage limit reached. Free models work in OpenCode",
			response: rateLimitResponse(),
		})
		const { ctx } = makeCtx("opencode")
		await tryNextAccount(ctx)
		expect(m.rotateVpnExit).toHaveBeenCalled()
	})

	it("does not rotate for a request-scoped 400", async () => {
		m.handleChatCore.mockResolvedValue({
			success: false,
			status: 400,
			error: "maximum context length exceeded",
			response: new Response(JSON.stringify({ error: { message: "maximum context length" } }), {
				status: 400,
			}),
		})
		const { ctx } = makeCtx()
		await tryNextAccount(ctx)
		expect(m.rotateVpnExit).not.toHaveBeenCalled()
	})
})
