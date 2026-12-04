import { describe, expect, it } from "vitest"
import { translateNonStreamingResponse } from "../../apps/web/open-sse/handlers/chatCore/nonStreamingTranslate.ts"
import { initState, translateResponse } from "../../apps/web/open-sse/translator/index.ts"
import { antigravityToOpenAIRequest } from "../../apps/web/open-sse/translator/request/antigravity-to-openai.ts"
import { claudeToOpenAIRequest } from "../../apps/web/open-sse/translator/request/claude-to-openai.ts"
import { geminiToOpenAIRequest } from "../../apps/web/open-sse/translator/request/gemini-to-openai.ts"
import { openaiToClaudeRequest } from "../../apps/web/open-sse/translator/request/openai-to-claude.ts"
import { openaiToGeminiRequest } from "../../apps/web/open-sse/translator/request/openai-to-gemini.ts"

const usage = {
	prompt_tokens: 100,
	completion_tokens: 20,
	total_tokens: 120,
	prompt_tokens_details: { cached_tokens: 30 },
	completion_tokens_details: { reasoning_tokens: 5 },
}
const completion = {
	id: "chatcmpl-audit",
	model: "test-model",
	choices: [
		{
			index: 0,
			message: {
				role: "assistant",
				content: "answer",
				reasoning_content: "reason",
				tool_calls: [
					{ id: "call_read", type: "function", function: { name: "read", arguments: '{"path":"a"}' } },
				],
			},
			finish_reason: "tool_calls",
		},
	],
	usage,
}

describe("conversion audit: requests", () => {
	it.each([geminiToOpenAIRequest, antigravityToOpenAIRequest])(
		"pairs repeated id-less calls without collisions (%#)",
		(convert) => {
			const out = convert(
				"test",
				{
					contents: [
						{
							role: "model",
							parts: [
								{ functionCall: { name: "read", args: { path: "a" } } },
								{ functionCall: { name: "read", args: { path: "b" } } },
							],
						},
						{
							role: "user",
							parts: [
								{ functionResponse: { name: "read", response: { result: false } } },
								{ functionResponse: { name: "read", response: { result: 0 } } },
							],
						},
					],
				},
				false,
			)
			const calls = out.messages[0].tool_calls
			expect(new Set(calls.map((c) => c.id)).size).toBe(2)
			expect(out.messages.slice(1).map((m) => m.tool_call_id)).toEqual(calls.map((c) => c.id))
			expect(out.messages.slice(1).map((m) => m.content)).toEqual(["false", "0"])
		},
	)
	it.each([false, 0, "", null])("preserves a falsy Gemini tool result: %j", (result) => {
		expect(
			geminiToOpenAIRequest(
				"test",
				{
					contents: [
						{ role: "user", parts: [{ functionResponse: { name: "read", response: { result } } }] },
					],
				},
				false,
			).messages[0].content,
		).toBe(JSON.stringify(result))
	})
	it("keeps Gemini thoughts separate and preserves images beside calls", () => {
		const out = geminiToOpenAIRequest(
			"test",
			{
				contents: [
					{
						role: "model",
						parts: [
							{ thought: true, text: "private" },
							{ inlineData: { mimeType: "image/png", data: "aW1n" } },
							{ functionCall: { name: "read", args: {} } },
						],
					},
				],
			},
			false,
		)
		expect(out.messages[0].reasoning_content).toBe("private")
		expect(out.messages[0].content).toEqual([
			{ type: "image_url", image_url: { url: "data:image/png;base64,aW1n" } },
		])
	})
	it("defaults omitted Gemini content role to user", () => {
		expect(
			geminiToOpenAIRequest("test", { contents: [{ parts: [{ text: "hello" }] }] }, false).messages[0]
				.role,
		).toBe("user")
	})
	it("preserves all system instructions and completion limit for Gemini", () => {
		const out = openaiToGeminiRequest(
			"test",
			{
				messages: [
					{ role: "system", content: "first" },
					{ role: "developer", content: "second" },
					{ role: "user", content: "hello" },
				],
				max_completion_tokens: 123,
				stop: "END",
			},
			false,
		)
		expect(out.systemInstruction.parts.map((p) => p.text)).toEqual(["first", "second"])
		expect(out.generationConfig).toMatchObject({ maxOutputTokens: 123, stopSequences: ["END"] })
	})
	it("preserves stop, nucleus sampling, tool choice and parallel control for Anthropic", () => {
		const out = claudeToOpenAIRequest(
			"test",
			{
				messages: [{ role: "user", content: "hello" }],
				top_p: 0,
				stop_sequences: ["END"],
				tool_choice: { type: "none", disable_parallel_tool_use: true },
			},
			false,
		)
		expect(out).toMatchObject({
			top_p: 0,
			stop: ["END"],
			tool_choice: "none",
			parallel_tool_calls: false,
		})
		const back = openaiToClaudeRequest(
			"test",
			{
				messages: [{ role: "user", content: "hello" }],
				top_p: 0,
				stop: "END",
				max_completion_tokens: 123,
			},
			false,
		)
		expect(back).toMatchObject({ top_p: 0, stop_sequences: ["END"], max_tokens: 123 })
	})
	it("preserves Anthropic URL image sources", () => {
		const out = claudeToOpenAIRequest(
			"test",
			{
				messages: [
					{
						role: "user",
						content: [{ type: "image", source: { type: "url", url: "https://example.com/image.png" } }],
					},
				],
			},
			false,
		)
		expect(out.messages[0].content[0].image_url.url).toBe("https://example.com/image.png")
	})
})

