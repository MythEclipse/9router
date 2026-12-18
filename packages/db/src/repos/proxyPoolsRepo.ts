import { v4 as uuidv4 } from "uuid"
import { getAdapter } from "../driver.ts"
import { parseJson, stringifyJson } from "../helpers/jsonCol.ts"
import { invalidateScopeCache, readScopeCached } from "../helpers/scopeCache.ts"
import type { DbRow, ResolvedDbAdapter } from "../types.ts"

/** A proxy pool row as the app sees it (columns flattened, JSON payload spread). */
interface ProxyPoolRecord {
	id: string
	isActive?: boolean
	testStatus?: string | null
	createdAt?: string
	updatedAt?: string
	name?: string
	proxyUrl?: string
	noProxy?: string
	strictProxy?: boolean
	[key: string]: unknown
}

/** What a caller may declare when creating a pool; the rest is defaulted. */
export interface ProxyPoolInput {
	id?: string
	name?: string
	proxyUrl?: string
	noProxy?: string
	type?: string
	isActive?: boolean
	strictProxy?: boolean
	testStatus?: string
	lastTestedAt?: string | null
	lastError?: string | null
	[key: string]: unknown
}

/** Raw proxyPools row. */
interface ProxyPoolRow extends DbRow {
	id: string
	isActive?: number | boolean | null
	testStatus?: string | null
	data?: string | null
	createdAt?: string
	updatedAt?: string
}

function rowToPool(row: ProxyPoolRow): ProxyPoolRecord {
	const extra = parseJson<Record<string, unknown>>(row.data, {})
	return {
		...extra,
		id: row.id,
		isActive: row.isActive === 1 || row.isActive === true,
		testStatus: row.testStatus,
		createdAt: row.createdAt,
		updatedAt: row.updatedAt,
	}
}

function poolToRow(p: ProxyPoolRecord) {
	const { id, isActive, testStatus, createdAt, updatedAt, ...rest } = p
	return {
		id,
		isActive: isActive === false ? 0 : 1,
		testStatus: testStatus ?? null,
		data: stringifyJson(rest),
		createdAt,
		updatedAt,
	}
}

function upsert(db: ResolvedDbAdapter, p: ProxyPoolRecord) {
	const r = poolToRow(p)
	db.run(
		`INSERT INTO proxyPools(id, isActive, testStatus, data, createdAt, updatedAt)
     VALUES(?, ?, ?, ?, ?, ?)
     ON CONFLICT(id) DO UPDATE SET
       isActive=excluded.isActive, testStatus=excluded.testStatus,
       data=excluded.data, updatedAt=excluded.updatedAt`,
		[r.id, r.isActive, r.testStatus, r.data, r.createdAt, r.updatedAt],
	)
}

const PROXY_POOLS_SCOPE = "proxyPools"

interface ProxyPoolsCache {
	list: ProxyPoolRecord[]
	byId: Map<string, ProxyPoolRecord>
}

function clonePool(p: ProxyPoolRecord): ProxyPoolRecord {
	return { ...p }
}

function readProxyPoolsCached() {
	return readScopeCached<ProxyPoolsCache>(PROXY_POOLS_SCOPE, async (db) => {
		const list = db.all<ProxyPoolRow>(`SELECT * FROM proxyPools`).map(rowToPool)
		// Both sides are timestamps; Number() keeps this an arithmetic comparison
		// instead of a string-typed Date subtraction.
		list.sort((a, b) => Number(new Date(b.updatedAt || 0)) - Number(new Date(a.updatedAt || 0)))
		const byId = new Map<string, ProxyPoolRecord>()
		for (const pool of list) {
			byId.set(pool.id, pool)
		}
		return { list, byId }
	})
}

