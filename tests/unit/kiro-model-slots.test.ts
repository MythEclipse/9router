import { describe, expect, it } from "vitest"
import { PROVIDER_MODELS } from "../../apps/web/open-sse/config/providerModels.js"
import { MITM_TOOLS } from "../../apps/web/src/shared/constants/cliTools.js"

/**
 * Kiro's mappable model slots.
 *
 * The card renders the provider registry's list plus the entry's `sentinelModels`, so these
 * assertions read the same two sources. They used to read a hand-written `defaultModels`
 * list, which was a copy of the registry that had drifted: it was missing every
 * `claude-opus-5.x`, `glm-5`, `qwen3-coder-next` and `MiniMax-M2.5`.
 *
 * The sentinel ids matter most: `auto` is what Kiro's agent/"vibe" mode sends for the main
 * turn and `simple-task` what it sends for background sub-tasks (verified via MITM request
 * dump of generateAssistantResponse). Neither is a model, so neither exists in the registry —
 * but without a slot for them `getMappedModel` (src/mitm/server.ts) returns null and the
 * request is passed through to AWS instead of being routed to the chosen provider.
 */
describe("Kiro MITM model slots", () => {
	const kiro = MITM_TOOLS.kiro
	const registryModels = new Map((PROVIDER_MODELS.kr || []).map((model) => [model.id, model]))
	const sentinelModels = new Map((kiro.sentinelModels || []).map((model) => [model.id, model]))

	it("exposes the kiro mitm tool", () => {
		expect(kiro).toBeTruthy()
		expect(kiro.configType).toBe("mitm")
	})

	it("offers a mappable slot for the agent default model id 'auto'", () => {
		// The auto slot is required for vibe mode - without it the request goes to AWS.
		const auto = sentinelModels.get("auto")
		expect(auto).toBeTruthy()
		expect(auto.alias).toBe("auto")
	})

	it("offers a mappable slot for the background sub-task model id 'simple-task'", () => {
		const simpleTask = sentinelModels.get("simple-task")
		expect(simpleTask).toBeTruthy()
		expect(simpleTask.alias).toBe("simple-task")
	})

	it("offers a mappable slot for Claude Sonnet 5", () => {
		expect(registryModels.has("claude-sonnet-5")).toBe(true)
	})

	it("offers mappable slots for GPT-5.6 family models", () => {
		expect(registryModels.get("gpt-5.6-sol")).toMatchObject({
			contextLength: 272000,
			rateMultiplier: 2.4,
		})
		expect(registryModels.get("gpt-5.6-terra")).toMatchObject({
			contextLength: 272000,
			rateMultiplier: 1.2,
		})
		expect(registryModels.get("gpt-5.6-luna")).toMatchObject({
			contextLength: 272000,
			rateMultiplier: 0.6,
		})
	})

	it("does not duplicate a registry model as a sentinel", () => {
		// A sentinel exists only for ids the registry cannot supply. If one ever overlapped,
		// the card would render the same row twice.
		for (const id of sentinelModels.keys()) {
			expect(registryModels.has(id)).toBe(false)
		}
	})
})

describe("Kiro static provider models", () => {
	it("includes Claude Sonnet 5 without synthetic catalog variants", () => {
		const ids = (PROVIDER_MODELS.kr || []).map((model) => model.id)
		expect(ids).toEqual(expect.arrayContaining(["claude-sonnet-5"]))
	})

	it("includes GPT-5.6 family without synthetic catalog variants", () => {
		const models = new Map((PROVIDER_MODELS.kr || []).map((model) => [model.id, model]))
		const ids = [...models.keys()]
		expect(ids).toEqual(expect.arrayContaining(["gpt-5.6-sol", "gpt-5.6-terra", "gpt-5.6-luna"]))

		for (const [id, rateMultiplier] of [
			["gpt-5.6-sol", 2.4],
			["gpt-5.6-terra", 1.2],
			["gpt-5.6-luna", 0.6],
		]) {
			const model = models.get(id)
			const upstreamModelId = id.replace(/-(thinking-agentic|thinking|agentic)$/, "")
			expect(model).toMatchObject({
				contextLength: 272000,
				rateMultiplier,
				upstreamModelId,
			})
			expect(model.description).toContain("272k context window")
		}
	})
})
