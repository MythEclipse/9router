import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"

const db = vi.hoisted(() => ({
	getProviderConnections: vi.fn(),
	getCombos: vi.fn(async () => []),
	getCustomModels: vi.fn(async () => []),
	getModelAliases: vi.fn(async () => ({})),
}))
const mocks = vi.hoisted(() => ({
	live: vi.fn(),
	disabled: vi.fn(async () => ({})),
}))
vi.mock("@/lib/localDb", () => db)
vi.mock("@/lib/disabledModelsDb", () => ({
	getDisabledModels: mocks.disabled,
}))
vi.mock("../../apps/web/open-sse/services/kiroModels.js", () => ({
	resolveKiroModels: mocks.live,
}))

import { buildModelsList } from "../../apps/web/src/app/api/v1/models/route.js"

const connection = {
	id: "fixture",
	provider: "openai-compatible-fixture",
	isActive: true,
	apiKey: "fixture",
	providerSpecificData: {
		prefix: "curated",
		baseUrl: "https://gateway.fixture/v1",
	},
}
beforeEach(() => {
	vi.clearAllMocks()
	db.getProviderConnections.mockResolvedValue([connection])
	db.getCustomModels.mockResolvedValue([])
	mocks.disabled.mockResolvedValue({})
	mocks.live.mockResolvedValue({
		models: [
			{
				id: "unrequested",
			},
		],
	})
	vi.stubGlobal(
		"fetch",
		vi.fn(async () =>
			Response.json({
				data: [
					{
						id: "upstream-live",
					},
				],
			}),
		),
	)
})
afterEach(() => vi.unstubAllGlobals())
/**
 * Fetch calls made against the node under test.
 *
 * A bare "fetch was not called" stopped being the invariant once no-auth free
 * providers started resolving their own live catalogue from the same request: the
 * opencode resolver runs on every list. What must never happen is a probe of the
 * fixture gateway, whose models are supposed to come from saved custom models or
 * an explicit per-connection list.
 */
function gatewayProbes() {
	return (fetch as unknown as { mock: { calls: unknown[][] } }).mock.calls.filter(([url]) =>
		String(url).includes("gateway.fixture"),
	)
}

describe("configured public model catalogs", () => {
	it("does not expand a compatible node beyond saved custom models", async () => {
		db.getCustomModels.mockResolvedValue([
			{
				providerAlias: connection.provider,
				id: "chosen",
				type: "llm",
			},
		])
		const models = await buildModelsList(["llm"])
		expect(models.some((m) => m.id === "curated/chosen")).toBe(true)
		expect(models.some((m) => m.id === "curated/upstream-live")).toBe(false)
		expect(gatewayProbes()).toEqual([])
	})
	it("uses the account catalog for providers with dynamic model discovery", async () => {
		db.getProviderConnections.mockResolvedValue([
			{
				id: "fixture",
				provider: "kiro",
				isActive: true,
				accessToken: "fixture",
				providerSpecificData: {},
			},
		])
		const models = await buildModelsList(["llm"])
		expect(models.some((m) => m.id === "kr/unrequested")).toBe(true)
		expect(models.some((m) => m.id === "kr/claude-sonnet-5")).toBe(false)
		expect(mocks.live).toHaveBeenCalledOnce()
	})
	it("still discovers models for an unconfigured compatible node", async () => {
		const models = await buildModelsList(["llm"])
		expect(models.some((m) => m.id === "curated/upstream-live")).toBe(true)
		expect(gatewayProbes()).toHaveLength(1)
	})
	it("keeps explicit per-connection model lists", async () => {
		db.getProviderConnections.mockResolvedValue([
			{
				...connection,
				providerSpecificData: {
					...connection.providerSpecificData,
					enabledModels: ["explicit"],
				},
			},
		])
		const models = await buildModelsList(["llm"])
		expect(models.some((m) => m.id === "curated/explicit")).toBe(true)
		expect(gatewayProbes()).toEqual([])
	})
	it("respects disabled saved models and still exposes no-auth free providers", async () => {
		db.getCustomModels.mockResolvedValue([
			{
				providerAlias: connection.provider,
				id: "chosen",
				type: "llm",
			},
		])
		mocks.disabled.mockResolvedValue({
			curated: ["chosen"],
		})
		const models = await buildModelsList(["llm"])
		expect(models.some((m) => m.id === "curated/chosen")).toBe(false)
		expect(models.some((m) => m.id === "oc/seaglass-alpha-free")).toBe(true)
		expect(models.some((m) => m.id === "oc/beam-free")).toBe(true)
		expect(models.some((m) => m.id === "oc/big-pickle")).toBe(true)
		// `oc` is the primary alias again; the `oc1` spelling only has to keep routing.
		expect(models.some((m) => m.id.startsWith("oc1/"))).toBe(false)
		// The CLI-backed oc2 lane was removed; only the HTTP opencode lane remains.
		expect(models.some((m) => m.id.startsWith("oc2/"))).toBe(false)
	})
})