describe("conversion audit: non-streaming", () => {
	it.each(["MAX_TOKENS", "SAFETY"])("maps Gemini finish %s", (reason) => {
		const out = translateNonStreamingResponse(
			{ candidates: [{ content: { parts: [{ text: "answer" }] }, finishReason: reason }] },
			"gemini",
			"openai",
		)
		expect(out.choices[0].finish_reason).toBe(reason === "MAX_TOKENS" ? "length" : "content_filter")
	})
	it.each(["max_tokens", "stop_sequence", "refusal"])("maps Anthropic finish %s", (reason) => {
		const out = translateNonStreamingResponse(
			{ content: [], stop_reason: reason },
			"claude",
			"openai",
		)
		expect(out.choices[0].finish_reason).toBe(
			{ max_tokens: "length", stop_sequence: "stop", refusal: "content_filter" }[reason],
		)
	})
	it("keeps literal Markdown and all Anthropic prompt tokens", () => {
		const out = translateNonStreamingResponse(
			{
				content: [{ type: "text", text: '```json\n{"a":1}\n```' }],
				usage: {
					input_tokens: 10,
					output_tokens: 2,
					cache_read_input_tokens: 20,
					cache_creation_input_tokens: 5,
				},
			},
			"claude",
			"openai",
		)
		expect(out.choices[0].message.content).toBe('```json\n{"a":1}\n```')
		expect(out.usage).toMatchObject({
			prompt_tokens: 35,
			completion_tokens: 2,
			total_tokens: 37,
			prompt_tokens_details: { cached_tokens: 20, cache_creation_tokens: 5 },
		})
	})
	it.each(["gemini", "gemini-cli", "vertex", "antigravity"])(
		"returns %s client response shape",
		(format) => {
			const raw = translateNonStreamingResponse(completion, "openai", format)
			const out = format === "antigravity" ? raw.response : raw
			expect(out.candidates[0].content.parts).toContainEqual({
				functionCall: { id: "call_read", name: "read", args: { path: "a" } },
			})
			expect(out.usageMetadata).toMatchObject({ candidatesTokenCount: 15, thoughtsTokenCount: 5 })
		},
	)
	it("bridges Anthropic and Gemini non-streaming via OpenAI", () => {
		const gemini = translateNonStreamingResponse(
			{ id: "msg_test", content: [{ type: "text", text: "hello" }], stop_reason: "end_turn" },
			"claude",
			"gemini",
		)
		expect(gemini.candidates[0].content.parts).toContainEqual({ text: "hello" })
		const responses = translateNonStreamingResponse(gemini, "gemini", "openai-responses")
		expect(responses.object).toBe("response")
		expect(responses.output[0].content[0].text).toBe("hello")
	})
})

