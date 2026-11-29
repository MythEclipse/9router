/**
 * Who a memory belongs to, inside one shared bank — and the tag vocabulary that
 * says so.
 *
 * The bank is a single physical store, so isolation cannot come from bank
 * separation. It comes from the tags the **gateway** stamps on every retain, and
 * the tag filter it applies to recall. The caller never supplies either: a client
 * that could choose its own tag could write into another principal's scope, which
 * is the whole channel this module exists to close.
 *
 * The vocabulary is fixed and namespaced, because tags are the operator's only way
 * to read a bank by hand (`host:`, `key:`, `chat:`) and an ad-hoc tag is
 * indistinguishable from a stranger's:
 *
 *   host:9router    every document this gateway writes — one constant
 *   key:<12 hex>    the API key, hashed. The isolation boundary.
 *   chat:<8 hex>    one conversation, hashed. Read-side bookkeeping only.
 *
 * Hashes, never the API key or the raw session id: a leaked log line or a
 * recalled memory's `tags` array must never yield a usable credential, and a
 * session id is often a client-supplied identifier that should not be copied into
 * a shared store verbatim. Both values are short enough to stay readable in a
 * Hindsight document view, which is the point of the prefix.
 *
 * The previous build wrote `principal:<32 hex>` and `session:<raw id>`. Those are
 * still *matched* (see `legacyPrincipalTags`) so a bank retained before the rename
 * keeps working until the migration in `/api/memory` has retagged it — but they
 * are no longer written.
 */

import crypto from "node:crypto"

/**
 * The tag every document this gateway writes carries, naming the host that wrote
 * it. Same shape the fleet already uses (`host:omarchy`, `host:orange`), so one
 * bank reads consistently whoever wrote the document.
 */
export const TAG_HOST = "host:9router"
/** Prefix for the per-caller tag. */
export const TAG_KEY_PREFIX = "key:"
/** Prefix for the per-conversation tag. */
export const TAG_CHAT_PREFIX = "chat:"
/** Prefix written by the previous build, still accepted on recall. */
export const TAG_LEGACY_KEY_PREFIX = "principal:"
/** Prefix written by the previous build for conversations, still accepted. */
export const TAG_LEGACY_CHAT_PREFIX = "session:"

/**
 * Scope for callers that present no API key (local mode, `requireApiKey` off).
 *
 * Deliberately one shared anonymous scope rather than "untagged": untagged is the
 * shared/global scope, and letting anonymous callers write there would make every
 * public request a write into the knowledge everyone reads.
 */
export const ANONYMOUS_PRINCIPAL = "anonymous"

/** How many hex characters identify a caller. 12 is plenty for a key set this size. */
const KEY_HASH_LEN = 12
/** A conversation handle is bookkeeping, not an identity — 8 tells two apart. */
const CHAT_HASH_LEN = 8

/** The stable, non-reversible identifier behind a caller's tag. */
export function principalHash(apiKey: string | null | undefined): string {
	const key = typeof apiKey === "string" ? apiKey.trim() : ""
	if (!key) return ANONYMOUS_PRINCIPAL
	return crypto.createHash("sha256").update(key).digest("hex").slice(0, KEY_HASH_LEN)
}

/** The recall/retain tag for a request, derived from its API key. */
export function principalTag(apiKey: string | null | undefined): string {
	return `${TAG_KEY_PREFIX}${principalHash(apiKey)}`
}

/** The host tag every document this gateway writes carries. */
export function hostTag(): string {
	return TAG_HOST
}

/**
 * The conversation tag for one session.
 *
 * Short and opaque on purpose: the raw session id is already in the document's
 * `session_id` metadata, where an operator can search for it, so repeating it in
 * the tag only makes every document view harder to read.
 */
export function chatTag(sessionId: string): string {
	return `${TAG_CHAT_PREFIX}${shortHash(sessionId, CHAT_HASH_LEN)}`
}

/**
 * The tags that still identify this caller's older documents.
 *
 * A bank retained before the rename holds `principal:<32 hex>`. Recall ORs these
 * in so that history does not vanish the moment the code changes; once a document
 * has been retagged it stops matching, and the extra leaf then costs nothing.
 */
export function legacyPrincipalTags(apiKey: string | null | undefined): string[] {
	const key = typeof apiKey === "string" ? apiKey.trim() : ""
	if (!key) return []
	const legacy = crypto.createHash("sha256").update(key).digest("hex").slice(0, 32)
	return [`${TAG_LEGACY_KEY_PREFIX}${legacy}`]
}

/**
 * The document id one conversation's retained transcript lives under.
 *
 * Scoped by principal as well as session: two callers that happen to present the
 * same session id must not upsert each other's document, because `update_mode:
 * "append"` writes into whatever document the id names. The `chat-` prefix is kept
 * so documents written by the previous build stay addressable.
 */
export function memoryDocumentId(sessionId: string, apiKey: string | null | undefined): string {
	const session = typeof sessionId === "string" && sessionId.trim() ? sessionId.trim() : "no-session"
	return `chat-${principalHash(apiKey)}-${shortHash(session, 24)}`
}

function shortHash(value: string, length: number): string {
	return crypto.createHash("sha256").update(value).digest("hex").slice(0, length)
}
