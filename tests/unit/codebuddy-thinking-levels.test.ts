import { fileURLToPath } from "node:url"
import { afterAll, describe, expect, it, vi } from "vitest"
import {
	clampCodebuddyEffort,
	readCodebuddyThinkingDeclarations,
} from "../../apps/api/src/domain/codebuddy-thinking.js"
import { resolveThinkingLevels } from "../../apps/web/src/lib/thinkingLevelsHost.js"

// Pin the vendor-format fields exercised below without requiring a client installation or
// reading the developer's own product config. Set this before describe() reads the file.
const productConfigPath = fileURLToPath(
	new URL("../fixtures/codebuddy-product.json", import.meta.url),
)
vi.stubEnv("ACC_PRODUCT_CONFIG_PATH", productConfigPath)
afterAll(() => vi.unstubAllEnvs())

/**
 * CodeBuddy's thinking contract comes from CodeBuddy's own product config.
 *
 * The effort sets used to be hand-written in providers/thinkingLevels.ts, and they had drifted
 * from the vendor file on 11 of 16 models (measured 2026-12-08). The drift was not cosmetic:
 * the picker offered levels CodeBuddy clamps away and hid ones it serves, so a request for
 * "max" ran at "high" without telling anyone.
 */
describe("CodeBuddy thinking declarations", () => {
	const declarations = readCodebuddyThinkingDeclarations()

	it("reads the vendor's per-model effort sets", () => {
		expect(declarations).not.toBeNull()
		expect(declarations?.size).toBeGreaterThan(0)
	})

	it("carries the vendor's supportedEfforts and canDisableThinking", () => {
		const glm52 = declarations?.get("glm-5.2")
		expect(glm52?.supportedEfforts).toEqual(["high", "xhigh"])
		expect(glm52?.canDisableThinking).toBe(true)

		// hy4-preview declares exactly one effort; offering more would be a fiction.
		const hy4 = declarations?.get("hy4-preview")
		expect(hy4?.supportedEfforts).toEqual(["high"])
		expect(hy4?.canDisableThinking).toBe(false)
	})

	it("records a pinned effort separately from a declared set", () => {
		// `{ effort: "high" }` is not a one-element set: the model runs at that effort whatever
		// is asked, so it must not render as a picker with one unchangeable choice.
		const flash = declarations?.get("deepseek-v4.1-flash")
		expect(flash?.fixedEffort).toBe("high")
		expect(flash?.supportedEfforts).toEqual([])
	})

	it("returns no declarations when the selected config is missing", () => {
		vi.stubEnv("ACC_PRODUCT_CONFIG_PATH", `${productConfigPath}.missing`)
		try {
			expect(readCodebuddyThinkingDeclarations()).toBeNull()
		} finally {
			vi.stubEnv("ACC_PRODUCT_CONFIG_PATH", productConfigPath)
		}
	})
})

describe("resolveThinkingLevels for CodeBuddy", () => {
	it("offers exactly the vendor's set, plus none only when it can be disabled", () => {
		expect(resolveThinkingLevels("cbai", "glm-5.2")).toEqual(["none", "high", "xhigh"])
		// gpt-5.5 cannot be switched off, so "none" must not be offered.
		expect(resolveThinkingLevels("cbai", "gpt-5.5")).toEqual(["low", "medium", "high", "xhigh"])
	})

	it("hides the picker for a model that pins one effort", () => {
		// The old table offered five levels here; the vendor pins one, so there is nothing to
		// choose and showing a picker would be a lie.
		expect(resolveThinkingLevels("cbai", "kimi-k2.6")).toBeNull()
	})

	it("resolves the same set through the registry alias and the provider id", () => {
		expect(resolveThinkingLevels("cbai", "hy3")).toEqual(
			resolveThinkingLevels("codebuddy-intl", "hy3"),
		)
	})

	it("still uses the tables for a CodeBuddy model the vendor file does not list", () => {
		// glm-5.1 has no entry in the vendor file; falling back to the table is the only source
		// left, and is what happened before this existed.
		const levels = resolveThinkingLevels("cbai", "glm-5.1")
		expect(Array.isArray(levels)).toBe(true)
		expect(levels?.length).toBeGreaterThan(0)
	})
})

describe("clampCodebuddyEffort", () => {
	const declarations = readCodebuddyThinkingDeclarations()
	const clamp = (model: string, effort: string) =>
		clampCodebuddyEffort(effort, declarations?.get(model) ?? null)

	it("keeps an effort the model supports", () => {
		expect(clamp("glm-5.2", "high")).toBe("high")
		expect(clamp("glm-5.2", "xhigh")).toBe("xhigh")
	})

	it("steps down to the nearest lower supported effort", () => {
		// glm-5.2 supports high and xhigh only. "max" is above xhigh, so it lands on xhigh —
		// not on high, which would throw away a rung the model does serve.
		expect(clamp("glm-5.2", "max")).toBe("xhigh")
		// "medium" sits between low and high, and only high is supported at or above it.
		expect(clamp("glm-5.2", "medium")).toBe("high")
	})

	it("clamps a level below the model's floor up to its only supported effort", () => {
		// hy4-preview supports high alone; "low" cannot be honoured, and nothing lower exists.
		expect(clamp("hy4-preview", "low")).toBe("high")
		expect(clamp("hy4-preview", "max")).toBe("high")
	})

	it("collapses max and xhigh to high when the model declares no set", () => {
		// The client's own fallback for an undeclared model: only low..high are real.
		expect(clampCodebuddyEffort("max", null)).toBe("high")
		expect(clampCodebuddyEffort("xhigh", null)).toBe("high")
		expect(clampCodebuddyEffort("medium", null)).toBe("medium")
	})
})