export async function getProxyPools(
	filter: { isActive?: boolean; testStatus?: string } = {},
): Promise<ProxyPoolRecord[]> {
	const { list } = await readProxyPoolsCached()
	const hasIsActive = filter.isActive !== undefined
	const wantActive = filter.isActive === true
	const hasStatus = Boolean(filter.testStatus)
	const out: ProxyPoolRecord[] = []
	for (const pool of list) {
		if (hasIsActive && Boolean(pool.isActive) !== wantActive) continue
		if (hasStatus && pool.testStatus !== filter.testStatus) continue
		out.push(clonePool(pool))
	}
	return out
}

export async function getProxyPoolById(id: string): Promise<ProxyPoolRecord | null> {
	const { byId } = await readProxyPoolsCached()
	const found = byId.get(id)
	return found ? clonePool(found) : null
}

export async function createProxyPool(data: ProxyPoolInput): Promise<ProxyPoolRecord> {
	const db = await getAdapter()
	const now = new Date().toISOString()
	const pool: ProxyPoolRecord = {
		...data,
		id: data.id || uuidv4(),
		noProxy: data.noProxy || "",
		type: data.type || "http",
		isActive: data.isActive !== undefined ? data.isActive : true,
		strictProxy: data.strictProxy === true,
		testStatus: data.testStatus || "unknown",
		lastTestedAt: data.lastTestedAt || null,
		lastError: data.lastError || null,
		createdAt: now,
		updatedAt: now,
	}
	upsert(db, pool)
	invalidateScopeCache(PROXY_POOLS_SCOPE)
	return pool
}

export async function updateProxyPool(
	id: string,
	data: Partial<ProxyPoolRecord>,
): Promise<ProxyPoolRecord | null> {
	const db = await getAdapter()
	let result: ProxyPoolRecord | null = null
	db.transaction(() => {
		const row = db.get<ProxyPoolRow>(`SELECT * FROM proxyPools WHERE id = ?`, [id])
		if (!row) return
		const merged = { ...rowToPool(row), ...data, updatedAt: new Date().toISOString() }
		upsert(db, merged)
		result = merged
	})
	if (result) invalidateScopeCache(PROXY_POOLS_SCOPE)
	return result
}

export async function deleteProxyPool(id: string): Promise<ProxyPoolRecord | null> {
	const db = await getAdapter()
	let removed: ProxyPoolRecord | null = null
	db.transaction(() => {
		const row = db.get<ProxyPoolRow>(`SELECT * FROM proxyPools WHERE id = ?`, [id])
		if (!row) return
		removed = rowToPool(row)
		db.run(`DELETE FROM proxyPools WHERE id = ?`, [id])
	})
	if (removed) invalidateScopeCache(PROXY_POOLS_SCOPE)
	return removed
}

// Bulk delete in one statement and one transaction. The page used to issue a
// DELETE per id in a loop, so clearing a few hundred pools was hundreds of
// round trips (and hundreds of auth checks); this does it in a single call.
// Ids that do not exist are skipped rather than failing the batch, so the
// result reports what was really removed.
export async function deleteProxyPools(ids: string[] = []): Promise<ProxyPoolRecord[]> {
	// `Array.isArray` first: a default parameter only covers `undefined`, and a
	// null from a malformed request body would otherwise throw on `.filter`.
	const list = Array.isArray(ids) ? ids : []
	const unique = [...new Set(list.filter((id) => typeof id === "string" && id))]
	if (unique.length === 0) return []

	const db = await getAdapter()
	let removed: ProxyPoolRecord[] = []
	db.transaction(() => {
		const placeholders = unique.map(() => "?").join(", ")
		const rows = db.all<ProxyPoolRow>(
			`SELECT * FROM proxyPools WHERE id IN (${placeholders})`,
			unique,
		)
		db.run(`DELETE FROM proxyPools WHERE id IN (${placeholders})`, unique)
		removed = rows.map(rowToPool)
	})
	if (removed.length > 0) invalidateScopeCache(PROXY_POOLS_SCOPE)
	return removed
}
