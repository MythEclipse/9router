/**
 * Resolving the memory stage's configuration.
 *
 * **Nothing here is enabled globally.** The global `memory` block is connection
 * settings only — where Hindsight is, which bank, what budget — and it carries no
 * `enabled` flag. Turning the stage on is a per-scope decision, made in one of two
 * places:
 *
 *   - a **per-key opt-in**, stored in `kv` scope `memoryOptIn` and keyed by the
 *     key's id (see `memoryOptInRepo`). This is the default way: one key gets
 *     memory, every other key on the gateway does not.
 *   - `comboStrategies[<name>].memory.enabled`, for a combo that should always
 *     carry memory regardless of which key calls it.
 *
 * The reason for the split is blast radius. A global switch turns memory on for
 * every caller at once — including a public combo, where "retain" means one
 * caller's conversation becomes readable context for the next. A per-key or
 * per-combo switch makes enabling it an explicit act with a named owner, and
 * anything unnamed stays off.
 *
 * Both scopes share the same connection settings; they decide *whether* the stage
 * runs, and the narrowest scope that asked for it has the last word on tuning.
 */

export type RecallBudget = "low" | "mid" | "high"

import { TAG_HOST } from "./principal"

export interface MemoryConfig {
	enabled: boolean
	baseUrl: string
	/** Bearer token for the Hindsight deployment. Never logged, never returned. */
	apiKey: string
	/** The one bank every principal shares. */
	bankId: string
	recall: boolean
	retain: boolean
	/**
	 * Whether recall also reaches the bank's shared corpus — the curated knowledge
	 * an admin or a scheduled job wrote, tagged with `sharedTags`.
	 *
	 * This is NOT "include untagged memories". Untagged is not a curated corpus in a
	 * shared bank: it is whatever another writer (a personal agent, a scheduled job)
	 * left behind, and including it hands one tenant's memory to another. Probed
	 * against the deployment: `tags_match: "any"` returned every untagged fact in a
	 * 6k-fact bank that a 9router caller had no business reading. The filter is now
	 * built from strict tag leaves (`tag_groups`), so untagged facts are never
	 * reachable — not by a flag, by construction.
	 */
	includeShared: boolean
	/**
	 * Extra tags OR'd into every recall, each as its own strict leaf, for a bank
	 * whose shared corpus is tagged (`host:omarchy`, `knowledge:decision`).
	 *
	 * Read-side only: the gateway never writes these, so a caller cannot reach
	 * another principal's write scope by naming one. A tag that also appears in
	 * `retainTags` is different — that publishes this gateway's own chats to every
	 * reader of the tag, which the `retainTags` note below covers.
	 */
	sharedTags: string[]
	/**
	 * Tags stamped on every retain, in addition to the app tag, the key tag and the
	 * chat tag.
	 *
	 * Empty by default, and it should stay empty for a bank that serves a public
	 * combo. These tags are readable by every caller that lists them in
	 * `sharedTags`, so stamping one on retain publishes that conversation to all of
	 * them — a public caller's chat becomes another public caller's memory. Set it
	 * only when the bank has a single trusted writer (e.g. sharing one bank with a
	 * personal coding agent, where the "other caller" is you).
	 */
	retainTags: string[]
	recallBudget: RecallBudget
	recallMaxTokens: number
	/**
	 * Per-call deadline for recall and retain, in milliseconds.
	 *
	 * This is a *bound on a healthy call*, not a latency target — it exists so a
	 * wedged backend cannot hold a chat request open, and it must therefore sit
	 * above the backend's own p99. A bank with a cross-encoder reranker answers a
	 * recall in ~2.5 s at p50 and ~14 s at eight-way concurrency, so anything
	 * sub-second times out on every call against a working service and opens the
	 * breaker on it. See `DEFAULT_TIMEOUT_MS` in `hindsightClient.ts`.
	 */
	timeoutMs: number
	/**
	 * The frame Hindsight's extraction model reads the transcript in.
	 *
	 * A sentence, not a label. "chat turn" told the extractor nothing about who
	 * was speaking or what the material was, so it produced facts with no
	 * provenance; Hermes writes a sentence here and so should this.
	 */
	retainContext: string
	/** Role labels written in front of every retained message. */
	retainLabels: RetainLabels
	/**
	 * How Hindsight consolidates observations across documents.
	 *
	 * The server default (`combined`) scopes each observation to its exact tag
	 * set — which, once every retain carries a `chat:` tag, means nothing ever
	 * merges and recall returns the same fact ten times. The default here is a
	 * `key:*` glob: one caller's sessions consolidate together, and no other
	 * caller's do. Verified against the deployment — two sessions of one key merged
	 * into a single `key:`-tagged observation while a second key's identical fact
	 * stayed separate. `shared` is offered for a bank whose only writer is trusted;
	 * it writes untagged observations that every reader sees, so it is never the
	 * default.
	 */
	observationScopes: ObservationScopes
}

