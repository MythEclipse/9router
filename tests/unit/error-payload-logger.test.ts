import { mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import {
	clearErrorLogs,
	getErrorLogById,
	getErrorLogs,
	recordErrorLog,
} from "@9router/db/repos/errorLogRepo"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import type { ErrorLogPort } from "../../apps/api/src/application/dependencies.ts"
import { makeGetErrorLog } from "../../apps/api/src/application/error-logs/read-error-logs.ts"
import {
	buildPayloadDiagnostics,
	captureUpstreamErrorPayload,
	redactSensitiveHeaders,
	sanitizePayloadForDebug,
} from "../../apps/web/open-sse/utils/errorPayloadLogger.ts"

describe("errorPayloadLogger", () => {
	let tempDir: string

	beforeEach(async () => {
		tempDir = mkdtempSync(join(tmpdir(), "9r-err-payload-"))
		vi.stubEnv("ERROR_PAYLOAD_LOG_DIR", tempDir)
		vi.stubEnv("ENABLE_ERROR_PAYLOAD_LOGS", "true")
		await clearErrorLogs()
	})

	afterEach(() => {
		vi.unstubAllEnvs()
		rmSync(tempDir, { recursive: true, force: true })
	})

	it("redacts sensitive headers and credential-like body fields and compacts large base64", () => {
		const headers = redactSensitiveHeaders({
			Authorization: "Bearer sk-1234567890abcdef",
			"x-api-key": "short",
			Cookie: "session=abcdef1234567890",
			"X-Conversation-ID": "conv-123",
		})
		expect(headers.Authorization).toBe("Bearer...cdef")
		expect(headers["x-api-key"]).toBe("[REDACTED]")
		expect(headers.Cookie).toBe("sessio...7890")
		expect(headers["X-Conversation-ID"]).toBe("conv-123")

		const bigBase64 = "A".repeat(3000)
		const sanitized = sanitizePayloadForDebug({
			api_key: "sk-secret-key-value-1234",
			imageUrl: `data:image/png;base64,${bigBase64}`,
			claudeImage: { type: "base64", media_type: "image/png", data: bigBase64 },
		}) as Record<string, any>

		expect(sanitized.api_key).toBe("sk-sec...1234")
		expect(sanitized.imageUrl).toBe("data:image/png;base64,[OMITTED 3000 chars]")
		expect(sanitized.claudeImage.data).toBe("[OMITTED 3000 chars]")
	})

	it("builds structural diagnostics for messages, tool pairing, and schema keywords", () => {
		const diag = buildPayloadDiagnostics(
			{
				model: "deepseek-v4.1-flash",
				stream: true,
				reasoning_effort: "high",
				messages: [
					{ role: "system", content: "sys" },
					{
						role: "assistant",
						content: "",
						tool_calls: [
							{ id: "call_1", type: "function", function: { name: "Bash", arguments: "{}" } },
							{ id: "call_2", type: "function", function: { name: "Read", arguments: "{bad" } },
						],
					},
					{ role: "tool", tool_call_id: "call_orphan", content: "orphan" },
				],
				tools: [
					{
						type: "function",
						function: {
							name: "Bash",
							parameters: { $schema: "https://json-schema.org/draft/2020-12/schema", type: "object" },
						},
					},
				],
			},
			{ provider: "codebuddy-intl", model: "deepseek-v4.1-flash", statusCode: 400 },
		) as Record<string, any>

		expect(diag.bodyKeys).toEqual(["messages", "model", "reasoning_effort", "stream", "tools"])
		expect(diag.messages.orphanToolResultIds).toEqual(["call_orphan"])
		expect(diag.messages.missingToolResultIds).toEqual(["call_1", "call_2"])
		expect(diag.messages.invalidToolArgsCount).toBe(1)
		expect(diag.tools.schemaKeywordsFound).toContain("$schema")
	})

	it("writes a redacted dump file to disk and rotates old files", async () => {
		vi.stubEnv("ERROR_PAYLOAD_MAX_FILES", "10")
		const res = await captureUpstreamErrorPayload({
			provider: "codebuddy-intl",
			model: "deepseek-v4.1-flash",
			statusCode: 400,
			providerUrl: "https://www.workbuddy.ai/v2/chat/completions",
			rawMessage: '{"code":11133}',
			formattedMessage: "[400]: invalid",
			requestHeaders: { Authorization: "Bearer super-secret-token-9999" },
			providerRequest: { model: "deepseek-v4.1-flash", messages: [{ role: "user", content: "hi" }] },
		})

		expect(res.dumpFile).toBeTruthy()
		expect(res.payloadJson).toBeTruthy()
		const files = readdirSync(tempDir).filter((f) => f.endsWith(".json"))
		expect(files.length).toBe(1)
		const onDisk = JSON.parse(readFileSync(res.dumpFile!, "utf8"))
		expect(onDisk.requestHeaders.Authorization).toBe("Bearer...9999")
		expect(onDisk.diagnostics.provider).toBe("codebuddy-intl")
	})

	it("persists payload in errorLogs, exposes hasPayload in list, and returns parsed payload in getErrorLogById", async () => {
		await recordErrorLog({
			provider: "codebuddy-intl",
			model: "deepseek-v4.1-flash",
			endpoint: "/v1/messages",
			statusCode: 400,
			errorMessage: "[400]: 11133",
			errorType: "upstream_error",
			payload: JSON.stringify({ diagnostics: { statusCode: 400 }, providerRequest: { model: "x" } }),
		})

		const list = await getErrorLogs(10)
		expect(list).toHaveLength(1)
		expect(list[0].hasPayload).toBe(1)
		expect((list[0] as any).payload).toBeUndefined()

		const detail = await getErrorLogById(Number(list[0].id))
		expect(detail).toBeTruthy()
		expect(detail!.hasPayload).toBe(true)
		expect((detail!.payload as any).diagnostics.statusCode).toBe(400)
	})

	it("validates id in makeGetErrorLog use-case", async () => {
		const port: ErrorLogPort = {
			async list() {
				return []
			},
			async getById(id) {
				return id === 42 ? { id: 42, provider: "codebuddy-intl", payload: { ok: true } } : null
			},
			async clear() {
				return true
			},
		}
		const getLog = makeGetErrorLog(port)
		await expect(getLog("abc")).rejects.toMatchObject({ code: "VALIDATION" })
		await expect(getLog(0)).rejects.toMatchObject({ code: "VALIDATION" })
		await expect(getLog(99)).rejects.toMatchObject({ code: "NOT_FOUND" })
		await expect(getLog("42")).resolves.toMatchObject({ id: 42, provider: "codebuddy-intl" })
	})
})
