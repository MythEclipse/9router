import { fileURLToPath } from "node:url"
import { afterAll, describe, expect, it, vi } from "vitest"
import {
	catalogueFromModelIds,
	formatCredits,
} from "../../apps/api/src/domain/codebuddy-product-config.js"
import {
	isCodebuddyFreeCredits,
	isCodebuddyFreeModel,
	readCodebuddyVendorModels,
} from "../../apps/api/src/domain/codebuddy-vendor-catalogue.js"

// A minimal vendor-format fixture keeps these assertions independent of installed clients,
// user configuration and future vendor catalogue updates.
const productConfigPath = fileURLToPath(
	new URL("../fixtures/codebuddy-product.json", import.meta.url),
)
vi.stubEnv("ACC_PRODUCT_CONFIG_PATH", productConfigPath)
afterAll(() => vi.unstubAllEnvs())

/**
 * CodeBuddy's catalogue comes from CodeBuddy's own product config.
 *
 * These assertions exist because the gateway used to describe CodeBuddy's models from its
 * generic tables, and those tables describe the public DeepSeek/GLM APIs instead. Measured
 * against the shipped `product.json` on 2026-12-08 the drift was:
 *
 *   deepseek-v4.1-flash   our table $0.14/M in, out 384000, ctx 1M
 *                         vendor    x0.00 credits, out 128000, ctx 300000 default
 *
 * A free model advertised as billed, and a 300K-budget model advertised at its 1M ceiling.
 * Both are the kind of error a user acts on, so the vendor file is the source and these
 * tests pin that it stays the source.
 */
describe("CodeBuddy vendor catalogue", () => {
	const vendor = readCodebuddyVendorModels()

	it("reads the catalogue CodeBuddy ships", () => {
		expect(vendor).not.toBeNull()
		expect((vendor ?? []).length).toBeGreaterThan(0)
	})

	it("reports the effective context budget, not the ceiling", () => {
		// deepseek-v4.1-flash declares supportedLengths [300000, 1000000] with
		// defaultLength 300000. CodeBuddy's resolveEffectiveContextBudget prefers the
		// default, so the client runs at 300K — reporting 1M overstated it by 700K.
		const flash = (vendor ?? []).find((m) => m.id === "deepseek-v4.1-flash")
		expect(flash).toBeTruthy()
		expect(flash?.maxInputTokens).toBe(1000000)
		expect(flash?.effectiveContextWindow).toBe(300000)
	})

	it("keeps the vendor's own cost text", () => {
		// x0.00 is how CodeBuddy spells "this one costs nothing"; rewriting it as a resolved
		// $/1M rate would turn a free model into a billed one.
		const flash = (vendor ?? []).find((m) => m.id === "deepseek-v4.1-flash")
		expect(flash?.credits).toBe("x0.00 credits")
	})

	it("returns no catalogue when the selected config is missing", () => {
		vi.stubEnv("ACC_PRODUCT_CONFIG_PATH", `${productConfigPath}.missing`)
		try {
			expect(readCodebuddyVendorModels()).toBeNull()
		} finally {
			vi.stubEnv("ACC_PRODUCT_CONFIG_PATH", productConfigPath)
		}
	})
})

describe("catalogueFromModelIds with a vendor catalogue", () => {
	const byId = new Map((readCodebuddyVendorModels() ?? []).map((m) => [m.id, m]))
	// Deliberately wrong numbers: if the vendor entry stops winning, these leak into the
	// result and the assertions below fail with a message that says which source won.
	const wrongCaps = { contextWindow: 999, maxOutput: 888, vision: false, reasoning: false }
	const deps = {
		capabilities: () => wrongCaps,
		pricing: () => ({ input: 0.14, output: 0.28 }),
		vendor: (bare: string) => byId.get(bare),
	}

	it("prefers the vendor's window and cost over the generic tables", () => {
		const [entry] = catalogueFromModelIds(["cbai/deepseek-v4.1-flash"], deps)
		expect(entry.maxInputTokens).toBe(300000)
		expect(entry.maxOutputTokens).toBe(128000)
		expect(entry.credits).toBe("x0.00 credits")
	})

	it("strips the provider prefix before matching the vendor entry", () => {
		// The vendor keys on the bare id; `cbai/deepseek-v4.1-flash` must still match it.
		const [entry] = catalogueFromModelIds(["cbai/glm-5.2"], deps)
		expect(entry.credits).toBe("x0.79 credits")
		expect(entry.maxOutputTokens).toBe(48000)
	})

	it("falls back to the resolved rate when the vendor does not list the model", () => {
		const [entry] = catalogueFromModelIds(["cbai/not-in-vendor-file"], deps)
		expect(entry.maxInputTokens).toBe(999)
		expect(entry.credits).toBe("$0.14/M in · $0.28/M out")
	})
})

describe("free-model detection from the vendor catalogue", () => {
	it("treats x0.00 credits as free and a positive rate as paid", () => {
		expect(isCodebuddyFreeCredits("x0.00 credits")).toBe(true)
		expect(isCodebuddyFreeCredits("x0.79 credits")).toBe(false)
		expect(isCodebuddyFreeCredits("")).toBe(false)
		expect(isCodebuddyFreeCredits(null)).toBe(false)
	})

	it("finds a free model by bare id, prefixed id and case-insensitive spelling", () => {
		expect(isCodebuddyFreeModel("deepseek-v4.1-flash")).toBe(true)
		expect(isCodebuddyFreeModel("cbai/deepseek-v4.1-flash")).toBe(true)
		expect(isCodebuddyFreeModel("DEEPSEEK-V4.1-FLASH")).toBe(true)
	})

	it("does not call a paid, missing or empty model free", () => {
		expect(isCodebuddyFreeModel("glm-5.2")).toBe(false)
		expect(isCodebuddyFreeModel("not-in-catalogue")).toBe(false)
		expect(isCodebuddyFreeModel("")).toBe(false)
		expect(isCodebuddyFreeModel(null)).toBe(false)
	})

	it("answers false when no catalogue is readable", () => {
		vi.stubEnv("ACC_PRODUCT_CONFIG_PATH", `${productConfigPath}.missing`)
		try {
			expect(isCodebuddyFreeModel("deepseek-v4.1-flash")).toBe(false)
		} finally {
			vi.stubEnv("ACC_PRODUCT_CONFIG_PATH", productConfigPath)
		}
	})
})

describe("formatCredits", () => {
	it("prints the vendor's text verbatim", () => {
		expect(formatCredits(null, { vendorCredits: "x0.79 credits" })).toBe("x0.79 credits")
	})

	it("says FREE for a zero rate when no vendor text exists", () => {
		expect(formatCredits({ input: 0, output: 0 })).toBe("FREE")
	})

	it("does not claim a price when nothing resolved", () => {
		// Silence and "free" are different claims; an unknown must not read as either.
		expect(formatCredits(null)).toBe("unknown")
	})
})
