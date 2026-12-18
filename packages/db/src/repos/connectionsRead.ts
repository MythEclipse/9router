/**
 * Provider-connection reads.
 *
 * Extracted verbatim from connectionsRepo.ts.
 */

import { readScopeCached } from "../helpers/scopeCache.ts"

import { rowToConn } from "./connectionsHelpers.ts"
import type { ProviderConnectionRecord, ProviderConnectionRow } from "./connectionsTypes.ts"

export const CONNECTIONS_SCOPE = "providerConnections"

interface ConnectionsCache {
	list: ProviderConnectionRecord[]
	byId: Map<string, ProviderConnectionRecord>
}

function cloneConn(c: ProviderConnectionRecord): ProviderConnectionRecord {
	return {
		...c,
		...(c.providerSpecificData ? { providerSpecificData: { ...c.providerSpecificData } } : {}),
	}
}

function readConnectionsCached() {
	return readScopeCached<ConnectionsCache>(CONNECTIONS_SCOPE, async (db) => {
		const rows = db.all<ProviderConnectionRow>(`SELECT * FROM providerConnections`)
		const list = rows.map(rowToConn)
		list.sort((a, b) => (a.priority || 999) - (b.priority || 999))
		const byId = new Map<string, ProviderConnectionRecord>()
		for (const conn of list) {
			byId.set(conn.id, conn)
		}
		return { list, byId }
	})
}

export async function getProviderConnections(
	filter: { provider?: string; isActive?: boolean } = {},
): Promise<ProviderConnectionRecord[]> {
	const { list } = await readConnectionsCached()
	const hasProvider = Boolean(filter.provider)
	const hasIsActive = filter.isActive !== undefined
	const wantActive = filter.isActive === true
	const out: ProviderConnectionRecord[] = []
	for (const c of list) {
		if (hasProvider && c.provider !== filter.provider) continue
		if (hasIsActive && Boolean(c.isActive) !== wantActive) continue
		out.push(cloneConn(c))
	}
	return out
}

export async function getProviderConnectionById(
	id: string,
): Promise<ProviderConnectionRecord | null> {
	const { byId } = await readConnectionsCached()
	const found = byId.get(id)
	return found ? cloneConn(found) : null
}

// Internal sync reorder - must be called INSIDE a transaction.
//
// Normalizes priorities to a contiguous 1..N after a DELETE or an explicit
// reorder, so gaps don't accumulate over time.
//
// Deliberately NOT called on insert: a new connection already gets
// MAX(priority)+1, which sorts after every existing row, so the order is
// identical with or without the rewrite. Skipping it there is what makes
// import O(1) per key instead of O(pool) - see createProviderConnection.
