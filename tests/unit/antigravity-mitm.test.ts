import { describe, expect, it } from "vitest"
import { getProviderModels } from "../../apps/web/open-sse/config/providerModels.ts"
import { MODEL_NO_MAP } from "../../apps/web/src/mitm/config.ts"

/**
 * Antigravity's MITM model handling.
 *
 * These assertions used to read a hand-written `defaultModels` list in the tool constants.
 * That list was a copy of the provider registry that nothing regenerated, and it had drifted:
 * 8 models the registry listed were absent from it. The card now reads the registry directly,
 * so the tests do too — they must assert against the source the UI actually renders, or they
 * would pass while the card showed a different list.
 *
 * All assertions below are grounded in a live MITM dump capture of Antigravity's
 * streamGenerateContent requests (see AI_JOURNAL): the agent loop sends
 * `gemini-3.5-flash-low`, tab-autocomplete sends `tab_jump_flash_lite_preview` /
 * `tab_flash_lite_preview`.
 */
describe("Antigravity MITM model handling", () => {
	const registryIds = new Set(getProviderModels("ag").map((model) => model.id))

	it("lists the models the IDE can send", () => {
		// The models this test cares about must come from the registry, since that is what the
		// mapping rows render. A missing id here means the card cannot offer a mapping for it.
		for (const id of [
			"gemini-3.8-flash-medium",
			"gemini-3.1-pro-low",
			"claude-sonnet-4-6",
			"gpt-oss-120b-medium",
		]) {
			expect(registryIds.has(id)).toBe(true)
		}
	})

	// Tab-autocomplete is latency-critical inline completion - it must passthrough natively,
	// never get re-routed onto a chat-model mapping by the broad `flash` pattern.
	it.each(["tab_jump_flash_lite_preview", "tab_flash_lite_preview"])(
		"excludes tab-autocomplete model '%s' from re-routing",
		(id) => {
			expect((MODEL_NO_MAP.antigravity || []).some((re) => re.test(id))).toBe(true)
		},
	)

	it("does not exclude real agent models from re-routing", () => {
		for (const id of ["gemini-3.8-flash-medium", "gemini-3.8-flash-high", "claude-sonnet-4-6"]) {
			expect((MODEL_NO_MAP.antigravity || []).some((re) => re.test(id))).toBe(false)
		}
	})
})
