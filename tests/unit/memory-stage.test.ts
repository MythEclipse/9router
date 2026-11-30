import { afterEach, describe, expect, it, vi } from "vitest"
import { resolveMemoryConfig } from "../../apps/web/src/lib/memory/config"
import {
	deleteHindsight,
	getHindsight,
	hindsightBreakerState,
	postHindsight,
	resetHindsightBreakers,
} from "../../apps/web/src/lib/memory/hindsightClient"
import {
	chatTag,
	legacyPrincipalTags,
	memoryDocumentId,
	principalHash,
	principalTag,
} from "../../apps/web/src/lib/memory/principal"
import {
	lastUserQuery,
	plainMessages,
	stripMemoryBlock,
	textOf,
} from "../../apps/web/src/lib/memory/transcript"

const ENDPOINT = { baseUrl: "http://hindsight.test:8888", apiKey: "tok" }

afterEach(() => {
	resetHindsightBreakers()
	vi.unstubAllGlobals()
	vi.useRealTimers()
})

describe("principal isolation", () => {
	it("derives the tag from a hash, never from the key itself", () => {
		const tag = principalTag("caller-key-alpha")
		expect(tag).toBe(`key:${principalHash("caller-key-alpha")}`)
		expect(tag).not.toContain("caller-key-alpha")
		// 12 hex chars: enough to separate callers, short enough to read in a
		// document view — the tag is what an operator browses the bank by.
		expect(principalHash("caller-key-alpha")).toMatch(/^[0-9a-f]{12}$/)
	})

	it("gives different keys different scopes and the same key a stable one", () => {
		expect(principalHash("key-a")).not.toBe(principalHash("key-b"))
		expect(principalHash("key-a")).toBe(principalHash("key-a"))
	})

	it("puts every keyless caller in one anonymous scope", () => {
		expect(principalHash(null)).toBe("anonymous")
		expect(principalHash("")).toBe("anonymous")
		expect(principalHash("   ")).toBe("anonymous")
	})

	it("scopes a document id by principal as well as session", () => {
		const shared = memoryDocumentId("session-1", "key-a")
		expect(shared).toMatch(/^chat-[0-9a-f]{12}-[0-9a-f]{24}$/)
		// Two callers presenting the same session id must not share a document:
		// append-mode retain would otherwise write into each other's transcript.
		expect(memoryDocumentId("session-1", "key-a")).not.toBe(memoryDocumentId("session-1", "key-b"))
	})

	it("keeps the raw session id out of the tag list", () => {
		const tag = chatTag("df92584d-49f4-42b3-8f33-3f411a6db5611795930657463")
		expect(tag).toMatch(/^chat:[0-9a-f]{8}$/)
		expect(tag).not.toContain("df92584d")
		// Two conversations must not collide, and one must be stable across turns.
		expect(chatTag("a")).not.toBe(chatTag("b"))
		expect(chatTag("a")).toBe(chatTag("a"))
	})

	it("still accepts the legacy tag so pre-rename history stays reachable", () => {
		// 32 hex, because that is what the previous build wrote; recall ORs it in
		// so a rename does not silently orphan a caller's older documents.
		expect(legacyPrincipalTags("key-a")[0]).toMatch(/^principal:[0-9a-f]{32}$/)
		expect(legacyPrincipalTags("")).toEqual([])
		expect(legacyPrincipalTags(null)).toEqual([])
	})
})

