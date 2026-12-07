// OpenAI-format clients asking for reasoning get Claude's thinking text back.
//
// Claude only returns thinking text when the request sets thinking.display to
// "summarized" - otherwise the redact-thinking beta is sent and every thinking
// block comes back signature-only. That field has no OpenAI equivalent, so an
// OpenAI-format client (opencode, DeepSeek Harness, Cherry Studio, ...) could never
// see its reasoning: reasoning_content stayed empty however high the effort was.
//
// The client's intent is read from the pre-translation body:
// - Chat Completions: setting reasoning_effort is the request for reasoning.
// - Responses API: reasoning.summary is OpenAI's explicit ask for summaries.
// Claude-format clients are untouched - they set display themselves.
import { describe, expect, it } from "vitest"
import "./registerAll.js"
import { selectAnthropicBeta } from "../../apps/web/open-sse/providers/shared.js"
import { FORMATS } from "../../apps/web/open-sse/translator/formats.js"
import { translateRequest } from "../../apps/web/open-sse/translator/index.js"

// Verbatim list the installed claude-cli 2.1.337 sends on POST /v1/messages
// (captured 2026-12-07). It is model-independent - `--model opus` sends the same
// eight flags - so there is no per-model branch to assert any more.
const CAPTURED_BETA =
	"claude-code-20250219,interleaved-thinking-2025-05-14,context-management-2025-06-27,per-turn-control-2026-07-01,mid-conversation-tool-changes-2026-07-01,thinking-token-count-2026-05-13,advanced-tool-use-2025-11-20,effort-2025-11-24"
const MODEL = "claude-opus-5"

function toClaude(sourceFormat, body) {
	return translateRequest(sourceFormat, FORMATS.CLAUDE, MODEL, body, true, null, "claude")
}

const chat = (extra = {}) => ({
	model: MODEL,
	messages: [{ role: "user", content: "Is 391 prime?" }],
	...extra,
})
const responses = (extra = {}) => ({
	model: MODEL,
	input: [{ role: "user", content: "Is 391 prime?" }],
	...extra,
})

describe("Chat Completions clients", () => {
	it("reasoning_effort asks Claude for summarized thinking", () => {
		const out = toClaude(FORMATS.OPENAI, chat({ reasoning_effort: "high" }))
		expect(out.thinking.display).toBe("summarized")
		expect(selectAnthropicBeta()).toBe(CAPTURED_BETA)
	})

	it("reasoning_effort none leaves thinking off", () => {
		const out = toClaude(FORMATS.OPENAI, chat({ reasoning_effort: "none" }))
		expect(out.thinking?.display).toBeUndefined()
	})

	it("no reasoning_effort changes nothing", () => {
		const out = toClaude(FORMATS.OPENAI, chat())
		expect(out.thinking?.display).toBeUndefined()
	})
})

describe("Responses API clients", () => {
	it("reasoning.summary asks Claude for summarized thinking", () => {
		const out = toClaude(
			FORMATS.OPENAI_RESPONSES,
			responses({ reasoning: { effort: "high", summary: "auto" } }),
		)
		expect(out.thinking.display).toBe("summarized")
	})

	it("effort without summary leaves display unset, as OpenAI would", () => {
		const out = toClaude(FORMATS.OPENAI_RESPONSES, responses({ reasoning: { effort: "high" } }))
		expect(out.thinking?.display).toBeUndefined()
	})
})

describe("Claude-format clients are untouched", () => {
	it("thinking without display stays unset", () => {
		const out = toClaude(FORMATS.CLAUDE, {
			model: MODEL,
			max_tokens: 4096,
			thinking: { type: "enabled", budget_tokens: 2048 },
			messages: [{ role: "user", content: "Is 391 prime?" }],
		})
		expect(out.thinking?.display).toBeUndefined()
	})

	it("an explicit display is kept as sent", () => {
		const out = toClaude(FORMATS.CLAUDE, {
			model: MODEL,
			max_tokens: 4096,
			thinking: { type: "enabled", budget_tokens: 2048, display: "omitted" },
			messages: [{ role: "user", content: "Is 391 prime?" }],
		})
		expect(out.thinking.display).toBe("omitted")
	})
})
