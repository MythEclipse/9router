import { fileURLToPath } from "node:url"
import { afterAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import {
	DEFAULT_CAPABILITIES,
	getCapabilitiesForModel,
	setCatalogSource,
	setCodebuddyVendorSource,
} from "../../apps/web/open-sse/providers/capabilities.js"
import {
	getCodebuddyVendorLimits,
	installCodebuddyVendorSource,
} from "../../apps/web/open-sse/providers/codebuddyVendorOverride.js"

// The vendor-format fixture keeps these assertions independent of an installed client and of
// future vendor catalogue updates. Set before anything reads the file.
const productConfigPath = fileURLToPath(
	new URL("../fixtures/codebuddy-product.json", import.meta.url),
)
vi.stubEnv("ACC_PRODUCT_CONFIG_PATH", productConfigPath)
afterAll(() => vi.unstubAllEnvs())

/**
 * CodeBuddy's windows come from CodeBuddy's own catalogue.
 *
 * The static `PROVIDER_CAPABILITIES` blocks deliberately carry no `contextWindow`/`maxOutput`
 * (their copies had drifted from the vendor's numbers), and `getCapabilitiesForModel` returns
 * from that override before `refine()` ever runs — so without a vendor overlay every CodeBuddy
 * row resolved to `DEFAULT_CAPABILITIES.contextWindow` (200000). Measured on
 * `cbai/deepseek-v4.1-flash`: the dashboard read 200000 where the vendor file declares a
 * 300000 effective budget, and `maxOutput` read 64000 against the vendor's 128000.
 *
 * These tests pin that the vendor file is consulted, that it wins over the tables, and that it
 * changes nothing for a provider that publishes no catalogue.
 */
describe("CodeBuddy vendor limits in capability resolution", () => {
	beforeEach(async () => {
		// Each test starts from the empty-catalog state of a fresh process.
		setCatalogSource(null)
		setCodebuddyVendorSource(null)
		await installCodebuddyVendorSource()
	})

	afterEach(() => {
		// Both slots live on `globalThis` and outlive this file: a source left installed here
		// rewrites every later file's resolution, which reads as a flake in a full run.
		setCodebuddyVendorSource(null)
		setCatalogSource(null)
	})

	it("reports the vendor's effective window, not the default floor", () => {
		// deepseek-v4.1-flash declares supportedLengths [300000, 1000000] with
		// defaultLength 300000, and maxOutputTokens 128000.
		const caps = getCapabilitiesForModel("cbai", "deepseek-v4.1-flash")
		expect(caps.contextWindow).toBe(300000)
		expect(caps.maxOutput).toBe(128000)
	})

	it("applies to both spellings of both hosts", () => {
		// A request may address a provider by its registry id or its short alias, and the
		// vendor entry keys on the bare model id, so all four must resolve the same way.
		for (const provider of ["cbai", "codebuddy-intl", "cbcn", "codebuddy-cn"]) {
			const caps = getCapabilitiesForModel(provider, "deepseek-v4.1-flash")
			expect(caps.contextWindow, provider).toBe(300000)
			expect(caps.maxOutput, provider).toBe(128000)
		}
	})

	it("does not zero a window when the vendor entry declares none", () => {
		// The fixture's glm-5.2 declares maxOutputTokens but no maxInputTokens and no
		// contextWindow, so it has no effective window. A 0 there must leave the table's
		// number in place rather than publishing an empty window, and the declared output
		// limit still applies — the two fields are independent.
		const glm52 = getCapabilitiesForModel("cbai", "glm-5.2")
		expect(glm52.contextWindow).toBe(DEFAULT_CAPABILITIES.contextWindow)
		expect(glm52.maxOutput).toBe(48000)

		// hy4-preview declares reasoning only: both limits keep their resolved values.
		const hy4 = getCapabilitiesForModel("cbai", "hy4-preview")
		expect(hy4.contextWindow).toBe(DEFAULT_CAPABILITIES.contextWindow)
		expect(hy4.maxOutput).toBe(DEFAULT_CAPABILITIES.maxOutput)
	})

	it("leaves the shape flags from the override table alone", () => {
		// The overlay only touches limits. Dropping `thinkingFormat` would fall through to the
		// generic `*deepseek-v4*` pattern and send the wrong thinking body.
		const caps = getCapabilitiesForModel("cbai", "deepseek-v4.1-flash")
		expect(caps.thinkingFormat).toBe("openai")
		expect(caps.vision).toBe(true)
		expect(caps.reasoning).toBe(true)
	})

	it("declares nothing for a provider that publishes no catalogue", () => {
		// The reader must not claim a window for a model it knows nothing about; every other
		// provider's screen depends on being left exactly as the tables resolved it.
		expect(getCodebuddyVendorLimits("openai", "gpt-5")).toBeNull()
		expect(getCodebuddyVendorLimits("cbai", "not-in-vendor-file")).toBeNull()
		expect(getCodebuddyVendorLimits(null, "deepseek-v4.1-flash")).toBeNull()
	})

	it("leaves other providers' resolution untouched", () => {
		// Pin a real number for a provider the overlay has no opinion about, so a future change
		// that applies the vendor file too broadly fails here rather than in the dashboard.
		expect(getCapabilitiesForModel("anthropic", "claude-sonnet-5-5").contextWindow).toBe(1000000)
		expect(getCapabilitiesForModel("openai", "gpt-5").maxOutput).toBe(128000)
	})

	it("falls back to the tables when no catalogue is installed", () => {
		// A machine without CodeBuddy installed is the normal case for every other provider's
		// screen, so the absence must not break resolution — it keeps the previous numbers.
		setCodebuddyVendorSource(null)
		const caps = getCapabilitiesForModel("cbai", "deepseek-v4.1-flash")
		expect(caps.contextWindow).toBe(DEFAULT_CAPABILITIES.contextWindow)
		expect(caps.thinkingFormat).toBe("openai")
	})

	it("reports nothing when the selected catalogue is missing", () => {
		vi.stubEnv("ACC_PRODUCT_CONFIG_PATH", `${productConfigPath}.missing`)
		try {
			// Re-install so the reader rebuilds its cache against the missing path.
			setCodebuddyVendorSource(null)
			expect(getCodebuddyVendorLimits("cbai", "deepseek-v4.1-flash")).toBeNull()
		} finally {
			vi.stubEnv("ACC_PRODUCT_CONFIG_PATH", productConfigPath)
		}
	})
})
