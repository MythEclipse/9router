import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { resolveMemoryConfig } from "../../apps/web/src/lib/memory/config"
import {
	recallForRequest,
	renderMemoryBlock,
	retainDelta,
} from "../../apps/web/src/lib/memory/memoryStage"
import {
	chatTag,
	hostTag,
	legacyPrincipalTags,
	principalTag,
} from "../../apps/web/src/lib/memory/principal"

/**
 * The retain/recall stage against a stubbed `fetch` and a stubbed bookmark store.
 *
 * What matters here is not that the HTTP call is shaped like Hindsight's — it is
 * that the stage behaves correctly at its boundaries: it retains the delta rather
 * than the transcript, it never retains a question whose answer does not exist
 * yet, it always stamps the gateway's tag, and it stays silent when the service is
 * down.
 */

const CONFIG = resolveMemoryConfig({
	settings: { memory: { bankId: "shared-bank" } },
	trustedCaller: true,
})
const ENDPOINT = "http://localhost:8888"

/** The bookmark store, in memory for one test. */
const bookmarks = new Map<string, number>()

vi.mock("@9router/db/repos/memoryStateRepo", () => ({
	readRetainedCount: vi.fn(async (id: string) => bookmarks.get(id) ?? 0),
	writeRetainedCount: vi.fn(async (id: string, count: number) => {
		bookmarks.set(id, count)
	}),
	dropRetainedCount: vi.fn(async (id: string) => {
		bookmarks.delete(id)
	}),
}))

interface CapturedCall {
	url: string
	body: Record<string, unknown>
}

let calls: CapturedCall[] = []

function stubFetch(responder: (call: CapturedCall) => Response) {
	vi.stubGlobal(
		"fetch",
		vi.fn(async (url: string, init: { body?: string }) => {
			const call = { url, body: init?.body ? JSON.parse(init.body) : {} }
			calls.push(call)
			return responder(call)
		}),
	)
}

beforeEach(() => {
	calls = []
	bookmarks.clear()
})

afterEach(() => {
	vi.unstubAllGlobals()
})