describe("transcript reading", () => {
	it("reads OpenAI chat messages", () => {
		const body = {
			messages: [
				{ role: "system", content: "be brief" },
				{ role: "user", content: "first question" },
				{ role: "assistant", content: "answer" },
				{ role: "user", content: "what did we decide?" },
			],
		}
		expect(plainMessages(body)).toHaveLength(4)
		expect(lastUserQuery(body)).toBe("what did we decide?")
	})

	it("reads Responses input and Claude content blocks", () => {
		expect(
			lastUserQuery({
				input: [{ role: "user", content: [{ type: "input_text", text: "from responses" }] }],
			}),
		).toBe("from responses")
		expect(
			lastUserQuery({
				messages: [{ role: "user", content: [{ type: "text", text: "from claude" }] }],
			}),
		).toBe("from claude")
	})

	it("reads Gemini contents and maps the model role to assistant", () => {
		const messages = plainMessages({
			contents: [
				{ role: "user", parts: [{ text: "gemini question" }] },
				{ role: "model", parts: [{ text: "gemini answer" }] },
			],
		})
		expect(messages.map((m) => m.role)).toEqual(["user", "assistant"])
	})

	it("truncates the query instead of sending a transcript", () => {
		const long = "x".repeat(5000)
		expect(lastUserQuery({ messages: [{ role: "user", content: long }] }).length).toBe(1000)
	})

	it("answers empty rather than throwing on an unknown shape", () => {
		expect(plainMessages(null)).toEqual([])
		expect(plainMessages({ something: "else" })).toEqual([])
		expect(lastUserQuery({})).toBe("")
		expect(textOf(undefined)).toBe("")
	})
})

describe("memory config: off by default, on per scope", () => {
	it("is off when nothing opted in — no global switch exists", () => {
		// A settings row with connection details but no opt-in runs nothing. There is
		// deliberately no `memory.enabled` here to fall back on.
		const config = resolveMemoryConfig({
			settings: { memory: { baseUrl: "http://h:8888", bankId: "shared" } },
		})
		expect(config.enabled).toBe(false)
	})

	it("does not read a global enabled flag even if one is present", () => {
		// Guards the migration: an old row that still carries `enabled: true` must not
		// switch the stage on for every caller of the gateway.
		const config = resolveMemoryConfig({
			settings: { memory: { enabled: true, baseUrl: "http://h:8888" } },
		})
		expect(config.enabled).toBe(false)
	})

	it("turns on for a key that opted in, even with no combo", () => {
		const config = resolveMemoryConfig({
			settings: { memory: { baseUrl: "http://h:8888", bankId: "shared" } },
			keyOptedIn: true,
		})
		expect(config.enabled).toBe(true)
		expect(config.bankId).toBe("shared")
	})

	it("turns on for a combo that opted in, even with no key opt-in", () => {
		const config = resolveMemoryConfig({
			settings: {
				memory: { bankId: "shared" },
				comboStrategies: { public: { memory: { enabled: true, includeShared: false } } },
			},
			comboName: "public",
		})
		expect(config.enabled).toBe(true)
		expect(config.includeShared).toBe(false)
	})

	it("leaves a different combo off", () => {
		const config = resolveMemoryConfig({
			settings: {
				comboStrategies: { public: { memory: { enabled: true } } },
			},
			comboName: "private",
		})
		expect(config.enabled).toBe(false)
	})

	it("lets a combo retune an enabled stage", () => {
		const config = resolveMemoryConfig({
			settings: {
				memory: { recallMaxTokens: 1200 },
				comboStrategies: { public: { memory: { enabled: true, recallMaxTokens: 300 } } },
			},
			comboName: "public",
		})
		expect(config.recallMaxTokens).toBe(300)
	})

	it("does not let a combo's knobs leak into a request it does not cover", () => {
		const config = resolveMemoryConfig({
			settings: {
				memory: { recallMaxTokens: 1200 },
				comboStrategies: { public: { memory: { enabled: true, recallMaxTokens: 300 } } },
			},
			comboName: "private",
			keyOptedIn: true,
		})
		expect(config.enabled).toBe(true)
		// The key opted in, but the combo block belongs to another combo.
		expect(config.recallMaxTokens).toBe(1200)
	})

	it("turns on for a trusted caller such as the dashboard", () => {
		const config = resolveMemoryConfig({ settings: {}, trustedCaller: true })
		expect(config.enabled).toBe(true)
	})
})

