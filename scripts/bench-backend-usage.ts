/**
 * Run with `bun scripts/bench-backend-usage.ts`; uses synthetic in-memory databases only.
 * Timings are observations, not CI thresholds: machine load and JIT affect them.
 * Result equivalence and the indexed query plan are deterministic assertions.
 */

import { Database } from "bun:sqlite"
import assert from "node:assert/strict"
import { buildCreateTableSql, TABLES } from "../packages/db/src/schema.ts"

const ROWS = 100_000
const KEYS = 100
const SAMPLES = 15
const NOW = Date.parse("2026-12-10T12:00:00.000Z")
const INDEX_NAME = "idx_uh_api_key_ts"
const INDEX_SQL = TABLES.usageHistory.indexes?.find((sql) => sql.includes(INDEX_NAME))
assert.ok(INDEX_SQL, "usageHistory must declare its key-and-time index")

const QUOTA_SQL = `SELECT COALESCE(SUM(promptTokens + completionTokens), 0) AS usedTokensInWindow
                     FROM usageHistory WHERE apiKey = ? AND timestamp >= ?`
const RECENT_SQL = `SELECT timestamp, provider, model, endpoint, tokens, status, meta FROM usageHistory
                    WHERE apiKey = ? ORDER BY id DESC LIMIT 150`
const CUTOFF = new Date(NOW - 7 * 86_400_000).toISOString()
const ALL_TIME = "0000-01-01T00:00:00.000Z"

function createFixture(indexed: boolean) {
	const db = new Database(":memory:")
	db.exec(buildCreateTableSql("usageHistory", TABLES.usageHistory))
	for (const sql of TABLES.usageHistory.indexes ?? []) {
		if (indexed || sql !== INDEX_SQL) db.exec(sql)
	}
	const insert = db.prepare(`INSERT INTO usageHistory
        (timestamp, apiKey, model, promptTokens, completionTokens, status)
        VALUES (?, ?, ?, ?, ?, ?)`)
	const started = performance.now()
	db.transaction(() => {
		for (let i = 0; i < ROWS; i++) {
			insert.run(
				new Date(NOW - (ROWS - i) * 60_000).toISOString(),
				`synthetic-key-${i % KEYS}`,
				`model-${i % 5}`,
				100,
				25,
				"ok",
			)
		}
	})()
	const seedInsertMs = performance.now() - started
	return { db, seedInsertMs }
}

function round(value: number): number {
	return Math.round(value * 100) / 100
}

function p50Ms(run: () => unknown): number {
	for (let i = 0; i < 3; i++) run()
	const samples = Array.from({ length: SAMPLES }, () => {
		const started = performance.now()
		run()
		return performance.now() - started
	})
	samples.sort((a, b) => a - b)
	return samples[Math.floor(samples.length / 2)]
}

function readers(db: Database) {
	const quota = db.prepare(QUOTA_SQL)
	const recent = db.prepare(RECENT_SQL)
	const windows = (since: string) =>
		Array.from({ length: KEYS }, (_, i) => quota.get(`synthetic-key-${i}`, since))
	return { quota, recent, windows }
}

function measurements(fixture: ReturnType<typeof createFixture>) {
	const { db } = fixture
	const { quota, recent, windows } = readers(db)
	return {
		quotaPlan: db.prepare(`EXPLAIN QUERY PLAN ${QUOTA_SQL}`).all("synthetic-key-0", CUTOFF),
		recentPlan: db.prepare(`EXPLAIN QUERY PLAN ${RECENT_SQL}`).all("synthetic-key-0"),
		quotaP50Us: round(p50Ms(() => quota.get("synthetic-key-0", CUTOFF)) * 1000),
		hundredQuotaWindowsP50Ms: round(p50Ms(() => windows(CUTOFF))),
		recent150P50Us: round(p50Ms(() => recent.all("synthetic-key-0")) * 1000),
		// One initial seed transaction, including identical timestamp generation on both sides.
		seedInsertMs: round(fixture.seedInsertMs),
		seedInsertUsPerRow: round((fixture.seedInsertMs * 1000) / ROWS),
	}
}

const before = createFixture(false)
const after = createFixture(true)
try {
	const oldReaders = readers(before.db)
	const newReaders = readers(after.db)
	assert.deepEqual(newReaders.windows(CUTOFF), oldReaders.windows(CUTOFF))
	assert.deepEqual(newReaders.windows(ALL_TIME), oldReaders.windows(ALL_TIME))
	for (let i = 0; i < KEYS; i++) {
		assert.deepEqual(
			newReaders.recent.all(`synthetic-key-${i}`),
			oldReaders.recent.all(`synthetic-key-${i}`),
		)
	}
	const afterPlan = after.db
		.prepare(`EXPLAIN QUERY PLAN ${QUOTA_SQL}`)
		.all("synthetic-key-0", CUTOFF)
		.map((row) => String(row.detail))
		.join(" ")
	assert.match(afterPlan, new RegExp(`${INDEX_NAME} \\(apiKey=\\? AND timestamp>\\?\\)`))
	assert.deepEqual(newReaders.quota.get("missing-key", CUTOFF), { usedTokensInWindow: 0 })
	console.log(
		JSON.stringify(
			{
				runtime: `Bun ${Bun.version}`,
				rows: ROWS,
				keys: KEYS,
				samples: SAMPLES,
				index: INDEX_SQL,
				equivalentResults: true,
				before: measurements(before),
				after: measurements(after),
			},
			null,
			2,
		),
	)
} finally {
	before.db.close()
	after.db.close()
}