describe("conversion audit: streaming", () => {
	it.each(["gemini", "gemini-cli", "vertex", "antigravity"])(
		"converts fragmented tools and trailing usage for %s",
		(format) => {
			const state = initState(format)
			const chunks = [
				{
					id: "chatcmpl-test",
					model: "test",
					choices: [
						{
							delta: {
								tool_calls: [{ index: 0, id: "c1", function: { name: "read", arguments: '{"path":' } }],
							},
						},
					],
				},
				{
					choices: [
						{
							delta: { tool_calls: [{ index: 0, function: { arguments: '"a"}' } }] },
							finish_reason: "tool_calls",
						},
					],
				},
				{ choices: [], usage },
			]
			const out = chunks
				.flatMap((c) => translateResponse("openai", format, c, state))
				.map((c) => (format === "antigravity" ? c.response : c))
			expect(out.flatMap((c) => c.candidates.flatMap((c) => c.content?.parts || []))).toContainEqual({
				functionCall: { id: "c1", name: "read", args: { path: "a" } },
			})
			expect(out.at(-1).usageMetadata).toMatchObject({
				promptTokenCount: 100,
				candidatesTokenCount: 15,
				thoughtsTokenCount: 5,
			})
		},
	)
	it("keeps a trailing Gemini usage-only chunk", () => {
		const state = initState("openai")
		translateResponse(
			"gemini",
			"openai",
			{ candidates: [{ content: { parts: [{ text: "hello" }] }, finishReason: "STOP" }] },
			state,
		)
		const out = translateResponse(
			"gemini",
			"openai",
			{ usageMetadata: { promptTokenCount: 10, candidatesTokenCount: 3, totalTokenCount: 13 } },
			state,
		)
		expect(out[0]).toMatchObject({
			choices: [],
			usage: { prompt_tokens: 10, completion_tokens: 3, total_tokens: 13 },
		})
	})
})

