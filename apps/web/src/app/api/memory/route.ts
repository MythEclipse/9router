/**
 * Admin surface for the memory stage.
 *
 * The stage itself is automatic, but one shared bank needs three operator verbs
 * that no client should ever reach:
 *
 *   GET  /api/memory          — health of the Hindsight service + breaker state
 *   POST /api/memory/purge    — delete one principal's retained conversations
 *   POST /api/memory/reflect  — run reflect once and return its answer
 *
 * `reflect` lives here and nowhere else on purpose: it is an agentic loop with its
 * own multi-round tool calls and its own LLM, so it costs seconds and real money.
 * Per chat turn it would dominate latency; as an explicit call it is a tool.
 *
 * Purge is per principal rather than per bank because the bank is shared: deleting
 * the bank would delete every caller's memory, which is exactly the wrong blast
 * radius for "forget this user".
 *
 * Every route sits behind the dashboard auth gate (the `/api/*` deny-by-default
 * rule in `dashboardGuard.ts`), so no extra check is duplicated here.
 */

import { listOptedInKeys, setKeyOptIn } from "@9router/db/repos/memoryOptInRepo"
import type { MemorySettings } from "@9router/db/repos/settingsTypes"
import { NextResponse } from "next/server"
import { getCombos, getSettings, updateSettings } from "@/lib/localDb"
import { bankPath, resolveMemoryConfig } from "@/lib/memory/config"
import {
	deleteHindsight,
	getHindsight,
	hindsightBreakerState,
	patchHindsight,
	postHindsight,
} from "@/lib/memory/hindsightClient"
import {
	chatTag,
	legacyPrincipalTags,
	principalHash,
	principalTag,
	TAG_CHAT_PREFIX,
	TAG_HOST,
	TAG_KEY_PREFIX,
	TAG_LEGACY_CHAT_PREFIX,
	TAG_LEGACY_KEY_PREFIX,
} from "@/lib/memory/principal"

export const dynamic = "force-dynamic"

interface DocumentListResponse {
	items?: Array<{
		id?: string
		document_id?: string
		memory_unit_count?: number
		tags?: string[] | null
		document_metadata?: Record<string, unknown> | null
	}>
}

/**
 * Health + effective config, with the bearer token withheld.
 *
 * The probe runs with `skipBreaker` because it answers a different question than
 * the chat path does. Reading `/health` through the data-path breaker made this
 * route report `Unreachable` for a bank that was serving normally: the probe never
 * dialed, it just replayed the breaker's stale verdict from a recall that had
 * timed out. A reachability check that cannot reach the service is not a
 * reachability check.
 *
 * `breaker` is still returned, and it is still the chat path's state — the page
 * needs both facts separately, and conflating them is what produced a badge that
 * said the service was down when only its latency budget was wrong.
 */
export async function GET() {
	const settings = (await getSettings()) as Record<string, unknown>
	const config = resolveMemoryConfig({ settings })
	// Probed whenever a URL is configured, not only when the stage is "on": there
	// is no global switch any more, and an operator checking health before opting a
	// key in still needs an answer.
	const health = config.baseUrl
		? await getHindsight<{ status?: string; database?: string }>(
				{ baseUrl: config.baseUrl, apiKey: config.apiKey },
				"/health",
				{ timeoutMs: 2000, operation: "health", skipBreaker: true },
			)
		: null

	// Which combos opted in, so the page can render their switches without
	// re-deriving the rules. A combo entry exists for tuning alone, so "has a
	// memory block" and "memory is on for this combo" are different questions.
	//
	// The list is every combo the gateway actually has, not just the ones that
	// already carry a memory block. Reading only `comboStrategies` meant a combo
	// that had never been switched on did not appear at all — so the page offered
	// no switch for it, and the only way to enable memory for that combo was to
	// hand-edit the settings row. A missing entry now renders as "off", which is
	// what it is, and the first toggle creates the block.
	const strategies = (settings.comboStrategies ?? {}) as Record<string, unknown>
	const existing = await getCombos().catch(() => [])
	const comboNames = new Set<string>(Object.keys(strategies))
	for (const combo of existing) {
		if (combo?.name) comboNames.add(combo.name)
	}
	const combos = [...comboNames]
		.map((name) => {
			const block = (strategies[name] as { memory?: Record<string, unknown> } | undefined)?.memory
			return {
				name,
				memoryEnabled: block?.enabled === true,
				includeShared: block?.includeShared !== false,
			}
		})
		.sort((a, b) => a.name.localeCompare(b.name))

	// Whether the operator has actually configured this, as opposed to the
	// resolver falling back to its defaults. Every host keeps its own settings row,
	// so one host being configured says nothing about another — without this flag
	// the page renders "Bank 9router at http://localhost:8888" as if it were a
	// real choice rather than an unset default.
	const storedMemory = (settings.memory ?? null) as Record<string, unknown> | null
	const configured = Boolean(
		storedMemory && typeof storedMemory.baseUrl === "string" && storedMemory.baseUrl.trim(),
	)

	return NextResponse.json(
		{
			// Per-key enablement means there is no single on/off to report; the list of
			// opted-in keys is what answers "is it on, and for whom".
			optedInKeys: await listOptedInKeys(),
			combos,
			configured,
			baseUrl: config.baseUrl,
			bankId: config.bankId,
			recall: config.recall,
			retain: config.retain,
			includeShared: config.includeShared,
			sharedTags: config.sharedTags,
			retainTags: config.retainTags,
			recallBudget: config.recallBudget,
			recallMaxTokens: config.recallMaxTokens,
			timeoutMs: config.timeoutMs,
			retainContext: config.retainContext,
			retainLabels: config.retainLabels,
			observationScopes: config.observationScopes,
			// The token itself never leaves the server; the form only needs to know
			// whether one is set.
			apiKeyConfigured: Boolean(config.apiKey),
			reachable: Boolean(health),
			service: health,
			breaker: hindsightBreakerState(config.baseUrl),
		},
		{ headers: { "Cache-Control": "no-store" } },
	)
}