/** A named scope keyword, or the glob list form (`[["key:*"]]`). */
export type ObservationScopes = "combined" | "per_tag" | "shared" | string[][]

export interface RetainLabels {
	user: string
	assistant: string
	other: string
}

/** Hermes' vocabulary, so one shared bank reads the same from either writer. */
export const DEFAULT_RETAIN_LABELS: RetainLabels = {
	user: "User",
	assistant: "Assistant",
	other: "Tool",
}

/**
 * Scoped by caller rather than by the whole tag set.
 *
 * `[["key:*"]]` is a glob over the memory's own tags: every one of this caller's
 * sessions consolidates into the same observation scope, and no other caller's
 * does. Verified against the deployment — with `shared`, one caller's observations
 * came back untagged to every reader; with this, they stay tagged and stay
 * separated. The glob names the `key:` namespace, so it keeps working whatever the
 * hash behind it is.
 */
export const DEFAULT_OBSERVATION_SCOPES: ObservationScopes = [["key:*"]]

export const DEFAULT_RETAIN_CONTEXT =
	"conversation between a caller of the 9router gateway and the model the gateway routed to"

const DEFAULTS: MemoryConfig = {
	enabled: false,
	baseUrl: "http://localhost:8888",
	apiKey: "",
	bankId: "9router",
	recall: true,
	retain: true,
	includeShared: true,
	// The bank this gateway shares with the rest of the fleet is tagged by host, so
	// the default corpus is its own host tag rather than empty: an empty default
	// means "read nothing shared", which silently hides the curated knowledge an
	// operator seeded. It stays read-side only — `retainTags` is what would publish
	// this gateway's chats, and that stays empty.
	sharedTags: [TAG_HOST],
	retainTags: [],
	recallBudget: "mid",
	recallMaxTokens: 1200,
	timeoutMs: 10_000,
	retainContext: DEFAULT_RETAIN_CONTEXT,
	retainLabels: DEFAULT_RETAIN_LABELS,
	observationScopes: DEFAULT_OBSERVATION_SCOPES,
}

function asRecord(value: unknown): Record<string, unknown> | undefined {
	return value && typeof value === "object" ? (value as Record<string, unknown>) : undefined
}

function asBoolean(value: unknown, fallback: boolean): boolean {
	return typeof value === "boolean" ? value : fallback
}

function asPositiveInt(value: unknown, fallback: number): number {
	const parsed = typeof value === "number" ? value : Number(value)
	return Number.isFinite(parsed) && parsed > 0 ? Math.trunc(parsed) : fallback
}

function asBudget(value: unknown, fallback: RecallBudget): RecallBudget {
	return value === "low" || value === "mid" || value === "high" ? value : fallback
}

function asString(value: unknown, fallback: string): string {
	return typeof value === "string" ? value.trim() : fallback
}

/** A tag list, trimmed, without empties or duplicates. */
function asTags(value: unknown): string[] {
	if (!Array.isArray(value)) return []
	const seen = new Set<string>()
	for (const entry of value) {
		if (typeof entry !== "string") continue
		const tag = entry.trim()
		if (tag) seen.add(tag)
	}
	return [...seen]
}

/**
 * Role labels, each falling back independently.
 *
 * A blank label is worse than the default: `": text"` gives the extraction model
 * no speaker at all, which is the failure the label exists to prevent.
 */
function asLabels(value: unknown, fallback: RetainLabels): RetainLabels {
	const record = asRecord(value)
	if (!record) return fallback
	const pick = (field: keyof RetainLabels) =>
		asString(record[field], fallback[field]) || fallback[field]
	return { user: pick("user"), assistant: pick("assistant"), other: pick("other") }
}

const SCOPE_KEYWORDS = ["combined", "per_tag", "shared"] as const
type ScopeKeyword = (typeof SCOPE_KEYWORDS)[number]

function isScopeKeyword(value: string): value is ScopeKeyword {
	return (SCOPE_KEYWORDS as readonly string[]).includes(value)
}

/**
 * A consolidation scope: a keyword, or a list of tag-glob lists.
 *
 * Only the two shapes the API accepts get through. An unrecognised value is
 * dropped to the default rather than forwarded, because Hindsight answers a
 * malformed `observation_scopes` with a 422 — and a 422 on retain fails open as
 * "memory is off", which looks exactly like a healthy stage that remembers
 * nothing.
 */
