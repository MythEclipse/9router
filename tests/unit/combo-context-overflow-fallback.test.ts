// Regression: a combo reported a member's context-window rejection as the
// client's own fault.
//
// Production shape (deepai-code, 2026-12-02/03): member 1 (nvidia) had every
// account locked and answered 503, member 2 (deepai-code) rejected the prompt
// with "Prompt is ~56984 tokens, but DeepAI Code only answers up to 50000".
// Both failures were real, but the combo returned member 2's 400 — so Claude
// Code printed `API Error: 400 [400]: Prompt is ~56984 tokens...` and exited,
// telling the user to compact a conversation that the healthy members would
// have accepted, and hiding a fault that was retryable.
//
// The rule: a window rejection describes the MEMBER, not the request. It must
// not become the combo's verdict while another member failed for capacity or
// credential reasons. A genuine request defect (bad parameter, validation
// failure) still wins, because that one really is the caller's to fix.
import { describe, expect, it, vi } from "vitest"
import { isContextOverflowError } from "../../apps/web/open-sse/config/errorConfig.js"
import { handleComboChat } from "../../apps/web/open-sse/services/combo.js"

const silentLog = { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} }

function jsonResponse(body, status = 200) {
	return new Response(JSON.stringify(body), {
		status,
		headers: { "content-type": "application/json" },
	})
}

const OVERFLOW_MESSAGE =
	"Prompt is ~56984 tokens, but DeepAI Code only answers up to 50000 " +
	"(the provider advertises more and then silently drops the oldest turns). " +
	"Compact the conversation or start a new one."

function windowRejection(message = OVERFLOW_MESSAGE) {
	return jsonResponse({ error: { message, type: "invalid_request_error" } }, 400)
}

function capacityFailure() {
	return jsonResponse({ error: { message: "Too Many Requests", status: 429 } }, 429)
}

describe("isContextOverflowError", () => {
	it("recognises the window wording real providers use", () => {
		for (const text of [
			OVERFLOW_MESSAGE,
			"context_length_exceeded",
			"This model's maximum context length is 1048576 tokens. However, you requested 1186139 tokens",
			"prompt is too long: 1676806 tokens > 1000000 maximum",
			"input token count (2048576) exceeds the maximum number of tokens",
			"the request exceeds the context window of this model",
		]) {
			expect(isContextOverflowError(text), text).toBe(true)
		}
	})

	it("does not mistake an output-length complaint for a window problem", () => {
		// `max_tokens` is the caller's parameter. Reporting it as a window problem
		// would send the client off to compact a conversation that fits fine.
		for (const text of [
			"`max_tokens` exceeds the model's maximum output capacity of 8192",
			"Request validation failed",
			"Unsupported parameter: response_format",
			"insufficient credit balance",
		]) {
			expect(isContextOverflowError(text), text).toBe(false)
		}
	})

	it("is safe on non-string input", () => {
		expect(isContextOverflowError(null)).toBe(false)
		expect(isContextOverflowError(undefined)).toBe(false)
		expect(isContextOverflowError({ error: { message: "context_length_exceeded" } })).toBe(true)
	})
})

describe("combo fallback — a member's window rejection is not the combo's verdict", () => {
	it("reports the capacity failure when the only other failure was a window rejection", async () => {
		const handleSingleModel = vi.fn(async (_body, modelStr) =>
			modelStr === "nvidia/nemotron" ? capacityFailure() : windowRejection(),
		)

		const result = await handleComboChat({
			body: { messages: [{ role: "user", content: "hi" }] },
			models: ["nvidia/nemotron", "deepai-code/gpt-6-luna"],
			handleSingleModel,
			log: silentLog,
			comboStrategy: "fallback",
		})

		// Both members were tried — the combo did fall back.
		expect(handleSingleModel.mock.calls.map(([, m]) => m)).toEqual([
			"nvidia/nemotron",
			"deepai-code/gpt-6-luna",
		])
		// The 429 keeps its own status: it is accurate and retryable. What changes
		// is that the caller no longer sees the other member's window rejection.
		expect(result.status).toBe(429)
		const body = await result.json()
		expect(body.error.message).toContain("Too Many Requests")
		expect(body.error.message).toContain("context window")
	})

	it("keeps a 5xx capacity failure's own status", async () => {
		const handleSingleModel = vi.fn(async (_body, modelStr) =>
			modelStr === "nvidia/nemotron"
				? jsonResponse({ error: { message: "service unavailable" } }, 503)
				: windowRejection(),
		)

		const result = await handleComboChat({
			body: { messages: [{ role: "user", content: "hi" }] },
			models: ["nvidia/nemotron", "deepai-code/gpt-6-luna"],
			handleSingleModel,
			log: silentLog,
			comboStrategy: "fallback",
		})

		expect(result.status).toBe(503)
		const body = await result.json()
		expect(body.error.message).toContain("service unavailable")
	})

	it("still returns the window rejection when that was the only failure", async () => {
		// One member, and it cannot fit the prompt. That IS the actionable answer:
		// compacting is the fix, and no other member exists to try.
		const handleSingleModel = vi.fn(async () => windowRejection())

		const result = await handleComboChat({
			body: { messages: [{ role: "user", content: "hi" }] },
			models: ["deepai-code/gpt-6-luna"],
			handleSingleModel,
			log: silentLog,
			comboStrategy: "fallback",
		})

		expect(result.status).toBe(400)
		const body = await result.json()
		expect(body.error.message).toBe(OVERFLOW_MESSAGE)
	})

	it("prefers a real request defect over the capacity failure", async () => {
		// A bad parameter is the caller's to fix on any member, so it stays the
		// answer even though another member also failed for capacity reasons.
		const handleSingleModel = vi.fn(async (_body, modelStr) =>
			modelStr === "provider-a/model-a"
				? jsonResponse({ error: { message: "Unsupported parameter: response_format" } }, 400)
				: modelStr === "provider-b/model-b"
					? windowRejection()
					: capacityFailure(),
		)

		const result = await handleComboChat({
			body: { messages: [{ role: "user", content: "hi" }] },
			models: ["provider-a/model-a", "provider-b/model-b", "provider-c/model-c"],
			handleSingleModel,
			log: silentLog,
			comboStrategy: "fallback",
		})

		expect(handleSingleModel).toHaveBeenCalledTimes(3)
		expect(result.status).toBe(400)
		const body = await result.json()
		expect(body.error.message).toBe("Unsupported parameter: response_format")
	})
})
