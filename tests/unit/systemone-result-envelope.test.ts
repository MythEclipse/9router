import { afterEach, describe, expect, it, vi } from "vitest"
import { handleSystemoneCore } from "../../apps/web/open-sse/handlers/systemoneCore.js"

const answers = { is_urgent: { type: "noul", noul: 0.9477 } }
const usage = { input_tokens: 162, output_tokens: 0 }

async function call(
	provider: string,
	model: string,
	upstreamBody: unknown,
	credentials: Record<string, unknown> = {},
) {
	vi.stubGlobal(
		"fetch",
		vi.fn(async () => new Response(JSON.stringify(upstreamBody), { status: 200 })),
	)
	const result = await handleSystemoneCore({
		body: { state: "s", questions: { is_urgent: { type: "noul", instructions: "i" } } },
		modelInfo: { provider, model },
		credentials,
		log: undefined,
	})
	expect(result.success).toBe(true)
	return { result, json: await result.response.json() }
}

// Cloudflare's /ai/run wraps every answer as { result, success, errors, messages },
// so a System One client saw no top-level `answers` and usage was never recorded.
describe("handleSystemoneCore response envelope", () => {
	afterEach(() => vi.unstubAllGlobals())

	it("unwraps Cloudflare's { result } envelope", async () => {
		const { result, json } = await call(
			"cloudflare-ai",
			"@cf/cloudflare/clef-flash",
			{ result: { model: "clef-flash", answers, usage }, success: true, errors: [], messages: [] },
			{ apiKey: "k", providerSpecificData: { accountId: "acc" } },
		)

		expect(json).toEqual({ model: "clef-flash", answers, usage })
		expect("usage" in result ? result.usage : undefined).toEqual({
			prompt_tokens: 162,
			completion_tokens: 0,
		})
	})

	it("forwards an already unwrapped System One body untouched", async () => {
		const body = { model: "jev-1.13-free", answers, usage }
		const { json } = await call("opencode", "jev-1.13-free", body, { apiKey: "k" })

		expect(json).toEqual(body)
	})
})