describe("retain shaping defaults", () => {
	it("writes Hermes' vocabulary out of the box", () => {
		const config = resolveMemoryConfig({ settings: {}, trustedCaller: true })
		// One shared bank is read by more than one writer, so the default must not
		// be a 9router-specific label: an extraction model that sees "Operator"
		// from this gateway and "User" from the agent produces two vocabularies.
		expect(config.retainLabels).toEqual({ user: "User", assistant: "Assistant", other: "Tool" })
		expect(config.retainContext).toContain("conversation")
	})

	it("consolidates a key's own sessions without merging keys", () => {
		const config = resolveMemoryConfig({ settings: {}, trustedCaller: true })
		// `shared` would write untagged observations that every reader sees, and the
		// server default `combined` would scope each observation to its exact tag set
		// — which includes `chat:<hash>`, so nothing would ever merge.
		expect(config.observationScopes).toEqual([["key:*"]])
	})

	it("accepts a keyword scope and the glob form", () => {
		expect(
			resolveMemoryConfig({
				settings: { memory: { observationScopes: "shared" } },
				trustedCaller: true,
			}).observationScopes,
		).toBe("shared")
		expect(
			resolveMemoryConfig({
				settings: { memory: { observationScopes: [["key:*", "topic:*"]] } },
				trustedCaller: true,
			}).observationScopes,
		).toEqual([["key:*", "topic:*"]])
	})

	it("drops a malformed scope instead of forwarding it", () => {
		// Hindsight answers a malformed scope with 422, and a 422 on retain fails
		// open as "no memory" — a stage that looks healthy and stores nothing.
		const config = resolveMemoryConfig({
			settings: { memory: { observationScopes: "nonsense" } },
			trustedCaller: true,
		})
		expect(config.observationScopes).toEqual([["key:*"]])
	})

	it("falls back when the stored context is blank", () => {
		// A blank frame is worse than the default: the extractor gets no context at
		// all, which is the failure the field exists to fix.
		const config = resolveMemoryConfig({
			settings: { memory: { retainContext: "   " } },
			trustedCaller: true,
		})
		expect(config.retainContext).toContain("conversation")
	})

	it("keeps a default label when the stored one is blank", () => {
		const config = resolveMemoryConfig({
			settings: { memory: { retainLabels: { user: "  ", assistant: "Model" } } },
			trustedCaller: true,
		})
		// A blank label writes ": text", which is the exact failure the label exists
		// to prevent: the extractor cannot attribute the fact to anyone.
		expect(config.retainLabels).toEqual({ user: "User", assistant: "Model", other: "Tool" })
	})
})

describe("recall output must not be retained back into the bank", () => {
	// Recall injects <memory>…</memory> into the body and retain reads that same
	// body, so an unstripped block is written back on every turn. Measured on a
	// live document: 5,875 chars, nearly all of it the block, for a two-turn chat.
	const block = [
		"<memory>",
		"The following notes were recalled from a persistent memory store.",
		"",
		"- [world] The user deploys 9router via CI on push to master.",
		"</memory>",
	].join("\n")

	it("strips an injected block but keeps the caller's own words", () => {
		const text = `system (2026-11-19T10:34:57Z): ${block}\nuser (2026-11-19T10:34:57Z): halo`
		const clean = stripMemoryBlock(text)
		expect(clean).not.toContain("<memory>")
		expect(clean).not.toContain("deploys 9router via CI")
		expect(clean).toContain("halo")
	})

	it("strips a block that was cut off mid-stream", () => {
		// An aborted request can leave the closing tag missing; the text after it
		// never existed, so dropping the tail is the whole fix.
		const clean = stripMemoryBlock(`system: <memory>\n- [world] partial fact`)
		expect(clean).toBe("system:")
	})

	it("leaves ordinary text untouched", () => {
		expect(stripMemoryBlock("just a normal message")).toBe("just a normal message")
		expect(stripMemoryBlock("")).toBe("")
	})

	it("plainMessages drops the block before retain can read it", () => {
		const messages = plainMessages({
			messages: [
				{ role: "system", content: block },
				{ role: "user", content: "pertanyaan saya" },
			],
		})
		// The system turn was nothing but memory: it disappears entirely rather than
		// being retained as an empty line.
		expect(messages).toHaveLength(1)
		expect(messages[0]).toEqual({ role: "user", text: "pertanyaan saya" })
	})
})

