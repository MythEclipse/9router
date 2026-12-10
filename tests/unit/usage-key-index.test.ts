import { createNodeSqliteAdapter } from "@9router/db/adapters/nodeSqliteAdapter"
import { syncSchemaFromTables } from "@9router/db/migrateSchema"
import { buildCreateTableSql, TABLES } from "@9router/db/schema"
import type { ResolvedDbAdapter } from "@9router/db/types"
import { afterEach, beforeEach, describe, expect, it } from "vitest"

const INDEX = "idx_uh_api_key_ts"
const QUOTA_SQL = `SELECT COALESCE(SUM(promptTokens + completionTokens), 0) AS usedTokensInWindow,
                         MAX(timestamp) AS newest
                    FROM usageHistory WHERE apiKey = ? AND timestamp >= ?`

let db: ResolvedDbAdapter

beforeEach(async () => {
	db = await createNodeSqliteAdapter(":memory:")
})

afterEach(() => db.close())

function indexes(): string[] {
	return db.all<{ name: string }>("PRAGMA index_list(usageHistory)").map((row) => row.name)
}

describe("key-scoped usage history index", () => {
	it("creates the index on a fresh database and permits repeated schema sync", () => {
		syncSchemaFromTables(db)
		expect(indexes()).toContain(INDEX)
		syncSchemaFromTables(db)
		expect(indexes().filter((name) => name === INDEX)).toHaveLength(1)
	})

	it("adds a missing index to an existing table without changing its rows", () => {
		db.exec(buildCreateTableSql("usageHistory", TABLES.usageHistory))
		db.run("INSERT INTO usageHistory(timestamp, apiKey, promptTokens) VALUES (?, ?, ?)", [
			"2026-12-10T08:00:00.000Z",
			"key-a",
			42,
		])
		const before = db.all("SELECT * FROM usageHistory")
		expect(indexes()).not.toContain(INDEX)
		syncSchemaFromTables(db)
		expect(indexes()).toContain(INDEX)
		expect(db.all("SELECT * FROM usageHistory")).toEqual(before)
	})

	it("preserves scoped sums and insertion order while seeking by key and time", () => {
		syncSchemaFromTables(db)
		db.exec(`DROP INDEX IF EXISTS ${INDEX}`)
		const rows = [
			["2026-12-08T23:59:59.999Z", "key-a", 1000, 100],
			["2026-12-09T00:00:00.000Z", "key-a", 10, 2],
			["2026-12-10T08:00:00.000Z", "key-b", 9999, 1000],
			["2026-12-10T07:00:00.000Z", "key-a", 20, 3],
			["2026-12-10T08:00:00.000Z", null, 8888, 1000],
			// Imported history need not arrive in timestamp order.
			["2026-12-09T02:00:00.000Z", "key-a", 30, 4],
		]
		for (const row of rows) {
			db.run(
				"INSERT INTO usageHistory(timestamp, apiKey, promptTokens, completionTokens) VALUES (?, ?, ?, ?)",
				row,
			)
		}
		const cutoff = "2026-12-09T00:00:00.000Z"
		const params = ["key-a", cutoff]
		const recentSql = "SELECT timestamp FROM usageHistory WHERE apiKey = ? ORDER BY id DESC LIMIT 2"
		const before = db.get(QUOTA_SQL, params)
		const recentBefore = db.all(recentSql, ["key-a"])
		expect(before).toEqual({ usedTokensInWindow: 69, newest: "2026-12-10T07:00:00.000Z" })

		syncSchemaFromTables(db)
		expect(db.get(QUOTA_SQL, params)).toEqual(before)
		expect(db.all(recentSql, ["key-a"])).toEqual(recentBefore)
		expect(db.get(QUOTA_SQL, ["absent-key", cutoff])).toEqual({ usedTokensInWindow: 0, newest: null })
		const plan = db.all<{ detail: string }>(`EXPLAIN QUERY PLAN ${QUOTA_SQL}`, params)
		expect(plan.some((row) => row.detail.includes(`${INDEX} (apiKey=? AND timestamp>?)`))).toBe(true)
	})

	it("supports the production key-and-time read shapes", () => {
		syncSchemaFromTables(db)
		const queries: Array<[string, string[]]> = [
			[
				"SELECT timestamp, model, promptTokens, completionTokens, cost FROM usageHistory WHERE timestamp >= ? AND timestamp <= ? AND apiKey = ? AND status = 'ok'",
				["2026-12-09T00:00:00.000Z", "2026-12-10T00:00:00.000Z", "key-a"],
			],
			[
				"SELECT timestamp, model, promptTokens, completionTokens, cost FROM usageHistory WHERE timestamp >= ? AND apiKey = ? AND status = 'ok'",
				["2026-12-09T00:00:00.000Z", "key-a"],
			],
			["SELECT timestamp FROM usageHistory WHERE apiKey = ? ORDER BY id DESC LIMIT 500", ["key-a"]],
		]
		for (const [sql, params] of queries) {
			const plan = db.all<{ detail: string }>(`EXPLAIN QUERY PLAN ${sql}`, params)
			expect(
				plan.some((row) => row.detail.includes(INDEX)),
				sql,
			).toBe(true)
		}
	})
})