describe("conversion audit: bridge boundaries", () => {
	it("flushes an unfinished Gemini-to-Anthropic stream at EOF", () => {
		const state = initState("claude")
		const first = translateResponse(
			"gemini",
			"claude",
			{ candidates: [{ content: { parts: [{ text: "answer" }] } }] },
			state,
		)
		expect(first.some((c) => c.type === "content_block_delta")).toBe(true)
		const tail = translateResponse("gemini", "claude", null, state)
		expect(tail.at(-1)).toEqual({ type: "message_stop" })
		expect(translateResponse("gemini", "claude", null, state)).toEqual([])
	})
	it("flushes Gemini buffered tool arguments at EOF only once", () => {
		const state = initState("gemini")
		translateResponse(
			"openai",
			"gemini",
			{
				choices: [
					{
						delta: {
							tool_calls: [{ id: "c1", index: 0, function: { name: "read", arguments: '{"a":1}' } }],
						},
					},
				],
			},
			state,
		)
		const out = translateResponse("openai", "gemini", null, state)
		expect(out[0].candidates[0].content.parts[0].functionCall).toEqual({
			id: "c1",
			name: "read",
			args: { a: 1 },
		})
		expect(translateResponse("openai", "gemini", null, state)).toEqual([])
	})
	it.each([geminiToOpenAIRequest, antigravityToOpenAIRequest])(
		"does not collide generated ids with explicit ids (%#)",
		(convert) => {
			const out = convert(
				"test",
				{
					contents: [
						{
							role: "model",
							parts: [
								{ functionCall: { name: "read" } },
								{ functionCall: { name: "read", id: "call_read" } },
							],
						},
						{
							role: "user",
							parts: [
								{ functionResponse: { name: "read", id: "call_read", response: {} } },
								{ functionResponse: { name: "read", response: {} } },
							],
						},
					],
				},
				false,
			)
			expect(out.messages[0].tool_calls.map((c) => c.id)).toEqual(["call_read_2", "call_read"])
			expect(out.messages.slice(1).map((c) => c.tool_call_id)).toEqual(["call_read", "call_read_2"])
		},
	)
	it.each([geminiToOpenAIRequest, antigravityToOpenAIRequest])(
		"normalizes proto schema types and honors parametersJsonSchema (%#)",
		(convert) => {
			const out = convert(
				"test",
				{
					tools: [
						{
							functionDeclarations: [
								{
									name: "read",
									parameters: {
										type: "OBJECT",
										properties: { paths: { type: "ARRAY", minItems: "1", items: { type: "STRING" } } },
									},
								},
								{
									name: "write",
									parametersJsonSchema: { type: "object", properties: { path: { type: "string" } } },
								},
							],
						},
					],
				},
				false,
			)
			expect(out.tools[0].function.parameters.properties.paths).toMatchObject({
				type: "array",
				minItems: 1,
				items: { type: "string" },
			})
			expect(out.tools[1].function.parameters.properties.path.type).toBe("string")
		},
	)
	it.each(["none", "required", "auto"])("round-trips Gemini tool choice %s", (tool_choice) => {
		const gemini = openaiToGeminiRequest(
			"test",
			{ messages: [{ role: "user", content: "hi" }], tool_choice },
			false,
		)
		expect(geminiToOpenAIRequest("test", gemini, false).tool_choice).toBe(tool_choice)
	})
	it("keeps an explicit Gemini tool selection", () => {
		const tool_choice = { type: "function", function: { name: "read" } }
		const gemini = openaiToGeminiRequest(
			"test",
			{ messages: [{ role: "user", content: "hi" }], tool_choice },
			false,
		)
		expect(geminiToOpenAIRequest("test", gemini, false).tool_choice).toEqual(tool_choice)
	})
})

