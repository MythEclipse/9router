import { describe, expect, it } from "vitest"
import { CodexExecutor } from "../../apps/web/open-sse/executors/codex.js"

function streamFromText(text) {
	const encoder = new TextEncoder()
	return new ReadableStream({
		start(controller) {
			controller.enqueue(encoder.encode(text))
			controller.close()
		},
	})
}

describe("Codex fast tier and capacity handling", () => {
	it("maps Codex fast tier to priority and passes max through", () => {
		const executor = new CodexExecutor()
		const body = executor.transformRequest(
			"gpt-reserve",
			{
				model: "gpt-reserve",
				input: "hi",
				reasoning_effort: "max",
				service_tier: "fast",
			},
			true,
			{},
		)

		expect(body.service_tier).toBe("priority")
		// The live wire accepts "max" for every served model, so it is no longer
		// downgraded to xhigh.
		expect(body.reasoning.effort).toBe("max")
	})

	it("uses ChatGPT workspace header fallback", () => {
		const executor = new CodexExecutor()
		const headers = executor.buildHeaders({
			accessToken: "token",
			connectionId: "conn_1",
			providerSpecificData: { chatgptAccountId: "acct_1" },
		})

		expect(headers["ChatGPT-Account-ID"]).toBe("acct_1")
	})

	it("classifies 200-SSE model capacity as account fallback", async () => {
		const executor = new CodexExecutor()
		const response = new Response(
			streamFromText(
				[
					"event: error",
					'data: {"error":{"message":"Selected model is at capacity. Please try a different model."}}',
					"",
				].join("\n"),
			),
			{
				status: 200,
				headers: { "Content-Type": "text/event-stream" },
			},
		)

		const peek = await executor._peekSseTransientError(response)
		expect(peek.accountFallback).toBe(true)
		expect(peek.message).toBe("Selected model is at capacity. Please try a different model.")
	})

	it("reassembles normal SSE after peeking", async () => {
		const executor = new CodexExecutor()
		const text = [
			"event: response.output_text.delta",
			'data: {"type":"response.output_text.delta","delta":"OK"}',
			"",
		].join("\n")
		const response = new Response(streamFromText(text), {
			status: 200,
			headers: { "Content-Type": "text/event-stream" },
		})

		const peek = await executor._peekSseTransientError(response)
		expect(peek.matched).toBeNull()
		await expect(new Response(peek.replacementBody).text()).resolves.toBe(text)
	})
})

describe("Codex reasoning normalization", () => {
	// "ultra" is a client-side level only: the backend 400s on the literal
	// string, so it is always translated. "minimal" is likewise a hard 400 and
	// collapses to the floor.
	it.each([
		["gpt-6-luna", "max", "max"],
		["gpt-6-luna", "ultra", "max"],
		["gpt-6-luna", "minimal", "low"],
		["gpt-5.6-terra", "max", "max"],
		["gpt-5.6-terra", "ultra", "max"],
		["gpt-5.6-terra", "minimal", "low"],
		["gpt-5.6-luna", "max", "max"],
		["gpt-5.6-luna", "ultra", "max"],
		["gpt-reserve", "ultra", "max"],
	])("normalizes %s effort %s to %s", (model, effort, expected) => {
		const body = new CodexExecutor().transformRequest(
			model,
			{
				model,
				input: "hi",
				reasoning: { effort },
			},
			true,
			{},
		)

		expect(body.reasoning.effort).toBe(expected)
	})

	it("resolves review models before applying the reasoning matrix", () => {
		const body = new CodexExecutor().transformRequest(
			"gpt-5.6-terra-review",
			{
				model: "gpt-5.6-terra-review",
				input: "hi",
				reasoning_effort: "ultra",
			},
			true,
			{},
		)

		expect(body.model).toBe("gpt-5.6-terra")
		expect(body.reasoning.effort).toBe("max")
	})
})
