import { describe, expect, it } from "vitest"
import { getThinkingLevels } from "../../apps/web/open-sse/providers/thinkingLevels.js"

// The ChatGPT backend serves one wire enum for every live model: low..max.
// "minimal" is a hard 400 and "none" is accepted but absent from both the
// catalogue and the CLI picker, so neither is advertised. gpt-5.6-terra
// additionally offers "ultra", which the CLI turns into `effort: "max"`.
const LIVE = ["low", "medium", "high", "xhigh", "max"]
const LIVE_ULTRA = [...LIVE, "ultra"]

describe("getThinkingLevels", () => {
	it.each([
		["gpt-6-luna", LIVE],
		["gpt-5.6-terra", LIVE_ULTRA],
		["gpt-5.6-luna", LIVE],
		["gpt-reserve", LIVE],
		["codex-auto-review", LIVE],
		["gpt-5.6-terra-review", LIVE_ULTRA],
		["gpt-5.6-luna-review", LIVE],
	])("returns the live Codex levels for %s", (model, expected) => {
		expect(getThinkingLevels("codex", model)).toEqual(expected)
	})

	it("never advertises minimal, which the wire rejects with 400", () => {
		for (const model of ["gpt-6-luna", "gpt-5.6-terra", "gpt-5.6-luna", "gpt-reserve"]) {
			expect(getThinkingLevels("codex", model)).not.toContain("minimal")
		}
	})

	it("does not expose Codex-only GPT-5.6 overrides on Kiro", () => {
		expect(getThinkingLevels("kiro", "gpt-5.6-sol")).toEqual([
			"none",
			"minimal",
			"low",
			"medium",
			"high",
			"xhigh",
		])
	})

	it("does not add max for other codex models", () => {
		const levels = getThinkingLevels("codex", "gpt-5.3-codex")
		expect(levels).toEqual(["low", "medium", "high", "xhigh"])
	})
})
