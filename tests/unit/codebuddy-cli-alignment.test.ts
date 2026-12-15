import { gunzipSync } from "node:zlib"
import { afterEach, describe, expect, it, vi } from "vitest"
import { codebuddyVendorProductPaths } from "../../apps/api/src/domain/codebuddy-vendor-catalogue.js"
import { CodeBuddyIntlExecutor } from "../../apps/web/open-sse/executors/codebuddy-intl.js"
import {
	applyCodebuddyBodyDefaults,
	encodeCodebuddyRequestBody,
	normalizeCodebuddyMessages,
	parseCodebuddyError,
} from "../../apps/web/open-sse/shared/codebuddyChat.js"

afterEach(() => {
	vi.unstubAllEnvs()
})

describe("codebuddy CLI alignment", () => {
	it("discovers mise/PATH/global product.json paths when ACC_PRODUCT_CONFIG_PATH is unset", () => {
		vi.stubEnv("ACC_PRODUCT_CONFIG_PATH", "")
		vi.stubEnv("CODEBUDDY_PRODUCT_CONFIG_PATH", "")
		const paths = codebuddyVendorProductPaths()
		expect(paths.length).toBeGreaterThan(4)
		expect(paths.some((p) => p.endsWith("product.json"))).toBe(true)

		vi.stubEnv("ACC_PRODUCT_CONFIG_PATH", "/custom/product.json")
		expect(codebuddyVendorProductPaths()).toEqual(["/custom/product.json"])
	})

	it("parses all CodeBuddy CLI ServerErrorCode rate-limit and license codes", () => {
		for (const code of [6000, 6001, 6004, 6008, 14001, 14003, 14013, 14024, 15001]) {
			const res = parseCodebuddyError(
				{ status: 400 },
				JSON.stringify({ code, msg: "rate or quota limit" }),
			)
			expect(res?.status, `code ${code}`).toBe(429)
		}
		for (const code of [14015, 14016, 14017]) {
			const res = parseCodebuddyError(
				{ status: 400 },
				JSON.stringify({ code, msg: "license/activation error" }),
			)
			expect(res?.status, `code ${code}`).toBe(403)
		}
		expect(
			parseCodebuddyError({ status: 400 }, JSON.stringify({ code: 11101, msg: "bad" })),
		).toBeNull()
	})

	it("strips non-standard fields, replaces GIFs, unwraps double-encoded args, and drops empty/prefill turns", () => {
		const out = normalizeCodebuddyMessages(
			[
				{
					role: "user",
					id: "u1",
					metadata: { foo: "bar" },
					cache_control: { type: "ephemeral" },
					content: [
						{ type: "text", text: "look at these" },
						{ type: "image_url", image_url: { url: "data:image/gif;base64,R0lGODlh" } },
						{ type: "image_url", image_url: { url: "https://example.com/a.gif?v=1" } },
						{ type: "image_url", image_url: { url: "data:image/png;base64,iVBOR" } },
					],
				},
				{ role: "assistant", content: "" },
				{
					role: "assistant",
					content: "",
					tool_calls: [
						{
							id: "c1",
							type: "function",
							function: { name: "Bash", arguments: JSON.stringify(JSON.stringify({ command: "ls" })) },
						},
					],
				},
				{ role: "tool", tool_call_id: "c1", toolResult: { raw: 1 }, content: "ok" },
				{ role: "assistant", content: "trailing prefill" },
			],
			{ userAsBlocks: true },
		)

		// Empty assistant dropped, trailing prefill dropped -> [user, assistant(c1), tool(c1)]
		expect(out).toHaveLength(3)
		expect((out[0] as any).id).toBeUndefined()
		expect((out[0] as any).metadata).toBeUndefined()
		expect((out[0] as any).cache_control).toBeUndefined()

		const userBlocks = (out[0] as any).content
		expect(userBlocks[1]).toEqual({
			type: "text",
			text: "[GIF omitted: model does not accept image/gif input]",
		})
		expect(userBlocks[2]).toEqual({
			type: "text",
			text: "[GIF omitted: model does not accept image/gif input]",
		})
		expect(userBlocks[3]).toEqual({
			type: "image_url",
			image_url: { url: "data:image/png;base64,iVBOR" },
		})

		expect((out[1] as any).tool_calls[0].function.arguments).toBe('{"command":"ls"}')
		expect((out[2] as any).toolResult).toBeUndefined()
	})

	it("applies model-aware temperature/top_p, strips exclusiveMinimum/Maximum, and computes initiator after normalization", () => {
		const gptBody = applyCodebuddyBodyDefaults(
			{ temperature: 1, messages: [{ role: "user", content: "hi" }] },
			{ cliVersion: "2.190.0", provider: "codebuddy-intl", model: "gpt-5.6-sol" },
		)
		expect(gptBody.temperature).toBeUndefined()

		const hyBody = applyCodebuddyBodyDefaults(
			{ messages: [{ role: "user", content: "hi" }] },
			{ cliVersion: "2.190.0", provider: "codebuddy-intl", model: "hy4-preview" },
		)
		expect(hyBody.temperature).toBe(0.9)
		expect(hyBody.top_p).toBe(1)

		const dsBody = applyCodebuddyBodyDefaults(
			{
				messages: [{ role: "user", content: "hi" }],
				tools: [
					{
						type: "function",
						function: {
							name: "Test",
							parameters: {
								$schema: "https://json-schema.org/draft/2020-12/schema",
								type: "object",
								properties: {
									count: { type: "number", exclusiveMinimum: 0, exclusiveMaximum: 10 },
								},
							},
						},
					},
				],
			},
			{ cliVersion: "2.190.0", provider: "codebuddy-intl", model: "deepseek-v4.1-flash" },
		)
		expect(dsBody.temperature).toBe(1)
		expect(dsBody.tools[0].function.parameters.$schema).toBeUndefined()
		expect(dsBody.tools[0].function.parameters.properties.count.exclusiveMinimum).toBeUndefined()
		expect(dsBody.tools[0].function.parameters.properties.count.exclusiveMaximum).toBeUndefined()

		// Trailing assistant prefill is stripped before applyCodebuddyBodyDefaults, so initiator="user"
		const exec = new CodeBuddyIntlExecutor()
		const transformed = exec.transformRequest(
			"deepseek-v4.1-flash",
			{
				messages: [
					{ role: "user", content: "hello" },
					{ role: "assistant", content: "prefill" },
				],
			},
			true,
			{},
		) as any
		expect(transformed.extra_vars.initiator).toBe("user")
		expect(transformed.extra_vars.interactionType).toBe("prompt")
	})

	it("gzips payloads >= 1024 bytes and skips small/relay/disabled payloads", () => {
		const large = JSON.stringify({ messages: [{ role: "user", content: "x".repeat(1500) }] })
		const headers: Record<string, string> = { "Content-Type": "application/json" }
		const encoded = encodeCodebuddyRequestBody(large, headers, null)
		expect(Buffer.isBuffer(encoded)).toBe(true)
		expect(headers["Content-Encoding"]).toBe("gzip")
		expect(gunzipSync(encoded as Buffer).toString("utf8")).toBe(large)

		const smallHeaders: Record<string, string> = {}
		expect(encodeCodebuddyRequestBody('{"a":1}', smallHeaders, null)).toBe('{"a":1}')
		expect(smallHeaders["Content-Encoding"]).toBeUndefined()

		const relayHeaders: Record<string, string> = {}
		expect(
			encodeCodebuddyRequestBody(large, relayHeaders, { relayUrl: "https://relay.example.com" }),
		).toBe(large)
		expect(relayHeaders["Content-Encoding"]).toBeUndefined()

		vi.stubEnv("CODEBUDDY_DISABLE_GZIP", "true")
		const disabledHeaders: Record<string, string> = {}
		expect(encodeCodebuddyRequestBody(large, disabledHeaders, null)).toBe(large)
		expect(disabledHeaders["Content-Encoding"]).toBeUndefined()
	})
})
