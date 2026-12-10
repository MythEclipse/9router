import { getAdapter } from "../driver.ts"
import type { ResolvedDbAdapter } from "../types.ts"

/**
 * Memo for a read that the request path repeats.
 *
 * The gateway resolves the same handful of rows several times per chat request
 * — a studio name is looked up by the auth gate, the combo walk, model
 * resolution and the override stage; the alias and custom-model scopes are read
 * whole on every request. Each of those is a synchronous SQLite query on the
 * event loop, and none of them can change between two calls in one request.
 *
 * Two properties keep this honest:
 *
 * - The entry remembers the ADAPTER it was filled from. A test (or a reset) that
 *   swaps `global._dbAdapter` for a fresh database must never read rows from the
 *   previous one, so a different adapter is a miss, not a hit.
 * - Every writer invalidates its scope, and the TTL bounds anything that writes
 *   the row behind this module's back (a restore, a legacy import, raw SQL).
 *
 * The cached value is the parsed row set, so callers must not mutate it; the
 * accessors that hand one out return a copy of the container.
 */
interface ScopeEntry {
	adapter: ResolvedDbAdapter
	value: unknown
	expiresAt: number
}

const CACHE_TTL_MS = 5000
const entries = new Map<string, ScopeEntry>()

/** Drop one scope, e.g. after a write to it. */
export function invalidateScopeCache(scope: string): void {
	entries.delete(scope)
}

/** Drop every scope. Used by the import/restore paths, which rewrite many at once. */
export function invalidateAllScopeCaches(): void {
	entries.clear()
}

/**
 * The scope's value, from the memo when it is warm and belongs to the live
 * adapter, otherwise from `load` (which is handed the adapter it must read).
 */
export async function readScopeCached<T>(
	scope: string,
	load: (db: ResolvedDbAdapter) => Promise<T>,
): Promise<T> {
	const db = await getAdapter()
	const now = Date.now()
	const hit = entries.get(scope)
	if (hit && hit.adapter === db && hit.expiresAt > now) return hit.value as T
	const value = await load(db)
	entries.set(scope, { adapter: db, value, expiresAt: now + CACHE_TTL_MS })
	return value
}
