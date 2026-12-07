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

describe("Gemini 3.7 Antigravity tiers", () => {
	it.each(["high", "medium", "low"])(
		"maps the %s tier to the shared upstream model with matching thinking level",
		(tier) => {
			const publicModel = `gemini-3.7-flash-${tier}`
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

			expect(upstreamModel).toBe(`gemini-3.7-flash-tiered(${tier})`)
			expect(finalBody.model).toBe("gemini-3.7-flash-tiered")
			expect(finalBody.request.generationConfig.thinkingConfig).toEqual({
				thinkingLevel: tier,
				includeThoughts: true,
			})
		},
	)
})

describe("Gemini 3.7 MITM model extraction", () => {
	it.each(["high", "medium", "low"])(
		"extracts the %s thinking tier for gemini-3.7-flash-tiered",
		(tier) => {
			const body = Buffer.from(
				JSON.stringify({
					request: { generationConfig: { thinkingConfig: { thinkingLevel: tier } } },
				}),
			)

			expect(
				mitmConfig.extractModel(
					"/v1internal/models/gemini-3.7-flash-tiered:streamGenerateContent",
					body,
				),
			).toBe(`gemini-3.7-flash-${tier}`)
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
				"/v1internal/models/gemini-3.7-flash-tiered:streamGenerateContent",
				body,
			),
		).toBe("gemini-3.7-flash-medium")
	})
})

describe("Gemini 3.7 MITM tools and catalog", () => {
	it("includes gemini-3.7-flash tiers in the MITM model slots", () => {
		// The card renders the provider registry's list, so that is the list to assert on.
		const defaultModelIds = getProviderModels("ag").map((m) => m.id)
		expect(defaultModelIds).toContain("gemini-3.7-flash-high")
		expect(defaultModelIds).toContain("gemini-3.7-flash-medium")
		expect(defaultModelIds).toContain("gemini-3.7-flash-low")
	})

	it("exposes the direct Gemini 3.7 API models and pricing", () => {
		const ids = gemini.models.map((model) => model.id)
		expect(ids).toContain("gemini-3.7-flash")
		expect(MODEL_PRICING["gemini-3.7-flash"]).toMatchObject({ input: 1.5, output: 7.5 })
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

		expect(agCatalog).toContain("gemini-3.7-flash-high")
		expect(agCatalog).toContain("gemini-3.7-flash-medium")
		expect(agCatalog).toContain("gemini-3.7-flash-low")
	})
})