describe("dashboard switches keep what they do not own", () => {
	it("turning a combo off removes only the enabled flag", () => {
		// A combo may carry includeShared/budget tuning it will use again; a toggle
		// that dropped the whole block would silently lose it.
		const settings = {
			comboStrategies: {
				public: { memory: { enabled: true, includeShared: false, recallMaxTokens: 300 } },
			},
		}
		const strategies = settings.comboStrategies
		const current = strategies.public as Record<string, unknown>
		const nextMemory = { ...((current.memory ?? {}) as Record<string, unknown>) }
		delete nextMemory.enabled

		expect(nextMemory).toEqual({ includeShared: false, recallMaxTokens: 300 })
		// And with `enabled` gone the combo resolves off again.
		const config = resolveMemoryConfig({
			settings: {
				comboStrategies: { public: { ...current, memory: nextMemory } },
			},
			comboName: "public",
		})
		expect(config.enabled).toBe(false)
	})

	it("keeps the stored token when the form submits a blank one", () => {
		// The dashboard cannot read the token back, so an unrelated save would
		// otherwise clear it — the same trap the OIDC secret has.
		const patch: Record<string, unknown> = { apiKey: "", bankId: "shared" }
		const next: Record<string, unknown> = { apiKey: "secret", bankId: "old" }
		if (typeof patch.apiKey === "string" && patch.apiKey.trim()) next.apiKey = patch.apiKey
		if (typeof patch.bankId === "string") next.bankId = patch.bankId
		expect(next.apiKey).toBe("secret")
		expect(next.bankId).toBe("shared")
	})
})

describe("a global switch is a kill switch, not a default", () => {
	// The bug this guards: Retain was turned off on the memory page, the switch
	// read "off", and the bank kept filling. Both flags resolved from `tuned` —
	// the global block with the combo's block spread over it — so a combo carrying
	// `retain: true` put the stage back on under an operator who had turned it off.

	it("keeps retain off when a combo tries to turn it back on", () => {
		const config = resolveMemoryConfig({
			settings: {
				memory: { baseUrl: "http://h:8888", retain: false },
				comboStrategies: { text: { memory: { enabled: true, retain: true } } },
			},
			comboName: "text",
		})
		// The combo may still enable the stage and tune it; it may not re-arm a
		// half the operator switched off.
		expect(config.enabled).toBe(true)
		expect(config.retain).toBe(false)
	})

	it("keeps recall off when a combo tries to turn it back on", () => {
		expect(
			resolveMemoryConfig({
				settings: {
					memory: { baseUrl: "http://h:8888", recall: false },
					comboStrategies: { text: { memory: { enabled: true, recall: true } } },
				},
				comboName: "text",
			}).recall,
		).toBe(false)
	})

	it("still lets a combo turn a flag off for its own callers", () => {
		// Downward is the only direction a narrow scope has: it can be quieter than
		// the global setting, never louder.
		const config = resolveMemoryConfig({
			settings: {
				memory: { baseUrl: "http://h:8888", retain: true },
				comboStrategies: { quiet: { memory: { enabled: true, retain: false } } },
			},
			comboName: "quiet",
		})
		expect(config.enabled).toBe(true)
		expect(config.retain).toBe(false)
	})

	it("leaves the defaults alone when the global block says nothing", () => {
		const config = resolveMemoryConfig({
			settings: { memory: { baseUrl: "http://h:8888" } },
			keyOptedIn: true,
		})
		expect(config.retain).toBe(true)
		expect(config.recall).toBe(true)
	})
})

