import { fileURLToPath } from "node:url"
import { afterAll, describe, expect, it, vi } from "vitest"
import {
	clampCodebuddyEffort,
	readCodebuddyThinkingDeclarations,
} from "../../apps/api/src/domain/codebuddy-thinking.js"
import { CodeBuddyExecutor } from "../../apps/web/open-sse/executors/codebuddy-cn.js"
import { CodeBuddyIntlExecutor } from "../../apps/web/open-sse/executors/codebuddy-intl.js"
import { FORMATS } from "../../apps/web/open-sse/translator/formats.js"
import { translateRequest } from "../../apps/web/open-sse/translator/index.js"
import "../translator/registerAll.js"

const productConfigPath = fileURLToPath(
	new URL("../fixtures/codebuddy-product.json", import.meta.url),
)
vi.stubEnv("ACC_PRODUCT_CONFIG_PATH", productConfigPath)
afterAll(() => vi.unstubAllEnvs())

const MODEL = "deepseek-v4.1-flash"

function buildClaudeCodeBody(overrides: Record<string, unknown> = {}) {
	return {
		model: MODEL,
		max_tokens: 32000,
		stream: true,
		thinking: { type: "adaptive" },
		stop_sequences: [],
		system: [
			{ type: "text", text: "x-anthropic-billing-header: cc_version=2.1.1" },
			{ type: "text", text: "You are Claude Code, Anthropic's official CLI for Claude." },
		],
		tools: [
			{
				name: "Bash",
				description: "Run shell",
				input_schema: {
					$schema: "https://json-schema.org/draft/2020-12/schema",
					type: "object",
					properties: { command: { type: "string" } },
					required: ["command"],
				},
			},
			{
				name: "Ping",
				description: "No-arg tool",
				input_schema: { type: "object" },
			},
			{ type: "web_search_20250305" },
		],
		messages: [
			{
				role: "user",
				content: [
					{ type: "text", text: "hello", cache_control: { type: "ephemeral" } },
					{ type: "text", text: "" },
				],
			},
			{
				role: "assistant",
				content: [
					{ type: "thinking", thinking: "hmm" },
					{ type: "text", text: "part1" },
					{ type: "text", text: "part2" },
				],
			},
			{ role: "user", content: [{ type: "text", text: "run ls" }] },
			{
				role: "assistant",
				content: [
					{ type: "thinking", thinking: "run bash" },
					{ type: "tool_use", id: "toolu_1", name: "Bash", input: { command: "ls" } },
				],
			},
			{ role: "user", content: [{ type: "tool_result", tool_use_id: "toolu_1", content: "ok" }] },
			{ role: "assistant", content: [{ type: "thinking", thinking: "only thinking" }] },
			{ role: "user", content: "next" },
		],
		...overrides,
	}
}

describe("CodeBuddy 400 (11133 / 400001) prevention for Claude Code", () => {
	it("never leaks reasoning_effort: auto for adaptive thinking (with or without product.json)", () => {
		const declarations = readCodebuddyThinkingDeclarations()
		const flashDecl = declarations?.get(MODEL) ?? null
		expect(clampCodebuddyEffort("auto", flashDecl)).toBe("high")
		expect(clampCodebuddyEffort("low", flashDecl)).toBe("high")
		expect(clampCodebuddyEffort("max", flashDecl)).toBe("high")

		// Undeclared / missing product.json fallback
		expect(clampCodebuddyEffort("auto", null)).toBe("high")
		expect(clampCodebuddyEffort("minimal", null)).toBe("low")
		expect(clampCodebuddyEffort("medium", null)).toBe("medium")
	})

	it("produces valid DeepSeek/CodeBuddy body for codebuddy-intl from Claude Code", () => {
		const translated = translateRequest(
			FORMATS.CLAUDE,
			FORMATS.OPENAI,
			MODEL,
			buildClaudeCodeBody(),
			true,
			{},
			"codebuddy-intl",
		)
		const out = new CodeBuddyIntlExecutor().transformRequest(MODEL, translated, true, {})

		expect(out.reasoning_effort).toBe("high")
		expect(out.reasoning_summary).toBe("auto")
		expect(out.reasoning).toBeUndefined()
		expect(out.stop).toBeUndefined()

		// Tools: nameless server tool dropped, $schema stripped, properties populated
		expect(out.tools).toHaveLength(2)
		expect(out.tools[0].function.parameters.$schema).toBeUndefined()
		expect(out.tools[1].function.parameters.properties).toEqual({})

		// Messages: assistant/tool always string content; user normalized to clean typed blocks
		const assistantMsgs = out.messages.filter((m) => m.role === "assistant")
		expect(assistantMsgs).toHaveLength(2)
		for (const m of assistantMsgs) {
			expect(typeof m.content).toBe("string")
		}
		expect(assistantMsgs[0].content).toBe("part1\npart2")
		expect(assistantMsgs[1].content).toBe("")

		const toolMsgs = out.messages.filter((m) => m.role === "tool")
		for (const m of toolMsgs) {
			expect(typeof m.content).toBe("string")
		}

		const firstUser = out.messages.find((m) => m.role === "user")
		expect(firstUser.content).toEqual([{ type: "text", text: "hello" }])
	})

	it("applies the same normalization on codebuddy-cn", () => {
		const translated = translateRequest(
			FORMATS.CLAUDE,
			FORMATS.OPENAI,
			MODEL,
			buildClaudeCodeBody(),
			true,
			{},
			"codebuddy-cn",
		)
		const out = new CodeBuddyExecutor().transformRequest(MODEL, translated, true, {})

		expect(out.reasoning_effort).toBe("high")
		expect(out.reasoning).toBeUndefined()
		expect(out.tools).toHaveLength(2)
		expect(out.tools[0].function.parameters.$schema).toBeUndefined()
		for (const m of out.messages.filter((msg) => msg.role === "assistant")) {
			expect(typeof m.content).toBe("string")
		}
	})
})
