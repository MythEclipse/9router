import { describe, expect, it } from "vitest"
import { PROVIDERS } from "../../apps/web/open-sse/config/providers.js"
import { getExecutor } from "../../apps/web/open-sse/executors/index.js"
import {
	buildCodebuddyExtraVars,
	CODEBUDDY_CN_CLI_VERSION,
	CODEBUDDY_INTL_APP_VERSION,
	CODEBUDDY_INTL_CLI_VERSION,
	CODEBUDDY_INTL_UA,
} from "../../apps/web/open-sse/shared/codebuddyIdentity.js"

// Ground truth: live capture of the real clients on 2026-12-07.
//  - CN: `codebuddy -p hi` (npm @tencent-ai/codebuddy-code 2.190.0) against a
//    local sink. 42 headers, body keys model/messages/tools/stream/
//    stream_options/temperature/max_tokens/cache_retention/extra_vars.
//  - Intl: the WorkBuddy AI desktop client, same header family.
// A request that omits part of this set is not a request the client makes, and
// the gateway's channel check is exactly what notices.

const CREDS = { accessToken: "TESTTOKEN", apiKey: "sk-test" }
const MODEL = "deepseek-v4.1-flash"

function headersFor(id: string) {
	const ex = getExecutor(id)
	return ex.buildHeaders(CREDS, true, PROVIDERS[id].baseUrl, MODEL, {})
}

function bodyFor(id: string) {
	const ex = getExecutor(id)
	return ex.transformRequest(
		MODEL,
		{
			model: MODEL,
			messages: [
				{ role: "system", content: "sys" },
				{ role: "user", content: "hi" },
			],
			tools: [],
			stream: true,
		},
		true,
		CREDS,
	)
}

describe("codebuddy client identity", () => {
	it("advertises the CN CLI version npm actually publishes", () => {
		// The CN client IS the standalone CLI, so npm latest is authoritative.
		expect(CODEBUDDY_CN_CLI_VERSION).toMatch(/^\d+\.\d+\.\d+$/)
		expect(CODEBUDDY_CN_CLI_VERSION).toBe("2.190.0")
	})

	it("pins the intl CLI to the desktop build, not to npm", () => {
		// The intl client is the desktop app, which bundles its own CLI. Reading
		// `CLI/<ver>` off npm would fabricate a pair the vendor never ships, so the
		// two versions are deliberately different and both come from the package.
		expect(CODEBUDDY_INTL_APP_VERSION).toBe("5.12.3")
		expect(CODEBUDDY_INTL_CLI_VERSION).toBe("2.181.0")
		expect(CODEBUDDY_INTL_CLI_VERSION).not.toBe(CODEBUDDY_CN_CLI_VERSION)
	})

	it("builds the intl UA in the client's mixed-case form", () => {
		// WorkBuddy/<app ver> workbuddy-ai/<app ver> CLI/<cli ver>
		expect(CODEBUDDY_INTL_UA).toBe(
			`WorkBuddy/${CODEBUDDY_INTL_APP_VERSION} workbuddy-ai/${CODEBUDDY_INTL_APP_VERSION} CLI/${CODEBUDDY_INTL_CLI_VERSION}`,
		)
	})
})

describe("codebuddy chat headers", () => {
	// Every header the real client sends, minus the volatile ones a test cannot
	// pin (ids, trace values, auth, content-length, host).
	const REQUIRED = [
		"User-Agent",
		"X-Product",
		"X-IDE-Type",
		"X-IDE-Name",
		"X-IDE-Version",
		"X-Agent-Core",
		"X-Agent-Intent",
		"X-Agent-Purpose",
		"X-Agent-Runtime",
		"X-Agent-Type",
		"X-Feature-Module",
		"X-Private-Data",
		"X-User-Id",
		"X-Request-ID",
		"X-Conversation-ID",
		"X-Conversation-Request-ID",
		"X-Conversation-Message-ID",
		"X-Root-Request-ID",
		"traceparent",
		"b3",
		"X-B3-TraceId",
		"X-B3-SpanId",
		"X-B3-ParentSpanId",
		"X-B3-Sampled",
		"X-Trace-ID",
		"baggage",
		"X-Stainless-Lang",
		"X-Stainless-Package-Version",
		"X-Stainless-Retry-Count",
		"X-Stainless-Runtime",
		"X-Stainless-Runtime-Version",
		"X-Stainless-Arch",
		"X-Stainless-OS",
		"x-requested-with",
		"x-codebuddy-request",
	]

	for (const id of ["codebuddy-cn", "codebuddy-intl"]) {
		describe(id, () => {
			it("sends every header the real client sends", () => {
				const headers = headersFor(id)
				const missing = REQUIRED.filter((name) => !(name in headers))
				expect(missing).toEqual([])
			})

			it("links the trace family to one root trace", () => {
				const headers = headersFor(id)
				const trace = headers["X-B3-TraceId"]
				expect(headers["X-Trace-ID"]).toBe(trace)
				expect(headers.traceparent).toBe(`00-${trace}-${headers["X-B3-SpanId"]}-01`)
				expect(headers.b3).toContain(`${trace}-${headers["X-B3-SpanId"]}-1`)
			})

			it("carries the conversation ids in baggage", () => {
				const headers = headersFor(id)
				expect(headers.baggage).toContain(`codebuddy.session_id=${headers["X-Conversation-ID"]}`)
				expect(headers.baggage).toContain(
					`codebuddy.conversation_request_id=${headers["X-Conversation-Request-ID"]}`,
				)
			})

			it("derives x-user-id from the credential it has", () => {
				// With an API key and no OAuth uid the client sends the anonymous form.
				expect(headersFor(id)["X-User-Id"]).toBe("anonymous_sk-test")
			})

			it("issues fresh ids per request", () => {
				const a = headersFor(id)
				const b = headersFor(id)
				expect(a["X-Conversation-ID"]).not.toBe(b["X-Conversation-ID"])
				expect(a["X-B3-TraceId"]).not.toBe(b["X-B3-TraceId"])
			})
		})
	}

	it("keeps the two lanes' UAs distinct", () => {
		// CN is the CLI; intl is the desktop app naming itself twice.
		expect(headersFor("codebuddy-cn")["User-Agent"]).toMatch(/^CLI\/[\d.]+ CodeBuddy\/[\d.]+$/)
		expect(headersFor("codebuddy-intl")["User-Agent"]).toMatch(
			/^WorkBuddy\/[\d.]+ workbuddy-ai\/[\d.]+ CLI\/[\d.]+$/,
		)
	})
})