describe("hindsight client fail-open contract", () => {
	it("returns null on a non-2xx answer instead of throwing", async () => {
		vi.stubGlobal(
			"fetch",
			vi.fn(async () => new Response("nope", { status: 500 })),
		)
		const result = await postHindsight(ENDPOINT, "/v1/x", {}, { operation: "recall" })
		expect(result).toBeNull()
	})

	it("returns null on a network error", async () => {
		vi.stubGlobal(
			"fetch",
			vi.fn(async () => {
				throw new Error("ECONNREFUSED")
			}),
		)
		expect(await getHindsight(ENDPOINT, "/health", { operation: "health" })).toBeNull()
	})

	it("returns null when the deadline passes", async () => {
		vi.useFakeTimers()
		vi.stubGlobal(
			"fetch",
			vi.fn(
				(_url: string, init: { signal?: AbortSignal }) =>
					new Promise((_resolve, reject) => {
						init.signal?.addEventListener("abort", () => reject(new Error("aborted")))
					}),
			),
		)
		const pending = postHindsight(ENDPOINT, "/v1/x", {}, { operation: "recall", timeoutMs: 50 })
		await vi.advanceTimersByTimeAsync(60)
		expect(await pending).toBeNull()
	})

	it("parses a JSON body on success, and treats an empty 204 as success", async () => {
		vi.stubGlobal(
			"fetch",
			vi.fn(async () => new Response(JSON.stringify({ results: [] }), { status: 200 })),
		)
		expect(await postHindsight(ENDPOINT, "/v1/x", {}, { operation: "recall" })).toEqual({
			results: [],
		})

		vi.stubGlobal(
			"fetch",
			vi.fn(async () => new Response(null, { status: 204 })),
		)
		// A delete that succeeded must not read as a failure just because it has no body.
		expect(await deleteHindsight(ENDPOINT, "/v1/doc", { operation: "purge" })).toBe(true)
	})

	it("opens the breaker after repeated failures and stops calling out", async () => {
		const fetchSpy = vi.fn(async () => new Response("down", { status: 503 }))
		vi.stubGlobal("fetch", fetchSpy)
		for (let attempt = 0; attempt < 3; attempt += 1) {
			await postHindsight(ENDPOINT, "/v1/x", {}, { operation: "recall" })
		}
		expect(hindsightBreakerState(ENDPOINT.baseUrl).open).toBe(true)
		const callsBefore = fetchSpy.mock.calls.length

		// The fourth call must not pay the timeout: a dead dependency cannot add its
		// latency to every request.
		expect(await postHindsight(ENDPOINT, "/v1/x", {}, { operation: "recall" })).toBeNull()
		expect(fetchSpy.mock.calls.length).toBe(callsBefore)
	})

	it("closes the breaker again after a success", async () => {
		vi.stubGlobal(
			"fetch",
			vi.fn(async () => new Response("down", { status: 503 })),
		)
		for (let attempt = 0; attempt < 3; attempt += 1) {
			await postHindsight(ENDPOINT, "/v1/x", {}, { operation: "recall" })
		}
		vi.stubGlobal(
			"fetch",
			vi.fn(async () => new Response(JSON.stringify({ ok: true }), { status: 200 })),
		)
		// One probe is allowed through once the cooldown lapses.
		vi.useFakeTimers()
		await vi.advanceTimersByTimeAsync(31_000)
		await postHindsight(ENDPOINT, "/v1/x", {}, { operation: "recall" })
		expect(hindsightBreakerState(ENDPOINT.baseUrl).open).toBe(false)
	})
})

/**
 * The breaker must describe the *service*, not this caller's request, and it must
 * not be able to see the data path's verdict when asked about reachability.
 *
 * These four cases pin the incident where an 800 ms deadline against a ~2.5 s bank
 * opened the breaker and the dashboard then reported `Unreachable` for a service
 * answering `/health` in 3 ms.
 */
