import { describe, expect, it } from "vitest"
import "../translator/registerAll.ts"
import { accumulateOpenAIChunks } from "../../apps/web/open-sse/handlers/chatCore/sseJsonParseB.ts"
import { openAICompletionToClaudeMessage } from "../../apps/web/open-sse/translator/concerns/claudeMessage.ts"
import { FORMATS } from "../../apps/web/open-sse/translator/formats.ts"
import { openaiToClaudeResponse } from "../../apps/web/open-sse/translator/response/openai-to-claude.ts"
import { createSSETransformStreamWithLogger } from "../../apps/web/open-sse/utils/stream.ts"
import { parseSSELine } from "../../apps/web/open-sse/utils/streamHelpers.ts"

function freshState() {
	return { toolCalls: new Map(), toolArgBuffers: new Map(), messageStartSent: false }
}

function collectToolUses(events) {
	const blocks = new Map()
	for (const ev of events) {
		if (ev.type === "content_block_start" && ev.content_block?.type === "tool_use") {
			blocks.set(ev.index, {
				id: ev.content_block.id,
				name: ev.content_block.name,
				partialJson: "",
				stopped: false,
			})
		} else if (ev.type === "content_block_delta" && ev.delta?.type === "input_json_delta") {
			const blk = blocks.get(ev.index)
			if (blk) blk.partialJson += ev.delta.partial_json
		} else if (ev.type === "content_block_stop") {
			const blk = blocks.get(ev.index)
			if (blk) blk.stopped = true
		}
	}
	return [...blocks.values()].map((b) => ({
		...b,
		input: JSON.parse(b.partialJson),
	}))
}

async function runTranslateStream(sseLines: string[]) {
	const encoder = new TextEncoder()
	const decoder = new TextDecoder()
	const stream = createSSETransformStreamWithLogger(FORMATS.OPENAI, FORMATS.CLAUDE, "nvidia")
	const writer = stream.writable.getWriter()
	const reader = stream.readable.getReader()

	const readAll = (async () => {
		let out = ""
		while (true) {
			const { done, value } = await reader.read()
			if (done) break
			out += decoder.decode(value, { stream: true })
		}
		out += decoder.decode()
		return out
	})()

	for (const line of sseLines) {
		await writer.write(encoder.encode(line))
	}
	await writer.close()
	return readAll
}

function parseClaudeSSE(raw: string) {
	const events: any[] = []
	for (const frame of raw.split("\n\n")) {
		const dataLine = frame.split("\n").find((l) => l.startsWith("data:"))
		if (!dataLine) continue
		const payload = dataLine.slice(5).trim()
		if (!payload) continue
		events.push(JSON.parse(payload))
	}
	return events
}

