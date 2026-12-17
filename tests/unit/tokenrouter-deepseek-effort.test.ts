import { describe, expect, it } from "vitest"
import { getThinkingLevels } from "../../apps/web/open-sse/providers/thinkingLevels.js"
import { applyThinking } from "../../apps/web/open-sse/translator/concerns/thinkingUnified.js"
import { FORMATS } from "../../apps/web/open-sse/translator/formats.js"
import "../translator/registerAll.js"
import { translateRequest } from "../../apps/web/open-sse/translator/index.js"

const MODEL = "deepseek/deepseek-v4.1-flash-1214-free"
const PROVIDER = "tokenrouter"
const LEVELS = ["none", "low", "high", "max"]

const effortOnWire = (level: string, { model = MODEL, provider = PROVIDER } = {}) => {
	const body = { model, messages: [], reasoning_effort: level }
	applyThinking(FORMATS.OPENAI, model, body, provider)
	return body.reasoning_effort
}

describe("tokenrouter/deepseek-v4.1-flash reasoning levels", () => {
	it("advertises exactly none|low|high|max for tokenrouter and tr", () => {
		expect(getThinkingLevels("tokenrouter", MODEL)).toEqual(LEVELS)
		expect(getThinkingLevels("tr", MODEL)).toEqual(LEVELS)
	})

	it("forwards none|low|high|max verbatim and omits auto", () => {
		for (const level of LEVELS) expect(effortOnWire(level)).toBe(level)
		expect(effortOnWire("auto")).toBeUndefined()
	})

	it("clamps unsupported levels (minimal, medium, xhigh, ultra) to valid enum values", () => {
		expect(effortOnWire("minimal")).toBe("low")
		expect(effortOnWire("medium")).toBe("high")
		expect(effortOnWire("xhigh")).toBe("max")
		expect(effortOnWire("ultra")).toBe("max")
	})

	it("clamps numeric budget (8192 -> medium) to high", () => {
		const body: Record<string, unknown> = {
			model: MODEL,
			messages: [],
			thinking: { type: "enabled", budget_tokens: 8192 },
		}
		applyThinking(FORMATS.OPENAI, MODEL, body, PROVIDER)
		expect(body.reasoning_effort).toBe("high")
	})

	it("preserves standard tokenrouter behavior for non-deepseek models", () => {
		const claudeModel = "anthropic/claude-opus-4.8"
		expect(effortOnWire("none", { model: claudeModel })).toBeUndefined()
		expect(effortOnWire("auto", { model: claudeModel })).toBeUndefined()
		for (const level of ["low", "medium", "high", "xhigh", "max"]) {
			expect(effortOnWire(level, { model: claudeModel })).toBe(level)
		}
		expect(effortOnWire("minimal", { model: claudeModel })).toBe("low")
		expect(effortOnWire("ultra", { model: claudeModel })).toBe("max")
	})

	it("translates OpenAI requests end-to-end with only valid efforts", () => {
		for (const input of ["none", "minimal", "low", "medium", "high", "xhigh", "max", "auto"]) {
			const translated = translateRequest(
				FORMATS.OPENAI,
				FORMATS.OPENAI,
				MODEL,
				{
					model: MODEL,
					messages: [{ role: "user", content: "ok" }],
					reasoning_effort: input,
				},
				true,
				{},
				PROVIDER,
			)
			if (input === "auto") {
				expect(translated.reasoning_effort).toBeUndefined()
			} else {
				expect(LEVELS).toContain(translated.reasoning_effort)
			}
		}
	})
})