describe("breaker counts service failures only", () => {
	it("does not open on a 4xx — the service answered, the request was wrong", async () => {
		vi.stubGlobal(
			"fetch",
			vi.fn(async () => new Response("bad tag filter", { status: 400 })),
		)
		for (let attempt = 0; attempt < 5; attempt += 1) {
			await postHindsight(ENDPOINT, "/v1/x", {}, { operation: "recall" })
		}
		// Five malformed requests say nothing about the service being up, so the
		// breaker stays closed and the next caller still gets a real attempt.
		const state = hindsightBreakerState(ENDPOINT.baseUrl)
		expect(state.open).toBe(false)
		expect(state.failures).toBe(0)
	})

	it("does not open when the caller disconnects mid-flight", async () => {
		vi.stubGlobal(
			"fetch",
			vi.fn(
				(_url: string, init: { signal?: AbortSignal }) =>
					new Promise((_resolve, reject) => {
						init.signal?.addEventListener("abort", () => reject(new Error("aborted")))
					}),
			),
		)
		// A browser tab closing is not the bank being down. Three of them used to
		// open the breaker for every other caller.
		for (let attempt = 0; attempt < 3; attempt += 1) {
			const controller = new AbortController()
			const pending = postHindsight(
				ENDPOINT,
				"/v1/x",
				{},
				{
					operation: "recall",
					signal: controller.signal,
				},
			)
			controller.abort()
			expect(await pending).toBeNull()
		}
		expect(hindsightBreakerState(ENDPOINT.baseUrl).open).toBe(false)
	})

	it("records why it opened, so the badge can name a cause", async () => {
		vi.stubGlobal(
			"fetch",
			vi.fn(async () => new Response("down", { status: 503 })),
		)
		for (let attempt = 0; attempt < 3; attempt += 1) {
			await postHindsight(ENDPOINT, "/v1/x", {}, { operation: "recall" })
		}
		const state = hindsightBreakerState(ENDPOINT.baseUrl)
		expect(state.open).toBe(true)
		expect(state.lastReason).toBe("HTTP 503")
		expect(state.lastFailureAt).toBeGreaterThan(0)
	})

	it("a skipBreaker probe still dials while the breaker is open", async () => {
		const fetchSpy = vi.fn(async () => new Response("down", { status: 503 }))
		vi.stubGlobal("fetch", fetchSpy)
		for (let attempt = 0; attempt < 3; attempt += 1) {
			await postHindsight(ENDPOINT, "/v1/x", {}, { operation: "recall" })
		}
		expect(hindsightBreakerState(ENDPOINT.baseUrl).open).toBe(true)

		// The admin health probe. It must reach the wire — a reachability check
		// that short-circuits on a latency verdict cannot observe reachability,
		// which is exactly how the dashboard came to say `Unreachable` for a bank
		// that was answering normally.
		const callsBefore = fetchSpy.mock.calls.length
		vi.stubGlobal(
			"fetch",
			vi.fn(async () => new Response(JSON.stringify({ status: "ok" }), { status: 200 })),
		)
		const health = await getHindsight<{ status: string }>(ENDPOINT, "/health", {
			operation: "health",
			timeoutMs: 2000,
			skipBreaker: true,
		})
		expect(health).toEqual({ status: "ok" })
		expect(fetchSpy.mock.calls.length).toBe(callsBefore)
	})

	it("a skipBreaker probe does not open the breaker for the chat path", async () => {
		vi.stubGlobal(
			"fetch",
			vi.fn(async () => new Response("down", { status: 503 })),
		)
		// Three admin page loads against a dead service must not be what stops
		// user traffic from trying.
		for (let attempt = 0; attempt < 4; attempt += 1) {
			await getHindsight(ENDPOINT, "/health", { operation: "health", skipBreaker: true })
		}
		expect(hindsightBreakerState(ENDPOINT.baseUrl).open).toBe(false)
	})
})

describe("the default deadline is a bound, not a latency target", () => {
	it("defaults to a value above a real bank's recall p99", () => {
		// A recall against a cross-encoder-reranked bank measures ~2.5 s at p50 and
		// ~14 s at eight-way concurrency. A sub-second default timed out on every
		// call against a healthy service; this pins the floor.
		const config = resolveMemoryConfig({
			settings: { memory: { baseUrl: "http://h:8888", bankId: "shared" } },
			keyOptedIn: true,
		})
		expect(config.timeoutMs).toBeGreaterThanOrEqual(10_000)
	})

	it("still honours an explicit operator override", () => {
		// The fix must not hard-code the value: an operator with a slow bank has to
		// be able to raise it, and one with a fast local bank to lower it.
		const config = resolveMemoryConfig({
			settings: { memory: { baseUrl: "http://h:8888", timeoutMs: 3000 } },
			keyOptedIn: true,
		})
		expect(config.timeoutMs).toBe(3000)
	})
})
