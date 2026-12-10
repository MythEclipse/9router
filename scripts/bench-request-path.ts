/**
 * Measure the database work one chat request's resolution stage performs.
 *
 * Run with `bun scripts/bench-request-path.ts`; uses a synthetic in-memory
 * database only. Timings are observations, not CI thresholds. The call COUNTS
 * are deterministic assertions: they are the thing a cache changes.
 */

import { Database } from "bun:sqlite"
import assert from "node:assert/strict"
import { buildCreateTableSql, TABLES } from "../packages/db/src/schema.ts"

const ALIASES = 60
const STUDIOS = 40
const COMBOS = 20
const NODES = 8
const SAMPLES = 25
const REQUESTS = 200

const db = new Database(":memory:")
for (const name of ["kv", "combos", "providerNodes", "settings"]) {
	db.exec(buildCreateTableSql(name, TABLES[name]))
}

const insertKv = db.prepare(`INSERT INTO kv(scope, key, value) VALUES(?, ?, ?)`)
db.transaction(() => {
	for (let i = 0; i < ALIASES; i++) {
		insertKv.run("modelAliases", `alias-${i}`, JSON.stringify(`openai/model-${i}`))
	}
	for (let i = 0; i < STUDIOS; i++) {
		insertKv.run(
			"modelOverrides",
			`studio-${i}`,
			JSON.stringify({
				callName: `studio-${i}`,
				targetModel: `openai/model-${i}`,
				systemPrompt: "",
				createdAt: "2026-12-10T00:00:00.000Z",
			}),
		)
	}
	for (let i = 0; i < 200; i++) {
		insertKv.run("pricing", `p${i}`, JSON.stringify({ input: 1, output: 2 }))
	}
})()
const insertCombo = db.prepare(
	`INSERT INTO combos(id, name, kind, models, contextWindow, createdAt, updatedAt) VALUES(?, ?, ?, ?, ?, ?, ?)`,
)
db.transaction(() => {
	for (let i = 0; i < COMBOS; i++) {
		insertCombo.run(
			`c${i}`,
			`combo-${i}`,
			null,
			JSON.stringify(["openai/model-0", "openai/model-1"]),
			0,
			"2026-12-10T00:00:00.000Z",
			"2026-12-10T00:00:00.000Z",
		)
	}
})()
const insertNode = db.prepare(
	`INSERT INTO providerNodes(id, type, name, data, createdAt, updatedAt) VALUES(?, ?, ?, ?, ?, ?)`,
)
db.transaction(() => {
	for (let i = 0; i < NODES; i++) {
		insertNode.run(
			`n${i}`,
			"openai-compatible",
			`node-${i}`,
			JSON.stringify({ prefix: `node${i}`, baseUrl: "https://example.invalid" }),
			"2026-12-10T00:00:00.000Z",
			"2026-12-10T00:00:00.000Z",
		)
	}
})()

/** Every statement the resolution stage issues, in order. */
const statements: string[] = []
const counted = {
	run: (sql: string, params?: unknown[]) => {
		statements.push(sql)
		return db.prepare(sql).run(...((params ?? []) as never[]))
	},
	get: (sql: string, params?: unknown[]) => {
		statements.push(sql)
		return db.prepare(sql).get(...((params ?? []) as never[]))
	},
	all: (sql: string, params?: unknown[]) => {
		statements.push(sql)
		return db.prepare(sql).all(...((params ?? []) as never[]))
	},
	exec: (sql: string) => db.exec(sql),
	transaction: (fn: () => void) => () => fn(),
	close: () => {},
}

globalThis._dbAdapter = {
	instance: counted,
	initPromise: Promise.resolve(counted),
	logged: true,
} as never

const { getModelAliases, getCustomModels } = await import("../packages/db/src/repos/aliasRepo.ts")
const { getStudioModel } = await import("../packages/db/src/repos/modelEditorRepo.ts")
const { getComboByName } = await import("../packages/db/src/repos/combosRepo.ts")
const { getProviderNodes } = await import("../packages/db/src/repos/nodesRepo.ts")
const { invalidateAllScopeCaches } = await import("../packages/db/src/helpers/scopeCache.ts")

/**
 * The reads one chat request performs today, in the order the handlers do them:
 * authGate studio probe, combo-entry studio walk, combo lookup, model info
 * (alias map + node probes), override studio probe.
 */
async function resolveOnce(modelStr: string) {
	await getStudioModel(modelStr)
	const comboTarget = await getStudioModel(modelStr)
	const comboName = comboTarget?.targetModel ? String(comboTarget.targetModel).trim() : modelStr
	if (!comboName.includes("/")) await getComboByName(comboName)
	if (!modelStr.includes("/")) {
		const aliases = await getModelAliases()
		if (!aliases[modelStr]) {
			await getProviderNodes({ type: "openai-compatible" })
			await getProviderNodes({ type: "anthropic-compatible" })
			await getProviderNodes({ type: "embedding" })
		}
	}
	await getStudioModel(modelStr)
	await getCustomModels()
}

async function timeIt(run: () => Promise<unknown>, warmup = 5): Promise<number> {
	for (let i = 0; i < warmup; i++) await run()
	const samples: number[] = []
	for (let i = 0; i < SAMPLES; i++) {
		const started = performance.now()
		await run()
		samples.push(performance.now() - started)
	}
	samples.sort((a, b) => a - b)
	return samples[Math.floor(samples.length / 2)]
}

const names = Array.from({ length: REQUESTS }, (_, i) => `studio-${i % STUDIOS}`)

// `before`: the memo dropped before every request, so each of the stage's reads
// goes to SQLite exactly as it did before the memo existed.
statements.length = 0
for (const name of names) {
	invalidateAllScopeCaches()
	await resolveOnce(name)
}
const beforeStatements = statements.length / REQUESTS
const distinctStatements = [...new Set(statements)].slice(0, 12)

// `after`: the warm steady state a live gateway runs in. One request fills the
// memo; the count is taken from the requests that follow it.
invalidateAllScopeCaches()
await resolveOnce(names[0])
statements.length = 0
for (const name of names) await resolveOnce(name)
const afterStatements = statements.length / REQUESTS

assert.equal(statements.length % REQUESTS, 0, "statement count must be uniform")
assert.ok(beforeStatements > 0, "the pre-memo shape must read the database")
assert.ok(
	afterStatements < beforeStatements,
	`the memo must remove reads (before ${beforeStatements}, after ${afterStatements})`,
)
assert.equal(afterStatements, 0, "a warm request must not read the database at all")

const beforeMs = await timeIt(async () => {
	invalidateAllScopeCaches()
	await resolveOnce(names[0])
})
const afterMs = await timeIt(() => resolveOnce(names[0]))

console.log(
	JSON.stringify(
		{
			runtime: `Bun ${Bun.version}`,
			fixture: { aliases: ALIASES, studios: STUDIOS, combos: COMBOS, nodes: NODES },
			requests: REQUESTS,
			statementsPerRequest: { before: beforeStatements, after: afterStatements },
			perRequestP50Ms: {
				before: Math.round(beforeMs * 1000) / 1000,
				after: Math.round(afterMs * 1000) / 1000,
			},
			distinctStatements,
		},
		null,
		2,
	),
)
db.close()