describe("openai-to-claude tool call and JSON integrity", () => {
	it("handles tool call deltas without tc.id (never drops opening arguments)", () => {
		const state = freshState()
		const events = [
			...(openaiToClaudeResponse(
				{
					id: "chatcmpl-noid",
					model: "nvidia/nemotron",
					choices: [
						{
							index: 0,
							delta: { tool_calls: [{ index: 0, function: { name: "Bash", arguments: '{"com' } }] },
						},
					],
				},
				state,
			) || []),
			...(openaiToClaudeResponse(
				{
					id: "chatcmpl-noid",
					model: "nvidia/nemotron",
					choices: [
						{
							index: 0,
							delta: { tool_calls: [{ index: 0, function: { arguments: 'mand":"ls"}' } }] },
							finish_reason: "tool_calls",
						},
					],
				},
				state,
			) || []),
		]

		const tools = collectToolUses(events)
		expect(tools).toHaveLength(1)
		expect(tools[0].name).toBe("Bash")
		expect(tools[0].id).toMatch(/^[a-zA-Z0-9_-]+$/)
		expect(tools[0].input).toEqual({ command: "ls" })
		expect(tools[0].stopped).toBe(true)
	})

	it("waits for late function.name instead of emitting an empty tool name", () => {
		const state = freshState()
		const e1 =
			openaiToClaudeResponse(
				{
					id: "chatcmpl-latename",
					model: "nvidia/nemotron",
					choices: [
						{
							index: 0,
							delta: { tool_calls: [{ index: 0, id: "call:late.1", function: { name: "" } }] },
						},
					],
				},
				state,
			) || []
		// Should only have message_start so far, no empty-named tool_use block.
		expect(e1.some((e) => e.type === "content_block_start")).toBe(false)

		const e2 =
			openaiToClaudeResponse(
				{
					id: "chatcmpl-latename",
					model: "nvidia/nemotron",
					choices: [
						{
							index: 0,
							delta: {
								tool_calls: [{ index: 0, function: { name: "Read", arguments: '{"file_path":"/a.ts"}' } }],
							},
							finish_reason: "tool_calls",
						},
					],
				},
				state,
			) || []

		const tools = collectToolUses([...e1, ...e2])
		expect(tools).toHaveLength(1)
		expect(tools[0].id).toBe("call_late_1")
		expect(tools[0].name).toBe("Read")
		expect(tools[0].input).toEqual({ file_path: "/a.ts" })
	})

	it("separates sequential tool calls when provider reuses index 0 with a new tc.id", () => {
		const state = freshState()
		const events = [
			...(openaiToClaudeResponse(
				{
					id: "chatcmpl-reuse",
					model: "nvidia/llama",
					choices: [
						{
							index: 0,
							delta: {
								tool_calls: [
									{ index: 0, id: "call_1", function: { name: "Read", arguments: '{"file_path":"a.ts"}' } },
								],
							},
						},
					],
				},
				state,
			) || []),
			...(openaiToClaudeResponse(
				{
					id: "chatcmpl-reuse",
					model: "nvidia/llama",
					choices: [
						{
							index: 0,
							delta: {
								tool_calls: [
									{ index: 0, id: "call_2", function: { name: "Read", arguments: '{"file_path":"b.ts"}' } },
								],
							},
						},
					],
				},
				state,
			) || []),
			...(openaiToClaudeResponse(
				{
					id: "chatcmpl-reuse",
					model: "nvidia/llama",
					choices: [{ index: 0, delta: {}, finish_reason: "tool_calls" }],
				},
				state,
			) || []),
		]

		const tools = collectToolUses(events)
		expect(tools).toHaveLength(2)
		expect(tools[0]).toMatchObject({
			id: "call_1",
			name: "Read",
			input: { file_path: "a.ts" },
			stopped: true,
		})
		expect(tools[1]).toMatchObject({
			id: "call_2",
			name: "Read",
			input: { file_path: "b.ts" },
			stopped: true,
		})
	})

	it("replaces opening placeholder '{}' or 'null' arguments instead of concatenating '{}{...}'", () => {
		const state = freshState()
		const events = [
			...(openaiToClaudeResponse(
				{
					id: "chatcmpl-placeholder",
					model: "nvidia/deepseek",
					choices: [
						{
							index: 0,
							delta: {
								tool_calls: [{ index: 0, id: "call_ph", function: { name: "Bash", arguments: "{}" } }],
							},
						},
					],
				},
				state,
			) || []),
			...(openaiToClaudeResponse(
				{
					id: "chatcmpl-placeholder",
					model: "nvidia/deepseek",
					choices: [
						{
							index: 0,
							delta: {
								tool_calls: [{ index: 0, function: { arguments: '{"command":"pwd"}' } }],
							},
							finish_reason: "tool_calls",
						},
					],
				},
				state,
			) || []),
		]

		const tools = collectToolUses(events)
		expect(tools).toHaveLength(1)
		expect(tools[0].input).toEqual({ command: "pwd" })
	})

	it("flushes buffered tool calls when finish_reason arrives with delta: null", () => {
		const state = freshState()
		const events = [
			...(openaiToClaudeResponse(
				{
					id: "chatcmpl-deltanull",
					model: "nvidia/nim",
					choices: [
						{
							index: 0,
							delta: {
								tool_calls: [
									{ index: 0, id: "call_dn", function: { name: "Bash", arguments: '{"command":"ls"}' } },
								],
							},
						},
					],
				},
				state,
			) || []),
			...(openaiToClaudeResponse(
				{
					id: "chatcmpl-deltanull",
					model: "nvidia/nim",
					choices: [{ index: 0, delta: null, finish_reason: "tool_calls" }],
				},
				state,
			) || []),
		]

		const tools = collectToolUses(events)
		expect(tools).toHaveLength(1)
		expect(tools[0].input).toEqual({ command: "ls" })
		const msgDelta = events.find((e) => e.type === "message_delta")
		expect(msgDelta.delta.stop_reason).toBe("tool_use")
		expect(events.at(-1).type).toBe("message_stop")
	})

	it("flushes buffered tool calls on usage-only terminal frame (choices: []) without fake empty text block", () => {
		const state = freshState()
		const events = [
			...(openaiToClaudeResponse(
				{
					id: "chatcmpl-emptychoices",
					model: "nvidia/nim",
					choices: [
						{
							index: 0,
							delta: {
								tool_calls: [
									{ index: 0, id: "call_ec", function: { name: "Glob", arguments: '{"pattern":"*.ts"}' } },
								],
							},
						},
					],
				},
				state,
			) || []),
			...(openaiToClaudeResponse(
				{
					id: "chatcmpl-emptychoices",
					model: "nvidia/nim",
					choices: [],
					usage: { prompt_tokens: 20, completion_tokens: 5 },
				},
				state,
			) || []),
		]

		const tools = collectToolUses(events)
		expect(tools).toHaveLength(1)
		expect(tools[0].input).toEqual({ pattern: "*.ts" })
		expect(events.some((e) => e.content_block?.type === "text")).toBe(false)
		const msgDelta = events.find((e) => e.type === "message_delta")
		expect(msgDelta.delta.stop_reason).toBe("tool_use")
		expect(events.at(-1).type).toBe("message_stop")
	})

	it("flushes buffered tool calls on null end-of-stream flush", () => {
		const state = freshState()
		const events = [
			...(openaiToClaudeResponse(
				{
					id: "chatcmpl-eof",
					model: "nvidia/nim",
					choices: [
						{
							index: 0,
							delta: {
								tool_calls: [
									{ index: 0, id: "call_eof", function: { name: "Read", arguments: '{"file_path":"/x"}' } },
								],
							},
						},
					],
				},
				state,
			) || []),
			...(openaiToClaudeResponse(null, state) || []),
		]

		const tools = collectToolUses(events)
		expect(tools).toHaveLength(1)
		expect(tools[0].input).toEqual({ file_path: "/x" })
		const msgDelta = events.find((e) => e.type === "message_delta")
		expect(msgDelta.delta.stop_reason).toBe("tool_use")
		expect(events.at(-1).type).toBe("message_stop")
	})

	it("promotes finish_reason='stop' to stop_reason='tool_use' when tool calls exist", () => {
		const state = freshState()
		const events = [
			...(openaiToClaudeResponse(
				{
					id: "chatcmpl-stopfix",
					model: "nvidia/nim",
					choices: [
						{
							index: 0,
							delta: {
								tool_calls: [
									{ index: 0, id: "call_sf", function: { name: "Bash", arguments: '{"command":"id"}' } },
								],
							},
							finish_reason: "stop",
						},
					],
				},
				state,
			) || []),
		]
		const msgDelta = events.find((e) => e.type === "message_delta")
		expect(msgDelta.delta.stop_reason).toBe("tool_use")
	})

	it("repairs raw control chars, double-stringified JSON, trailing commas, and concatenated objects in tool args", () => {
		const cases = [
			// Literal raw newline inside JSON string literal
			[
				'{"file_path":"/tmp/a.ts","content":"line1\nline2"}',
				{ file_path: "/tmp/a.ts", content: "line1\nline2" },
			],
			// Double-serialized JSON string
			[JSON.stringify(JSON.stringify({ command: "ls -la" })), { command: "ls -la" }],
			// Trailing comma + Python booleans
			['{"command":"ls","dry_run":True,}', { command: "ls", dry_run: true }],
			// Fenced markdown
			['```json\n{"command":"echo ok"}\n```', { command: "echo ok" }],
			// Repeated / concatenated balanced objects
			['{"command":"pwd"}{"command":"pwd"}', { command: "pwd" }],
			// Truncated JSON cut mid-object
			['{"outer":{"inner":[1,2,3', { outer: { inner: [1, 2, 3] } }],
			// Whitespace-only falls back to valid "{}"
			["   ", {}],
		] as const

		for (const [rawArgs, expected] of cases) {
			const state = freshState()
			const events =
				openaiToClaudeResponse(
					{
						id: "chatcmpl-repair",
						model: "nvidia/nim",
						choices: [
							{
								index: 0,
								delta: {
									tool_calls: [{ index: 0, id: "call_r", function: { name: "Tool", arguments: rawArgs } }],
								},
								finish_reason: "tool_calls",
							},
						],
					},
					state,
				) || []

			const tools = collectToolUses(events)
			expect(tools).toHaveLength(1)
			expect(tools[0].input).toEqual(expected)
		}
	})

	it("does not drop >64KB SSE frames and flushes cleanly at [DONE] without spurious error event", async () => {
		const bigContent = "x".repeat(90 * 1024)
		const bigFrameObj = {
			id: "chatcmpl-big",
			model: "nvidia/nemotron",
			choices: [
				{
					index: 0,
					delta: {
						tool_calls: [
							{
								index: 0,
								id: "call_big",
								function: {
									name: "Write",
									arguments: JSON.stringify({ file_path: "/tmp/big.txt", content: bigContent }),
								},
							},
						],
					},
				},
			],
		}
		const line = `data: ${JSON.stringify(bigFrameObj)}\n\n`
		expect(line.length).toBeGreaterThan(64 * 1024)
		expect(parseSSELine(line.trim(), FORMATS.OPENAI)).not.toBeNull()

		const rawOut = await runTranslateStream([line, "data: [DONE]\n\n"])
		const events = parseClaudeSSE(rawOut)
		expect(events.some((e) => e.type === "error")).toBe(false)
		const tools = collectToolUses(events)
		expect(tools).toHaveLength(1)
		expect(tools[0].name).toBe("Write")
		expect(tools[0].input.content.length).toBe(90 * 1024)
		expect(events.at(-1).type).toBe("message_stop")
	})

	it("repairs tool args and stop_reason in non-streaming openAICompletionToClaudeMessage", () => {
		const msg = openAICompletionToClaudeMessage({
			id: "chatcmpl-ns",
			model: "nvidia/nim",
			choices: [
				{
					index: 0,
					finish_reason: "stop",
					message: {
						role: "assistant",
						content: null,
						tool_calls: [
							{
								id: "functions.Write:0",
								type: "function",
								function: {
									name: "Write",
									arguments: '{"file_path":"/a.ts","content":"a\nb",}',
								},
							},
						],
					},
				},
			],
			usage: { prompt_tokens: 10, completion_tokens: 5 },
		})

		expect(msg.stop_reason).toBe("tool_use")
		expect(msg.content).toEqual([
			{
				type: "tool_use",
				id: "functions_Write_0",
				name: "Write",
				input: { file_path: "/a.ts", content: "a\nb" },
			},
		])
	})

	it("separates reused index 0 calls and placeholder '{}' in accumulateOpenAIChunks", () => {
		const acc = accumulateOpenAIChunks(
			[
				{
					id: "chatcmpl-acc",
					model: "nvidia/nim",
					choices: [
						{
							index: 0,
							delta: { tool_calls: [{ index: 0, id: "c1", function: { name: "Read", arguments: "{}" } }] },
						},
					],
				},
				{
					id: "chatcmpl-acc",
					model: "nvidia/nim",
					choices: [
						{
							index: 0,
							delta: { tool_calls: [{ index: 0, function: { arguments: '{"file_path":"a"}' } }] },
						},
					],
				},
				{
					id: "chatcmpl-acc",
					model: "nvidia/nim",
					choices: [
						{
							index: 0,
							delta: {
								tool_calls: [
									{ index: 0, id: "c2", function: { name: "Read", arguments: '{"file_path":"b"}' } },
								],
							},
							finish_reason: "tool_calls",
						},
					],
				},
			],
			"nvidia/nim",
		)

		expect(acc.choices[0].message.tool_calls).toEqual([
			{ id: "c1", type: "function", function: { name: "Read", arguments: '{"file_path":"a"}' } },
			{ id: "c2", type: "function", function: { name: "Read", arguments: '{"file_path":"b"}' } },
		])
	})
})