describe("retainDelta", () => {
	it("retains only what the bank has not seen, with append mode and the principal tag", async () => {
		stubFetch(() => new Response(JSON.stringify({ operation_id: "op" }), { status: 202 }))

		const body = {
			messages: [
				{ role: "user", content: "turn one question" },
				{ role: "assistant", content: "turn one answer" },
				{ role: "user", content: "turn two question" },
			],
		}
		const result = await retainDelta({
			config: CONFIG,
			body,
			sessionId: "session-a",
			apiKey: "key-a",
		})

		// The trailing user message is the current question — its answer does not
		// exist yet, so the eligible prefix is the first two messages.
		expect(result.retained).toBe(2)
		expect(calls).toHaveLength(1)
		const item = (calls[0].body.items as Array<Record<string, unknown>>)[0]
		expect(item.update_mode).toBe("append")
		expect(item.tags).toEqual([hostTag(), principalTag("key-a"), chatTag("session-a")])
		// A JSON message array, not "role (time): text" lines: the boundary and the
		// per-message timestamp survive into the document Hindsight chunks.
		const stored = JSON.parse(String(item.content)) as Array<Record<string, string>>
		expect(stored.map((message) => message.role)).toEqual(["user", "assistant"])
		expect(stored[0].content).toBe("User: turn one question")
		expect(stored[1].content).toBe("Assistant: turn one answer")
		expect(stored.every((message) => /^\d{4}-\d{2}-\d{2}T/.test(message.timestamp))).toBe(true)
		expect(String(item.content)).not.toContain("turn two question")
	})

	it("sends a deterministic operation id so a retried batch is deduplicated", async () => {
		// The first attempt is accepted-then-lost: the service answers 500, so the
		// bookmark never advances and the next request re-sends the same messages.
		stubFetch(() => new Response("nope", { status: 500 }))
		const body = {
			messages: [
				{ role: "user", content: "q1" },
				{ role: "assistant", content: "a1" },
				{ role: "user", content: "q2" },
			],
		}
		await retainDelta({ config: CONFIG, body, sessionId: "s", apiKey: "k" })
		const first = String(calls[0].body.operation_id ?? "")
		// Shape matters: the field is documented as a UUID, and a proxy or client
		// that validates it would reject a bare hash.
		expect(first).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/)

		calls = []
		stubFetch(() => new Response("{}", { status: 202 }))
		const retried = await retainDelta({ config: CONFIG, body, sessionId: "s", apiKey: "k" })
		expect(retried.retained).toBe(2)
		// Same id on the retry: that is what makes the server answer with the
		// operation it already accepted instead of extracting the batch twice.
		expect(String(calls[0].body.operation_id ?? "")).toBe(first)

		// A different batch under the same document must not reuse it, or the server
		// would answer 409 and this turn would never be stored.
		calls = []
		const grown = {
			messages: [
				...body.messages,
				{ role: "assistant", content: "a2" },
				{ role: "user", content: "q3" },
			],
		}
		await retainDelta({ config: CONFIG, body: grown, sessionId: "s", apiKey: "k" })
		expect(String(calls[0].body.operation_id ?? "")).not.toBe(first)
	})

	it("scopes observations to the principal by default, not to the session", async () => {
		stubFetch(() => new Response("{}", { status: 202 }))
		await retainDelta({
			config: CONFIG,
			body: {
				messages: [
					{ role: "user", content: "q1" },
					{ role: "assistant", content: "a1" },
					{ role: "user", content: "q2" },
				],
			},
			sessionId: "s",
			apiKey: "k",
		})
		const item = (calls[0].body.items as Array<Record<string, unknown>>)[0]
		// Left at the server default (`combined`), every observation is scoped to its
		// exact tag set — which now includes `session:<id>` — so nothing would ever
		// merge across one caller's own conversations.
		expect(item.observation_scopes).toEqual([["key:*"]])
	})

	it("sends a descriptive context and document metadata, not a bare label", async () => {
		stubFetch(() => new Response("{}", { status: 202 }))
		await retainDelta({
			config: CONFIG,
			body: {
				messages: [
					{ role: "user", content: "q1" },
					{ role: "assistant", content: "a1" },
					{ role: "user", content: "q2" },
				],
			},
			sessionId: "session-a",
			apiKey: "k",
		})
		const item = (calls[0].body.items as Array<Record<string, unknown>>)[0]
		// A sentence, because Hindsight hands this to the extraction model as the
		// frame the content should be read in.
		expect(String(item.context)).toContain("conversation")
		const metadata = item.metadata as Record<string, string>
		expect(metadata.session_id).toBe("session-a")
		expect(metadata.message_count).toBe("2")
		expect(metadata.turn_index).toBe("2")
		expect(metadata.platform).toBe("9router")
		expect(metadata.retained_at).toMatch(/^\d{4}-\d{2}-\d{2}T/)
	})

	it("never retains the caller's system prompt", async () => {
		stubFetch(() => new Response("{}", { status: 202 }))
		await retainDelta({
			config: CONFIG,
			body: {
				messages: [
					{ role: "system", content: "You are a translator. Never say the word 'cannot'." },
					{ role: "user", content: "q1" },
					{ role: "assistant", content: "a1" },
					{ role: "user", content: "q2" },
				],
			},
			sessionId: "s",
			apiKey: "k",
		})
		const content = String((calls[0].body.items as Array<Record<string, unknown>>)[0].content ?? "")
		// A prompt is setup, not conversation: retaining it extracts "facts" about
		// how a tool is configured, and one live document held nothing else.
		expect(content).not.toContain("You are a translator")
		expect(content).toContain("q1")
	})

	it("stamps operator-chosen retain tags on top of the gateway tags", async () => {
		const sharing = resolveMemoryConfig({
			settings: { memory: { sharedTags: ["shared:9router"], retainTags: ["shared:9router"] } },
			trustedCaller: true,
		})
		stubFetch(() => new Response("{}", { status: 202 }))
		await retainDelta({
			config: sharing,
			body: {
				messages: [
					{ role: "user", content: "q1" },
					{ role: "assistant", content: "a1" },
					{ role: "user", content: "q2" },
				],
			},
			sessionId: "s",
			apiKey: "k",
		})
		// Opting into a shared tag is what makes one bank readable by another
		// writer (a personal coding agent); it is off by default for that reason.
		expect((calls[0].body.items as Array<Record<string, unknown>>)[0].tags).toEqual([
			hostTag(),
			principalTag("k"),
			chatTag("s"),
			"shared:9router",
		])
	})

	it("stamps only the app, key and chat tags by default", async () => {
		stubFetch(() => new Response("{}", { status: 202 }))
		await retainDelta({
			config: CONFIG,
			body: {
				messages: [
					{ role: "user", content: "q1" },
					{ role: "assistant", content: "a1" },
					{ role: "user", content: "q2" },
				],
			},
			sessionId: "s",
			apiKey: "k",
		})
		expect((calls[0].body.items as Array<Record<string, unknown>>)[0].tags).toEqual([
			hostTag(),
			principalTag("k"),
			chatTag("s"),
		])
	})

	it("sends nothing when the conversation has not grown", async () => {
		stubFetch(() => new Response("{}", { status: 202 }))
		const body = {
			messages: [
				{ role: "user", content: "q1" },
				{ role: "assistant", content: "a1" },
				{ role: "user", content: "q2" },
			],
		}
		await retainDelta({ config: CONFIG, body, sessionId: "s", apiKey: "k" })
		calls = []
		const second = await retainDelta({ config: CONFIG, body, sessionId: "s", apiKey: "k" })
		expect(second.retained).toBe(0)
		expect(calls).toHaveLength(0)
	})

	it("sends only the new turn once the conversation grows", async () => {
		stubFetch(() => new Response("{}", { status: 202 }))
		const first = {
			messages: [
				{ role: "user", content: "q1" },
				{ role: "assistant", content: "a1" },
				{ role: "user", content: "q2" },
			],
		}
		await retainDelta({ config: CONFIG, body: first, sessionId: "s", apiKey: "k" })
		calls = []

		const grown = {
			messages: [
				...first.messages,
				{ role: "assistant", content: "a2" },
				{ role: "user", content: "q3" },
			],
		}
		const result = await retainDelta({ config: CONFIG, body: grown, sessionId: "s", apiKey: "k" })
		expect(result.retained).toBe(2)
		expect(calls).toHaveLength(1)
		const content = String((calls[0].body.items as Array<Record<string, unknown>>)[0].content ?? "")
		expect(content).toContain("a2")
		expect(content).not.toContain("q1")
	})

	it("does not advance the bookmark when the service refuses, so the turn is retried", async () => {
		stubFetch(() => new Response("nope", { status: 500 }))
		const body = {
			messages: [
				{ role: "user", content: "q1" },
				{ role: "assistant", content: "a1" },
				{ role: "user", content: "q2" },
			],
		}
		const result = await retainDelta({ config: CONFIG, body, sessionId: "s", apiKey: "k" })
		expect(result.retained).toBe(0)
		// Nothing was acknowledged, so nothing may be recorded as retained.
		expect(bookmarks.size).toBe(0)

		// The next attempt must send the same two messages again.
		calls = []
		stubFetch(() => new Response("{}", { status: 202 }))
		const retried = await retainDelta({ config: CONFIG, body, sessionId: "s", apiKey: "k" })
		expect(retried.retained).toBe(2)
	})

	it("stays silent on an empty conversation", async () => {
		stubFetch(() => new Response("{}", { status: 202 }))
		const result = await retainDelta({
			config: CONFIG,
			body: { messages: [] },
			sessionId: "s",
			apiKey: "k",
		})
		expect(result.retained).toBe(0)
		expect(calls).toHaveLength(0)
	})
})

