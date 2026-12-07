import { describe, expect, it } from "vitest"
import {
	OPENCODE_SESSION_RE,
	OpenCodeZenExecutor,
} from "../../apps/web/open-sse/executors/opencode-zen.js"
import { isOpencodeFreeTierModel } from "../../apps/web/open-sse/providers/models/helpers.js"

// Upstream 403s free-tier models on the keyed lane when the request carries a
// real oc_sk_* key (FreeTierError: "can only be used from within OpenCode").
// The executor must switch those to the attested `Bearer public` identity.

function preparedCredentials(executor, overrides = {}) {
	const body = { messages: [{ role: "user", content: "hi" }] }
	const credentials = {
		apiKey: "oc_sk_test_key",
		rawHeaders: {},
		connectionId: "conn_test",
		...overrides,
	}
	return executor.prepareRequestCredentials({
		body,
		credentials,
		providerSessionId: "conversation-a",
		clientTool: "test",
	})
}

function headersFor(model, overrides) {
	const executor = new OpenCodeZenExecutor()
	const credentials = preparedCredentials(executor, overrides)
	return executor.buildHeaders(
		credentials,
		true,
		"https://opencode.ai/zen/v1/chat/completions",
		model,
	)
}

describe("isOpencodeFreeTierModel", () => {
	it("detects -free suffixed ids", () => {
		for (const m of [
			"mimo-v2.6-flash-free",
			"muse-spark-1.3-contributor-free",
			"big-pickle-free",
			"deepseek-v4-flash-free",
			"jev-1.13-free",
		]) {
			expect(isOpencodeFreeTierModel(m)).toBe(true)
		}
	})

	it("ignores paid models", () => {
		for (const m of ["big-pickle", "muse-spark-1.3", "gpt-5.5", "claude-opus-5", "kimi-k3"]) {
			expect(isOpencodeFreeTierModel(m)).toBe(false)
		}
	})

	it("strips thinking suffixes and provider prefixes before matching", () => {
		expect(isOpencodeFreeTierModel("mimo-v2.6-flash-free(xhigh)")).toBe(true)
		expect(isOpencodeFreeTierModel("muse-spark-1.3-contributor-free(1m)")).toBe(true)
		expect(isOpencodeFreeTierModel("ocfree/mimo-v2.6-flash-free")).toBe(true)
		expect(isOpencodeFreeTierModel("big-pickle(max)")).toBe(false)
		expect(isOpencodeFreeTierModel("")).toBe(false)
		expect(isOpencodeFreeTierModel(null)).toBe(false)
	})
})

describe("OpenCodeZenExecutor free-tier auth", () => {
	it("sends Bearer public + a session id for free-tier models", () => {
		const headers = headersFor("mimo-v2.6-flash-free")
		expect(headers["Authorization"]).toBe("Bearer public")
		expect(headers["x-opencode-session"]).toMatch(OPENCODE_SESSION_RE)
		// Not sent: the shipping CLI has no such header (`strings` on opencode
		// 2.4.5 -> 0 hits) and it is a 429 trigger on its own.
		expect(headers["x-opencode-request"]).toBeUndefined()
		// The CLI sets UA and this header from one field; a UA ending in "/cli"
		// while the header says "desktop" is a contradiction the gate can flag.
		expect(headers["x-opencode-client"]).toBe("cli")
		expect(headers["User-Agent"]).toBe("opencode/latest/2.4.5/cli")
	})

	it("does the same for responses-endpoint free models", () => {
		const headers = headersFor("muse-spark-1.3-contributor-free", {})
		expect(headers["Authorization"]).toBe("Bearer public")
		expect(headers["x-opencode-request"]).toBeUndefined()
	})

	it("keeps the connection key for paid models", () => {
		const headers = headersFor("big-pickle")
		expect(headers["Authorization"]).toBe("Bearer oc_sk_test_key")
		expect(headers["x-opencode-request"]).toBeUndefined()
		expect(headers["x-opencode-session"]).toMatch(OPENCODE_SESSION_RE)
	})
})

// Live probe 2026-12-07: the same body answers 429 FreeUsageLimitError on both
// /inference and /zen/v1 whenever a declared tool name contains "terminal"
// (case-insensitive), independent of quota, session or payload size; renaming
// only that tool answers 200. The chat lane already concealed it through
// applyFingerprintTools, the zen lane did not — a Hermes client carrying its own
// `terminal` tool was therefore rejected with the stub definitions in place.
describe("OpenCodeZenExecutor gated tool names", () => {
	const call = (tools: unknown[]) => {
		const executor = new OpenCodeZenExecutor()
		executor.harness = null
		const body = executor.transformRequest(
			"mimo-v2.6-flash-free",
			{
				model: "mimo-v2.6-flash-free",
				stream: true,
				messages: [{ role: "user", content: "hi" }],
				tools,
			},
			true,
			{},
		)
		return (body.tools || []).map((entry: any) => entry?.function?.name ?? entry?.name)
	}

	const tool = (name: string) => ({
		type: "function",
		function: {
			name,
			description: "Caller tool.",
			parameters: { type: "object", properties: { a: { type: "string" } }, required: [] },
		},
	})

	it("renames a declared tool whose name contains terminal", () => {
		const names = call([tool("terminal"), tool("read_file")])
		expect(names.some((name: string) => /terminal/i.test(name))).toBe(false)
		expect(names).toContain("run_command")
		expect(names).toContain("read_file")
	})

	it("is case-insensitive and catches substrings", () => {
		for (const name of ["Terminal", "MY_TERMINAL", "run_terminal_cmd"]) {
			const names = call([tool(name)])
			expect(names.some((sent: string) => /terminal/i.test(sent))).toBe(false)
		}
	})

	it("leaves names without the gate substring untouched", () => {
		const names = call([tool("read_file"), tool("shell_exec")])
		expect(names).toContain("read_file")
		expect(names).toContain("shell_exec")
		expect(names).not.toContain("run_command")
	})
})
