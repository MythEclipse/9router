import { getAdapter } from "../driver.ts"
import type { DbAdapter, DbRow } from "../types.ts"

const ensuredAdapters = new WeakSet<DbAdapter>()

function ensureTable(db: DbAdapter) {
	if (ensuredAdapters.has(db)) return
	db.run(`CREATE TABLE IF NOT EXISTS errorLogs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    timestamp TEXT NOT NULL,
    provider TEXT,
    model TEXT,
    endpoint TEXT,
    statusCode INTEGER,
    errorMessage TEXT NOT NULL,
    errorType TEXT,
    stack TEXT,
    payload TEXT
  )`)
	const columns = db.all<{ name: string }>("PRAGMA table_info(errorLogs)")
	if (!columns.some((col) => col.name === "payload")) {
		db.run("ALTER TABLE errorLogs ADD COLUMN payload TEXT")
	}
	db.run(`CREATE INDEX IF NOT EXISTS idx_error_logs_ts ON errorLogs(timestamp DESC)`)
	ensuredAdapters.add(db)
}

export async function recordErrorLog({
	provider = "",
	model = "",
	endpoint = "",
	statusCode = 500,
	errorMessage = "Unknown error",
	errorType = "error",
	stack = "",
	payload = null as string | Record<string, unknown> | null,
}) {
	try {
		const db = await getAdapter()
		ensureTable(db)
		const ts = new Date().toISOString()
		const payloadStr =
			payload == null ? null : typeof payload === "string" ? payload : JSON.stringify(payload)
		db.run(
			`INSERT INTO errorLogs (timestamp, provider, model, endpoint, statusCode, errorMessage, errorType, stack, payload)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)`,
			[
				ts,
				String(provider || ""),
				String(model || ""),
				String(endpoint || ""),
				Number(statusCode) || 500,
				String(errorMessage || ""),
				String(errorType || "error"),
				String(stack || ""),
				payloadStr,
			],
		)

		// Keep at most 1000 newest error logs
		db.run(
			`DELETE FROM errorLogs WHERE id NOT IN (
        SELECT id FROM errorLogs ORDER BY id DESC LIMIT 1000
      )`,
		)
	} catch (err) {
		console.error("Failed to record error log:", err)
	}
}

export async function getErrorLogs(limit: number = 200): Promise<DbRow[]> {
	try {
		const db = await getAdapter()
		ensureTable(db)
		const rows = db.all(
			`SELECT id, timestamp, provider, model, endpoint, statusCode, errorMessage, errorType, stack, CASE WHEN payload IS NOT NULL AND payload != '' THEN 1 ELSE 0 END AS hasPayload FROM errorLogs ORDER BY id DESC LIMIT ?`,
			[limit],
		)
		return rows || []
	} catch (err) {
		console.error("Failed to fetch error logs:", err)
		return []
	}
}

export async function getErrorLogById(id: number): Promise<DbRow | null> {
	try {
		const db = await getAdapter()
		ensureTable(db)
		const row = db.get(`SELECT * FROM errorLogs WHERE id = ?`, [id])
		if (!row) return null
		let parsedPayload: unknown = null
		if (typeof row.payload === "string" && row.payload.length > 0) {
			try {
				parsedPayload = JSON.parse(row.payload)
			} catch {
				parsedPayload = row.payload
			}
		}
		return {
			...row,
			payload: parsedPayload,
			hasPayload: Boolean(row.payload),
		}
	} catch (err) {
		console.error("Failed to fetch error log by id:", err)
		return null
	}
}

export async function clearErrorLogs(): Promise<boolean> {
	try {
		const db = await getAdapter()
		ensureTable(db)
		db.run(`DELETE FROM errorLogs`)
		return true
	} catch (err) {
		console.error("Failed to clear error logs:", err)
		return false
	}
}