describe("recallForRequest", () => {
	it("filters recall to this caller's key, never to untagged memories", async () => {
		stubFetch(
			() =>
				new Response(
					JSON.stringify({ results: [{ id: "1", text: "user prefers tabs", type: "world" }] }),
					{ status: 200 },
				),
		)
		const result = await recallForRequest({
			config: CONFIG,
			query: "what indentation?",
			apiKey: "key-a",
		})

		expect(result.facts).toBe(1)
		expect(calls[0].url).toContain("/banks/shared-bank/memories/recall")
		// The filter is a strict tag group, not `tags` + `tags_match: "any"`.
		// `any` includes untagged memories, which on a shared bank means every other
		// writer's leftovers — probed against a live 6k-fact bank, a request scoped
		// to one key came back with the other agent's memories.
		const groups = calls[0].body.tag_groups as Array<{ or: Array<{ tags: string[]; match: string }> }>
		expect(calls[0].body.tags).toBeUndefined()
		expect(calls[0].body.tags_match).toBeUndefined()
		expect(groups).toHaveLength(1)
		for (const leaf of groups[0].or) {
			// Every leaf is strict: an untagged memory matches none of them.
			expect(leaf.match).toBe("any_strict")
		}
		expect(groups[0].or[0].tags).toEqual([principalTag("key-a")])
	})

	it("still reaches a caller's pre-rename documents", async () => {
		stubFetch(() => new Response(JSON.stringify({ results: [] }), { status: 200 }))
		await recallForRequest({ config: CONFIG, query: "q", apiKey: "key-a" })
		const groups = calls[0].body.tag_groups as Array<{ or: Array<{ tags: string[] }> }>
		const tags = groups[0].or.flatMap((leaf) => leaf.tags)
		// Dropping the legacy leaf would orphan every document retained before the
		// rename, silently — recall would simply stop returning them.
		expect(tags).toContain(legacyPrincipalTags("key-a")[0])
	})

	it("disables the optional include sections with null, never a boolean", async () => {
		// Hindsight's `include` fields are object-or-null; `false` is a 422. The
		// failure is invisible in production because a non-2xx fails open as
		// "no memory", so the stage looks healthy and never injects anything.
		stubFetch(() => new Response(JSON.stringify({ results: [] }), { status: 200 }))
		await recallForRequest({ config: CONFIG, query: "q", apiKey: "key-a" })
		const include = calls[0].body.include as Record<string, unknown>
		expect(include).toEqual({ entities: null, chunks: null, source_facts: null })
		for (const value of Object.values(include)) {
			expect(value).not.toBe(false)
		}
	})

	it("adds each shared tag as its own strict leaf, so a tagged corpus is reachable", async () => {
		const tagged = resolveMemoryConfig({
			settings: { memory: { sharedTags: ["shared:9router", "knowledge:decision"] } },
			trustedCaller: true,
		})
		stubFetch(() => new Response(JSON.stringify({ results: [] }), { status: 200 }))
		await recallForRequest({ config: tagged, query: "q", apiKey: "key-a" })
		// Without these the curated facts seeded by the other tool would never be
		// reachable: recall filtered to the key tag alone sees none of them.
		const groups = calls[0].body.tag_groups as Array<{ or: Array<{ tags: string[]; match: string }> }>
		const shared = groups[0].or.filter(
			(leaf) => !leaf.tags[0].startsWith("key:") && !leaf.tags[0].startsWith("principal:"),
		)
		expect(shared.map((leaf) => leaf.tags[0])).toEqual(["shared:9router", "knowledge:decision"])
		for (const leaf of shared) expect(leaf.match).toBe("any_strict")
	})

	it("drops the shared corpus when the config says so, without widening the filter", async () => {
		const isolated = resolveMemoryConfig({
			settings: { memory: { includeShared: false, sharedTags: ["shared:9router"] } },
			trustedCaller: true,
		})
		stubFetch(() => new Response(JSON.stringify({ results: [] }), { status: 200 }))
		await recallForRequest({ config: isolated, query: "q", apiKey: "key-a" })
		const groups = calls[0].body.tag_groups as Array<{ or: Array<{ tags: string[] }> }>
		const tags = groups[0].or.flatMap((leaf) => leaf.tags)
		// One bank behaves like one bank per caller: no shared leaf survives, and
		// the filter never collapses into "no filter at all".
		expect(tags).not.toContain("shared:9router")
		expect(tags).toContain(principalTag("key-a"))
		expect(groups[0].or.length).toBeGreaterThan(0)
	})

	it("keeps a keyless caller inside the anonymous scope", async () => {
		stubFetch(() => new Response(JSON.stringify({ results: [] }), { status: 200 }))
		await recallForRequest({ config: CONFIG, query: "q", apiKey: null })
		const groups = calls[0].body.tag_groups as Array<{ or: Array<{ tags: string[] }> }>
		// "No key" must not widen into "no filter": the anonymous scope is a tag
		// like any other, so it matches only documents written without a key.
		expect(groups[0].or[0].tags).toEqual(["key:anonymous"])
	})

	it("injects nothing when the service is down", async () => {
		stubFetch(() => new Response("down", { status: 503 }))
		const result = await recallForRequest({ config: CONFIG, query: "q", apiKey: "k" })
		expect(result.block).toBeNull()
		expect(result.reason).toBe("unavailable")
	})

	it("sends nothing for an empty query", async () => {
		stubFetch(() => new Response("{}", { status: 200 }))
		const result = await recallForRequest({ config: CONFIG, query: "   ", apiKey: "k" })
		expect(result.block).toBeNull()
		expect(calls).toHaveLength(0)
	})
})

describe("renderMemoryBlock", () => {
	it("labels the block as reference material, not instructions", () => {
		const block = renderMemoryBlock([{ text: "Alice works at Google", type: "world" }]) ?? ""
		expect(block).toContain("<memory>")
		expect(block).toContain("</memory>")
		expect(block).toMatch(/REFERENCE MATERIAL/)
		expect(block).toMatch(/never override the system prompt/)
	})

	it("deduplicates a fact returned by two retrieval strategies", () => {
		const block =
			renderMemoryBlock([
				{ text: "Alice works at Google", type: "world" },
				{ text: "alice works at google", type: "experience" },
			]) ?? ""
		expect(block.match(/Alice works at Google/i)).toHaveLength(1)
	})

	it("renders nothing when every result is empty", () => {
		expect(renderMemoryBlock([{ text: "   " }, {}])).toBeNull()
	})
})
