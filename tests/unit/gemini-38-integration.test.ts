import { readdirSync, readFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"
import { MODEL_PRICING } from "@9router/pricing"
import { afterEach, describe, expect, it, vi } from "vitest"
import {
	getModelUpstreamId,
	getProviderModels,
} from "../../apps/web/open-sse/config/providerModels.js"
import { AntigravityExecutor } from "../../apps/web/open-sse/executors/antigravity.js"
import gemini from "../../apps/web/open-sse/providers/registry/gemini.js"
import {
	applyThinking,
	stripThinkingSuffix,
} from "../../apps/web/open-sse/translator/concerns/thinkingUnified.js"
import * as mitmConfig from "../../apps/web/src/mitm/config.ts"

const here = dirname(fileURLToPath(import.meta.url))

afterEach(() => {
	vi.restoreAllMocks()
})

describe("Gemini 3.8 Antigravity tiers", () => {
	it.each(["high", "medium", "low"])(
		"maps the %s tier to the shared upstream model with matching thinking level",
		(tier) => {
			const publicModel = `gemini-3.8-flash-${tier}`
			const upstreamModel = getModelUpstreamId("ag", publicModel)
			const body = {
				model: stripThinkingSuffix(upstreamModel),
				request: {
					contents: [{ role: "user", parts: [{ text: "hello" }] }],
					generationConfig: {},
				},
			}

			applyThinking("antigravity", upstreamModel, body, "antigravity")
			const finalBody = new AntigravityExecutor().transformRequest(publicModel, body, true, {
				projectId: "project",
				connectionId: "connection",
			})

			expect(upstreamModel).toBe(`gemini-3.8-flash-${tier}(${tier})`)
			expect(finalBody.model).toBe(`gemini-3.8-flash-${tier}`)
			expect(finalBody.request.generationConfig.thinkingConfig).toEqual({
				thinkingLevel: tier,
				includeThoughts: true,
			})
		},
	)

	it.each([
		["high effort", { reasoning_effort: "high" }, "gemini-3.8-flash-high(high)"],
		["low effort", { reasoning_effort: "low" }, "gemini-3.8-flash-low(low)"],
		["medium effort", { reasoning_effort: "medium" }, "gemini-3.8-flash-medium(medium)"],
		["default medium when omitted", {}, "gemini-3.8-flash-medium(medium)"],
		["high via budget tokens", { thinking: { budget_tokens: 24576 } }, "gemini-3.8-flash-high(high)"],
		["low via budget tokens", { thinking: { budget_tokens: 2048 } }, "gemini-3.8-flash-low(low)"],
		[
			"medium via budget tokens",
			{ thinking: { budget_tokens: 8192 } },
			"gemini-3.8-flash-medium(medium)",
		],
		["output_config effort", { output_config: { effort: "high" } }, "gemini-3.8-flash-high(high)"],
	])(
		"resolves unadorned gemini-3.8-flash to %s based on client request",
		(_, body, expectedUpstream) => {
			const upstreamModel = getModelUpstreamId("ag", "gemini-3.8-flash", body)
			expect(upstreamModel).toBe(expectedUpstream)
		},
	)

	it("preserves explicit model suffix over body", () => {
		const upstreamModel = getModelUpstreamId("ag", "gemini-3.8-flash(low)", {
			reasoning_effort: "high",
		})
		expect(upstreamModel).toBe("gemini-3.8-flash-low(low)")
	})

	it("preserves direct tiered model IDs", () => {
		const upstreamModel = getModelUpstreamId("ag", "gemini-3.8-flash-high", {})
		expect(upstreamModel).toBe("gemini-3.8-flash-high(high)")
	})
})

describe("Gemini 3.8 MITM model extraction", () => {
	it.each(["high", "medium", "low"])(
		"extracts the %s thinking tier for gemini-3.8-flash-tiered",
		(tier) => {
			const body = Buffer.from(
				JSON.stringify({
					request: { generationConfig: { thinkingConfig: { thinkingLevel: tier } } },
				}),
			)

			expect(
				mitmConfig.extractModel(
					"/v1internal/models/gemini-3.8-flash-tiered:streamGenerateContent",
					body,
				),
			).toBe(`gemini-3.8-flash-${tier}`)
		},
	)

	it("defaults invalid or missing thinking levels to medium", () => {
		const body = Buffer.from(
			JSON.stringify({
				request: { generationConfig: { thinkingConfig: { thinkingLevel: "unknown" } } },
			}),
		)

		expect(
			mitmConfig.extractModel(
				"/v1internal/models/gemini-3.8-flash-tiered:streamGenerateContent",
				body,
			),
		).toBe("gemini-3.8-flash-medium")
	})
})

describe("Gemini 3.8 MITM tools and catalog", () => {
	it("includes gemini-3.8-flash tiers in the MITM model slots", () => {
		// The card renders the provider registry's list, so that is the list to assert on.
		const defaultModelIds = getProviderModels("ag").map((m) => m.id)
		expect(defaultModelIds).toContain("gemini-3.8-flash-high")
		expect(defaultModelIds).toContain("gemini-3.8-flash-medium")
		expect(defaultModelIds).toContain("gemini-3.8-flash-low")
	})

	it("exposes the direct Gemini 3.8 API models and pricing", () => {
		const ids = gemini.models.map((model) => model.id)
		expect(ids).toContain("gemini-3.8-flash")
		expect(MODEL_PRICING["gemini-3.8-flash"]).toMatchObject({ input: 1.5, output: 7.5 })
	})

	it("keeps the standalone CLI Antigravity catalog synchronized", () => {
		// The menu was split into providers/ modules; scan the whole set so the
		// catalog check survives the next move instead of pinning one path.
		const providersDir = join(here, "../../cli/src/cli/menus/providers")
		const source = [
			join(here, "../../cli/src/cli/menus/providers.ts"),
			...readdirSync(providersDir)
				.filter((f) => f.endsWith(".ts"))
				.map((f) => join(providersDir, f)),
		]
			.map((file) => readFileSync(file, "utf8"))
			.join("\n")
		const agCatalog = source.match(/\n\s*ag: \[([\s\S]*?)\n\s*\],/)?.[1] || ""

		expect(agCatalog).toContain("gemini-3.8-flash-high")
		expect(agCatalog).toContain("gemini-3.8-flash-medium")
		expect(agCatalog).toContain("gemini-3.8-flash-low")
	})
})