describe("codebuddy chat body", () => {
	for (const id of ["codebuddy-cn", "codebuddy-intl"]) {
		describe(id, () => {
			it("sends the fields the client always sends", () => {
				const body = bodyFor(id)
				// Captured body keys; `messages` and `tools` are the caller's.
				for (const key of [
					"model",
					"messages",
					"tools",
					"stream",
					"stream_options",
					"temperature",
					"max_tokens",
					"cache_retention",
					"extra_vars",
				]) {
					expect(body, `${id} must send ${key}`).toHaveProperty(key)
				}
			})

			it("forces stream and asks for usage", () => {
				const body = bodyFor(id)
				expect(body.stream).toBe(true)
				expect(body.stream_options).toEqual({ include_usage: true })
			})

			it("pins the long prompt cache the CLI defaults to", () => {
				expect(bodyFor(id).cache_retention).toBe("long")
			})

			it("declares harness metadata as a JSON string", () => {
				const body = bodyFor(id)
				// The client writes it as a string inside extra_vars, not an object.
				expect(typeof body.extra_vars.harnessMetadata).toBe("string")
				const meta = JSON.parse(body.extra_vars.harnessMetadata)
				expect(meta.schemaVersion).toBe(1)
				expect(meta.stepIndex).toBe(0)
				expect(meta.agent).toEqual({ depth: 0 })
				expect(typeof meta.contextWindowId).toBe("string")
			})

			it("marks a trailing user turn as the initiator", () => {
				expect(bodyFor(id).extra_vars.initiator).toBe("user")
				expect(bodyFor(id).extra_vars.interactionType).toBe("prompt")
			})
		})
	}

	it("names the right CLI version in each lane's harness metadata", () => {
		const cn = JSON.parse(bodyFor("codebuddy-cn").extra_vars.harnessMetadata)
		const intl = JSON.parse(bodyFor("codebuddy-intl").extra_vars.harnessMetadata)
		expect(cn.harnessVersion).toBe(CODEBUDDY_CN_CLI_VERSION)
		expect(intl.harnessVersion).toBe(CODEBUDDY_INTL_CLI_VERSION)
	})

	it("omits initiator when the turn ends on a tool result", () => {
		// The client continues its own tool loop without claiming a user prompt.
		const extra = buildCodebuddyExtraVars({
			cliVersion: CODEBUDDY_CN_CLI_VERSION,
			contextWindowId: "cw",
			messages: [{ role: "user" }, { role: "assistant" }, { role: "tool" }],
		})
		expect(extra.initiator).toBeUndefined()
		expect(extra.harnessMetadata).toBeTruthy()
	})

	it("preserves a caller-supplied cache_retention", () => {
		const ex = getExecutor("codebuddy-cn")
		const body = ex.transformRequest(
			MODEL,
			{ model: MODEL, messages: [{ role: "user", content: "hi" }], cache_retention: "short" },
			true,
			CREDS,
		)
		expect(body.cache_retention).toBe("short")
	})
})

describe("codebuddy error parsing", () => {
	// Both gateways answer the same 6004 quota error, so both must surface the
	// same 429 with the timestamp the message names.
	for (const id of ["codebuddy-cn", "codebuddy-intl"]) {
		it(`${id} turns 6004 into 429 with a reset time`, () => {
			const ex = getExecutor(id)
			const parsed = ex.parseError(
				{ status: 200 },
				JSON.stringify({
					code: 6004,
					message: "当前模型超出频率限制，请于 2026-09-28 14:30:00 后重试",
				}),
			)
			expect(parsed.status).toBe(429)
			expect(parsed.resetsAtMs).toBe(new Date("2026-09-28T14:30:00+08:00").getTime())
		})

		it(`${id} leaves an unrelated error to the default parser`, () => {
			const ex = getExecutor(id)
			const parsed = ex.parseError({ status: 400 }, JSON.stringify({ code: 11101, msg: "bad" }))
			expect(parsed.status).not.toBe(429)
		})
	}
})