describe("conversion audit: stream format matrix", () => {
	const providerFrames = {
		openai: [
			{ id: "chatcmpl-test", model: "test", choices: [{ delta: { content: "hello" } }] },
			{
				choices: [
					{
						delta: {
							tool_calls: [
								{
									id: "c1",
									index: 0,
									type: "function",
									function: { name: "read", arguments: '{"path":"a"}' },
								},
							],
						},
					},
				],
			},
			{ choices: [{ delta: {}, finish_reason: "tool_calls" }], usage },
		],
		claude: [
			{
				type: "message_start",
				message: { id: "msg_test", model: "test", usage: { input_tokens: 100 } },
			},
			{ type: "content_block_start", index: 0, content_block: { type: "text", text: "" } },
			{ type: "content_block_delta", index: 0, delta: { type: "text_delta", text: "hello" } },
			{ type: "content_block_stop", index: 0 },
			{
				type: "content_block_start",
				index: 1,
				content_block: { type: "tool_use", id: "c1", name: "read", input: {} },
			},
			{
				type: "content_block_delta",
				index: 1,
				delta: { type: "input_json_delta", partial_json: '{"path":"a"}' },
			},
			{ type: "content_block_stop", index: 1 },
			{ type: "message_delta", delta: { stop_reason: "tool_use" }, usage: { output_tokens: 20 } },
			{ type: "message_stop" },
		],
		gemini: [
			{
				responseId: "test",
				modelVersion: "test",
				candidates: [{ content: { parts: [{ text: "hello" }] } }],
			},
			{
				candidates: [
					{
						content: { parts: [{ functionCall: { id: "c1", name: "read", args: { path: "a" } } }] },
						finishReason: "STOP",
					},
				],
				usageMetadata: { promptTokenCount: 100, candidatesTokenCount: 20, totalTokenCount: 120 },
			},
		],
	}
	for (const [provider, frames] of Object.entries(providerFrames)) {
		for (const client of ["openai", "claude", "gemini", "openai-responses", "antigravity"]) {
			if (provider === client) continue
			it(`${provider} → ${client} preserves text and tool arguments`, () => {
				const state = initState(client)
				const out = [...frames, null]
					.flatMap((frame) => translateResponse(provider, client, frame, state))
					.filter(Boolean)
				const wire = JSON.stringify(out)
				expect(wire).toContain("hello")
				expect(wire).toContain("read")
				expect(wire).toContain("path")
				if (client === "claude") expect(out.at(-1).type).toBe("message_stop")
				if (client === "openai-responses") expect(out.at(-1).event).toBe("response.completed")
			})
		}
	}
	it("keeps a Gemini signed inline image in both directions", () => {
		const state = initState("openai")
		const chunks = translateResponse(
			"gemini",
			"openai",
			{
				candidates: [
					{
						content: {
							parts: [{ inlineData: { mimeType: "image/png", data: "aW1n" }, thoughtSignature: "signed" }],
						},
					},
				],
			},
			state,
		)
		const imageChunk = chunks.find((c) => c.choices?.[0]?.delta?.images)
		expect(imageChunk.choices[0].delta.images[0].image_url.url).toBe("data:image/png;base64,aW1n")
		const back = translateResponse("openai", "gemini", imageChunk, initState("gemini"))
		expect(back[0].candidates[0].content.parts[0]).toEqual({
			inlineData: { mimeType: "image/png", data: "aW1n" },
		})
	})
})

describe("conversion audit: blocked Gemini prompts", () => {
	const blocked = {
		promptFeedback: { blockReason: "SAFETY" },
		usageMetadata: { promptTokenCount: 5, totalTokenCount: 5 },
	}
	it("returns content_filter for a blocked stream with no candidates", () => {
		const out = translateResponse("gemini", "openai", blocked, initState("openai"))
		expect(out.at(-1).choices[0].finish_reason).toBe("content_filter")
	})
	it("returns a valid completion for a blocked non-streaming response", () => {
		const out = translateNonStreamingResponse(blocked, "gemini", "openai")
		expect(out.choices[0]).toMatchObject({
			finish_reason: "content_filter",
			message: { content: "" },
		})
	})
})

describe("conversion audit: tool result round trips", () => {
	it.each(["false", "0", '""', "null", '{"a":1}', "[1,2]", '"done"'])(
		"OpenAI → Gemini → OpenAI keeps JSON tool output %s",
		(content) => {
			const gemini = openaiToGeminiRequest(
				"test",
				{
					messages: [
						{ role: "user", content: "run" },
						{
							role: "assistant",
							tool_calls: [{ id: "c1", type: "function", function: { name: "read", arguments: "{}" } }],
						},
						{ role: "tool", tool_call_id: "c1", content },
					],
				},
				false,
			)
			const back = geminiToOpenAIRequest("test", gemini, false)
			expect(back.messages.find((m) => m.role === "tool").content).toBe(content)
		},
	)
	it("sanitizes forced tool names exactly like declarations", () => {
		const out = openaiToGeminiRequest(
			"test",
			{
				messages: [{ role: "user", content: "hi" }],
				tools: [{ type: "function", function: { name: "read/file", parameters: { type: "object" } } }],
				tool_choice: { type: "function", function: { name: "read/file" } },
			},
			false,
		)
		expect(out.toolConfig.functionCallingConfig.allowedFunctionNames).toEqual([
			out.tools[0].functionDeclarations[0].name,
		])
	})
})