/**
 * Delete one principal's retained conversations.
 *
 * `apiKey` names whose memory to drop; omitting it purges the anonymous scope,
 * never the whole bank — a shared bank has no single "all of it" that a caller of
 * this route should be able to erase by accident.
 */
export async function POST(request: Request) {
	let body: Record<string, unknown>
	try {
		body = (await request.json()) as Record<string, unknown>
	} catch {
		return NextResponse.json({ error: "Invalid JSON body" }, { status: 400 })
	}

	const settings = (await getSettings()) as Record<string, unknown>
	const config = resolveMemoryConfig({ settings })
	// Admin verbs are gated on the *connection* being configured, not on the stage
	// being enabled: with per-key opt-in there is no global "enabled" to check, and
	// an operator must be able to opt a key in before any request can use memory.
	if (!config.baseUrl) {
		return NextResponse.json(
			{ error: "Memory stage has no Hindsight URL configured" },
			{ status: 400 },
		)
	}
	const endpoint = { baseUrl: config.baseUrl, apiKey: config.apiKey }
	const action = typeof body.action === "string" ? body.action : ""

	if (action === "opt-in" || action === "opt-out") {
		const keyId = typeof body.keyId === "string" ? body.keyId.trim() : ""
		if (!keyId) return NextResponse.json({ error: "keyId is required" }, { status: 400 })
		await setKeyOptIn(keyId, action === "opt-in")
		return NextResponse.json({ keyId, optedIn: action === "opt-in" })
	}

	// Per-combo switch. Written through the same settings row the routing strategy
	// reads, under `comboStrategies[<name>].memory`, so a combo that opts in carries
	// memory whatever key calls it. Turning it off removes only the `enabled` flag:
	// a combo may keep `includeShared`/budget tuning it will use again later.
	if (action === "combo-opt-in" || action === "combo-opt-out") {
		const comboName = typeof body.comboName === "string" ? body.comboName.trim() : ""
		if (!comboName) return NextResponse.json({ error: "comboName is required" }, { status: 400 })
		const strategies = ((settings.comboStrategies ?? {}) as Record<string, unknown>) ?? {}
		const current = (strategies[comboName] ?? {}) as Record<string, unknown>
		const currentMemory = (current.memory ?? {}) as Record<string, unknown>
		const nextMemory: Record<string, unknown> = { ...currentMemory }
		if (action === "combo-opt-in") nextMemory.enabled = true
		else delete nextMemory.enabled

		// An emptied block is dropped rather than written back as `memory: {}`: the
		// page reads "has a memory block" as "this combo is on the memory page", and
		// a leftover empty object would keep a switched-off combo listed forever.
		const nextEntry: Record<string, unknown> = { ...current }
		if (Object.keys(nextMemory).length > 0) nextEntry.memory = nextMemory
		else delete nextEntry.memory
		const nextStrategies: Record<string, unknown> = { ...strategies }
		if (Object.keys(nextEntry).length > 0) nextStrategies[comboName] = nextEntry
		else delete nextStrategies[comboName]

		await updateSettings({
			comboStrategies: nextStrategies,
		} as Parameters<typeof updateSettings>[0])
		return NextResponse.json({ comboName, memoryEnabled: action === "combo-opt-in" })
	}

	// Connection settings. Only the fields the form owns are written, so a
	// concurrent edit elsewhere in the settings row cannot be clobbered by a save
	// from this page.
	if (action === "save-config") {
		const patch = (body.config ?? {}) as Record<string, unknown>
		const current = config
		// Start from the resolved config so every required field has a value, then
		// apply only the fields this form owns. Building a partial object and casting
		// it would let a missing required field reach the settings row.
		const next: MemorySettings = {
			baseUrl: current.baseUrl,
			apiKey: current.apiKey,
			bankId: current.bankId,
			recall: current.recall,
			retain: current.retain,
			includeShared: current.includeShared,
			sharedTags: current.sharedTags,
			retainTags: current.retainTags,
			recallBudget: current.recallBudget,
			recallMaxTokens: current.recallMaxTokens,
			timeoutMs: current.timeoutMs,
			retainContext: current.retainContext,
			retainLabels: current.retainLabels,
			observationScopes: current.observationScopes,
		}
		for (const field of ["baseUrl", "bankId"] as const) {
			if (typeof patch[field] === "string") next[field] = (patch[field] as string).trim()
		}
		// An empty string means "leave the stored token alone" rather than "clear
		// it": the form cannot read the token back, so an unrelated save would
		// otherwise wipe it. A dedicated clear is a separate, explicit verb.
		if (typeof patch.apiKey === "string" && patch.apiKey.trim()) next.apiKey = patch.apiKey.trim()
		for (const field of ["recall", "retain", "includeShared"] as const) {
			if (typeof patch[field] === "boolean") next[field] = patch[field]
		}
		if (Array.isArray(patch.sharedTags))
			next.sharedTags = patch.sharedTags.filter((t) => typeof t === "string")
		if (Array.isArray(patch.retainTags))
			next.retainTags = patch.retainTags.filter((t) => typeof t === "string")
		if (
			patch.recallBudget === "low" ||
			patch.recallBudget === "mid" ||
			patch.recallBudget === "high"
		) {
			next.recallBudget = patch.recallBudget
		}
		for (const field of ["recallMaxTokens", "timeoutMs"] as const) {
			const value = Number(patch[field])
			if (Number.isFinite(value) && value > 0) next[field] = Math.trunc(value)
		}
		// Retain shaping. Each field is only written when the form sent a usable
		// value, so a partial save cannot blank a setting it did not mean to touch —
		// and a blank context falls back rather than storing an empty frame.
		if (typeof patch.retainContext === "string" && patch.retainContext.trim()) {
			next.retainContext = patch.retainContext.trim()
		}
		const labels = (patch.retainLabels ?? null) as Record<string, unknown> | null
		if (labels && typeof labels === "object") {
			const merged: Record<string, string> = { ...(current.retainLabels ?? {}) } as Record<
				string,
				string
			>
			for (const field of ["user", "assistant", "other"] as const) {
				if (typeof labels[field] === "string" && (labels[field] as string).trim()) {
					merged[field] = (labels[field] as string).trim()
				}
			}
			next.retainLabels = merged
		}
		if (patch.observationScopes !== undefined) {
			next.observationScopes = patch.observationScopes as string | string[][]
		}
		await updateSettings({ memory: next })
		return NextResponse.json({ saved: true })
	}

	if (action === "purge") {
		const principal = principalHash(typeof body.apiKey === "string" ? body.apiKey : "")
		const tags = [
			principalTag(typeof body.apiKey === "string" ? body.apiKey : ""),
			...legacyPrincipalTags(typeof body.apiKey === "string" ? body.apiKey : ""),
		]
		// Filtered by tag server-side rather than by matching a prefix on the ids we
		// happen to see: the tag is the same boundary recall uses, so what this
		// deletes is exactly what that principal could read. The legacy tag is
		// included so a purge also reaches documents written before the rename.
		const documents = new Map<string, number>()
		for (const tag of tags) {
			const listed = await getHindsight<DocumentListResponse>(
				endpoint,
				bankPath(config.bankId, `/documents?limit=200&tags=${encodeURIComponent(tag)}`),
				{ timeoutMs: 10_000, operation: "documents" },
			)
			for (const entry of listed?.items ?? []) {
				const documentId = entry.id ?? entry.document_id ?? ""
				if (documentId) documents.set(documentId, entry.memory_unit_count ?? 0)
			}
		}
		let deleted = 0
		for (const documentId of documents.keys()) {
			const response = await deleteHindsight(
				endpoint,
				bankPath(config.bankId, `/documents/${encodeURIComponent(documentId)}`),
				{ timeoutMs: 10_000, operation: "purge" },
			)
			if (response) deleted += 1
		}
		return NextResponse.json({ purged: deleted, matched: documents.size, tag: tags[0], principal })
	}

	/**
	 * Rewrite existing documents onto the current tag vocabulary.
	 *
	 * The rename from `principal:<32 hex>` / `session:<raw id>` to `key:<12 hex>` /
	 * `chat:<8 hex>` does not change what a caller can reach — recall ORs the legacy
	 * tag in — but it leaves an operator reading the bank by hand with two
	 * vocabularies and a raw session id in every tag. `PATCH` with
	 * `add_tags`/`remove_tags` does the swap without re-extracting anything, and
	 * `observation_scopes` is resent so the scope glob (`key:*`) matches the new tag.
	 *
	 * No secret is needed: both tags are prefixes of the same `sha256(key)` hex, so
	 * `key:<12>` is literally the first 12 characters of `principal:<32>`. The
	 * migration therefore derives the new tag from the document's own legacy tag,
	 * which is also why it can retag the whole bank in one pass. A document with no
	 * legacy tag is left alone — there is nothing to derive from, and inventing a
	 * key tag would move it into a scope no caller can reach.
	 *
	 * Bounded by `limit` so a large bank cannot turn one click into an unbounded
	 * loop.
	 */
	if (action === "migrate-tags") {
		const limit = Math.min(Number(body.limit) || 200, 500)
		const apiKey = typeof body.apiKey === "string" ? body.apiKey.trim() : ""
		// With a key, migrate that caller only; without one, every document this
		// gateway wrote — which is what an operator wants after a rename.
		const scoped = apiKey ? legacyPrincipalTags(apiKey)[0] : TAG_HOST
		const listed = await getHindsight<DocumentListResponse>(
			endpoint,
			bankPath(config.bankId, `/documents?limit=${limit}&tags=${encodeURIComponent(scoped)}`),
			{ timeoutMs: 15_000, operation: "documents" },
		)
		const documents = listed?.items ?? []
		const report = { scanned: documents.length, migrated: 0, skipped: 0, failed: 0 }
		for (const entry of documents) {
			const documentId = entry.id ?? entry.document_id ?? ""
			if (!documentId) continue
			const current = entry.tags ?? []
			const legacyKeyTag = current.find((tag) => tag.startsWith(TAG_LEGACY_KEY_PREFIX))
			// A document whose key tag cannot be derived is not migrated: dropping its
			// legacy tag without a replacement would make it unreachable for everyone.
			if (!legacyKeyTag) {
				report.skipped += 1
				continue
			}
			const keyTag = `${TAG_KEY_PREFIX}${legacyKeyTag.slice(TAG_LEGACY_KEY_PREFIX.length).slice(0, 12)}`
			const remove = current.filter(
				(tag) => tag.startsWith(TAG_LEGACY_KEY_PREFIX) || tag.startsWith(TAG_LEGACY_CHAT_PREFIX),
			)
			// The chat handle comes from the document's own `session_id` metadata, which
			// is where the raw id lives anyway — so the tag can be rebuilt exactly,
			// without keeping the raw id in the tag list.
			const sessionId = entry.document_metadata?.session_id
			const add: string[] = []
			if (!current.includes(TAG_HOST)) add.push(TAG_HOST)
			if (!current.includes(keyTag)) add.push(keyTag)
			if (typeof sessionId === "string" && sessionId.trim()) {
				const chat = chatTag(sessionId)
				if (!current.includes(chat)) add.push(chat)
			}
			if (remove.length === 0 && add.length === 0) {
				report.skipped += 1
				continue
			}
			const response = await patchHindsight(
				endpoint,
				bankPath(config.bankId, `/documents/${encodeURIComponent(documentId)}`),
				{
					...(remove.length > 0 ? { remove_tags: remove } : {}),
					...(add.length > 0 ? { add_tags: add } : {}),
					observation_scopes: config.observationScopes,
				},
				{ timeoutMs: 15_000, operation: "migrate-tags" },
			)
			if (response) report.migrated += 1
			else report.failed += 1
		}
		return NextResponse.json({
			...report,
			scoped,
			chatPrefix: TAG_CHAT_PREFIX,
			keyPrefix: TAG_KEY_PREFIX,
		})
	}

	if (action === "reflect") {
		const query = typeof body.query === "string" ? body.query.trim() : ""
		if (!query) return NextResponse.json({ error: "query is required" }, { status: 400 })
		const answer = await postHindsight<{ text?: string }>(
			endpoint,
			bankPath(config.bankId, "/reflect"),
			// `budget: "low"` is reflect's own default; a manual call may raise it.
			{ query, budget: body.budget === "mid" || body.budget === "high" ? body.budget : "low" },
			{ timeoutMs: 60_000, operation: "reflect" },
		)
		if (!answer) return NextResponse.json({ error: "Reflect failed or timed out" }, { status: 502 })
		return NextResponse.json({ text: answer.text ?? "" })
	}

	return NextResponse.json({ error: `Unknown action "${action}"` }, { status: 400 })
}