function asObservationScopes(value: unknown, fallback: ObservationScopes): ObservationScopes {
	if (typeof value === "string") {
		const keyword = value.trim()
		return isScopeKeyword(keyword) ? keyword : fallback
	}
	if (!Array.isArray(value)) return fallback
	const groups: string[][] = []
	for (const group of value) {
		if (!Array.isArray(group)) return fallback
		const tags = group.filter((tag): tag is string => typeof tag === "string" && tag.trim() !== "")
		if (tags.length === 0) return fallback
		groups.push(tags.map((tag) => tag.trim()))
	}
	return groups.length > 0 ? groups : fallback
}

export interface MemoryConfigInput {
	/** The settings row (`getSettings()`), or a partial stand-in. */
	settings: Record<string, unknown> | null | undefined
	/** The resolved combo entry name, when the request routes as one. */
	comboName?: string | null
	/**
	 * Whether the calling API key opted in (`memoryOptInRepo.isKeyOptedIn`).
	 *
	 * A key that opted in runs the stage even when no combo asks for it; that is the
	 * point of a per-key switch. Default false — an unknown or keyless caller gets no
	 * memory unless a combo it reaches explicitly enables it.
	 */
	keyOptedIn?: boolean
	/**
	 * Whether the caller may run the stage without opting in.
	 *
	 * Only for the dashboard/admin path and local single-user mode, where there is
	 * no third party whose conversation could leak into another's context. Passed
	 * explicitly rather than inferred from "no API key", because "no key" is also
	 * what a misconfigured public caller looks like.
	 */
	trustedCaller?: boolean
}

/**
 * Fold the connection settings, the per-combo block and the per-key opt-in into
 * one config for this request.
 *
 * Enablement is the OR of the scope decisions; the last word on tuning goes to the
 * narrowest scope that asked for the stage, so a combo's block beats the global
 * connection settings.
 */
export function resolveMemoryConfig(input: MemoryConfigInput): MemoryConfig {
	const { settings, comboName, keyOptedIn, trustedCaller } = input
	const global = asRecord(settings?.memory)
	const perCombo = comboName
		? asRecord(asRecord(settings?.comboStrategies)?.[comboName])?.memory
		: undefined
	const override = asRecord(perCombo) ?? {}

	const comboEnabled = asBoolean(override.enabled, false)
	const enabled = comboEnabled || keyOptedIn === true || trustedCaller === true
	// A scope that did not enable the stage contributes no tuning either: applying a
	// combo's knobs to a request the combo does not cover would tune a stage nobody
	// asked to run.
	const tuned = enabled ? { ...(global ?? {}), ...override } : (global ?? {})

	/*
	 * Retain and recall are a kill switch, so the global value wins downward.
	 *
	 * Both were resolved from `tuned`, which is the global block with the combo's
	 * block spread over it — so a combo carrying `retain: true` silently overrode an
	 * operator who had turned Retain off on the memory page. The switch read "off"
	 * in the UI while the bank kept filling, and the only way to find out was to
	 * watch the tag counts. "Off here" has to mean off everywhere below it; a scope
	 * may opt *in* to the stage, never back into a half an operator switched off.
	 *
	 * A missing global value still falls back to the default, so an unconfigured
	 * host behaves as before.
	 */
	const globalRetain = asBoolean(global?.retain, DEFAULTS.retain)
	const globalRecall = asBoolean(global?.recall, DEFAULTS.recall)
	const retain = globalRetain && asBoolean(tuned.retain, DEFAULTS.retain)
	const recall = globalRecall && asBoolean(tuned.recall, DEFAULTS.recall)

	return {
		enabled,
		baseUrl: asString(tuned.baseUrl, DEFAULTS.baseUrl),
		apiKey: asString(tuned.apiKey, DEFAULTS.apiKey),
		bankId: asString(tuned.bankId, DEFAULTS.bankId),
		recall,
		retain,
		includeShared: asBoolean(tuned.includeShared, DEFAULTS.includeShared),
		sharedTags: asTags(tuned.sharedTags),
		retainTags: asTags(tuned.retainTags),
		recallBudget: asBudget(tuned.recallBudget, DEFAULTS.recallBudget),
		recallMaxTokens: asPositiveInt(tuned.recallMaxTokens, DEFAULTS.recallMaxTokens),
		timeoutMs: asPositiveInt(tuned.timeoutMs, DEFAULTS.timeoutMs),
		retainContext: asString(tuned.retainContext, DEFAULTS.retainContext) || DEFAULTS.retainContext,
		retainLabels: asLabels(tuned.retainLabels, DEFAULTS.retainLabels),
		observationScopes: asObservationScopes(tuned.observationScopes, DEFAULTS.observationScopes),
	}
}

/** The bank path every endpoint hangs off. */
export function bankPath(bankId: string, suffix = ""): string {
	return `/v1/default/banks/${encodeURIComponent(bankId)}${suffix}`
}
