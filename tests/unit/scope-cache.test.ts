// The request path reads the same KV scopes and the combos table several times
// per chat request. These tests pin the two properties that make memoising them
// safe: the memo must be reused (that is the whole point), and it must never
// outlive a write, a restore, or a different adapter.
import { createNodeSqliteAdapter } from "@9router/db/adapters/nodeSqliteAdapter"
import { buildCreateTableSql, TABLES } from "@9router/db/schema"
import type { ResolvedDbAdapter } from "@9router/db/types"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"

const fx = vi.hoisted(() => ({ db: null as ResolvedDbAdapter | null, statements: [] as string[] }))

vi.mock("@9router/db/driver", () => ({ getAdapter: async () => fx.db }))

/** Wrap the adapter so every statement the repos issue is recorded. */
function counting(db: ResolvedDbAdapter): ResolvedDbAdapter {
	return {
		...db,
		run: (sql, params) => {
			fx.statements.push(sql)
			return db.run(sql, params)
		},
		get: (sql, params) => {
			fx.statements.push(sql)
			return db.get(sql, params)
		},
		all: (sql, params) => {
			fx.statements.push(sql)
			return db.all(sql, params)
		},
	} as ResolvedDbAdapter
}

let raw: ResolvedDbAdapter

beforeEach(async () => {
	raw = await createNodeSqliteAdapter(":memory:")
	for (const name of ["kv", "combos", "apiKeys"]) raw.exec(buildCreateTableSql(name, TABLES[name]))
	fx.db = counting(raw)
	fx.statements.length = 0
	const { invalidateAllScopeCaches } = await import("@9router/db/helpers/scopeCache")
	invalidateAllScopeCaches()
})

afterEach(() => {
	fx.db?.close?.()
	fx.db = null
})

const reads = () => fx.statements.filter((sql) => sql.trim().toUpperCase().startsWith("SELECT"))

describe("kv scope memo", () => {
	it("serves the alias map from one read across repeated lookups", async () => {
		const { setModelAlias, getModelAliases } = await import("@9router/db/repos/aliasRepo")
		await setModelAlias("fast", "openai/model-a")
		fx.statements.length = 0

		expect(await getModelAliases()).toEqual({ fast: "openai/model-a" })
		expect(await getModelAliases()).toEqual({ fast: "openai/model-a" })
		expect(await getModelAliases()).toEqual({ fast: "openai/model-a" })
		expect(reads()).toHaveLength(1)
	})

	it("hands each caller its own map so one caller cannot poison the memo", async () => {
		const { setModelAlias, getModelAliases } = await import("@9router/db/repos/aliasRepo")
		await setModelAlias("fast", "openai/model-a")

		const first = await getModelAliases()
		first.injected = "openai/nope"

		expect(await getModelAliases()).toEqual({ fast: "openai/model-a" })
	})

	it("reflects an alias write on the very next read", async () => {
		const { setModelAlias, deleteModelAlias, getModelAliases } = await import(
			"@9router/db/repos/aliasRepo"
		)
		await setModelAlias("fast", "openai/model-a")
		expect(await getModelAliases()).toEqual({ fast: "openai/model-a" })

		await setModelAlias("slow", "openai/model-b")
		expect(await getModelAliases()).toEqual({ fast: "openai/model-a", slow: "openai/model-b" })

		await deleteModelAlias("fast")
		expect(await getModelAliases()).toEqual({ slow: "openai/model-b" })
	})

	it("reflects a custom-model write on the very next read", async () => {
		const { addCustomModel, deleteCustomModel, getCustomModels } = await import(
			"@9router/db/repos/aliasRepo"
		)
		expect(await getCustomModels()).toEqual([])

		await addCustomModel({ providerAlias: "p1", id: "m1", inputMultiplier: 3 })
		const afterAdd = await getCustomModels()
		expect(afterAdd).toHaveLength(1)
		expect(afterAdd[0]).toMatchObject({ providerAlias: "p1", id: "m1", inputMultiplier: 3 })

		await deleteCustomModel({ providerAlias: "p1", id: "m1" })
		expect(await getCustomModels()).toEqual([])
	})

	it("serves a studio lookup from one scope read and reflects a studio write", async () => {
		const { setStudioModel, deleteStudioModel, getStudioModel } = await import(
			"@9router/db/repos/modelEditorRepo"
		)
		await setStudioModel({ callName: "fast", targetModel: "openai/model-a" })
		fx.statements.length = 0

		expect((await getStudioModel("fast"))?.targetModel).toBe("openai/model-a")
		expect(await getStudioModel("absent")).toBeNull()
		expect(reads()).toHaveLength(1)

		await setStudioModel({ callName: "fast", targetModel: "openai/model-b" })
		expect((await getStudioModel("fast"))?.targetModel).toBe("openai/model-b")

		await deleteStudioModel("fast")
		expect(await getStudioModel("fast")).toBeNull()
	})

	it("does not serve rows from a previous adapter", async () => {
		const { setModelAlias, getModelAliases } = await import("@9router/db/repos/aliasRepo")
		await setModelAlias("fast", "openai/model-a")
		expect(await getModelAliases()).toEqual({ fast: "openai/model-a" })

		// A reset (a test, a data wipe) swaps the adapter for a fresh database.
		const next = await createNodeSqliteAdapter(":memory:")
		for (const name of ["kv", "combos"]) next.exec(buildCreateTableSql(name, TABLES[name]))
		fx.db?.close?.()
		fx.db = counting(next)
		raw = next

		expect(await getModelAliases()).toEqual({})
	})
})

describe("combos memo", () => {
	it("serves name and id lookups from one read", async () => {
		const { createCombo, getComboByName, getComboById, getCombos } = await import(
			"@9router/db/repos/combosRepo"
		)
		const created = await createCombo({ name: "Main", models: ["openai/model-a"] })
		fx.statements.length = 0

		expect((await getComboByName("Main"))?.id).toBe(created.id)
		expect((await getComboById(created.id))?.name).toBe("Main")
		expect(await getComboByName("absent")).toBeNull()
		expect(await getCombos()).toHaveLength(1)
		expect(reads()).toHaveLength(1)
	})

	it("reflects create, update and delete on the very next read", async () => {
		const { createCombo, updateCombo, deleteCombo, getComboByName, getCombos } = await import(
			"@9router/db/repos/combosRepo"
		)
		expect(await getCombos()).toEqual([])

		const created = await createCombo({ name: "Main", models: ["openai/model-a"] })
		expect(await getCombos()).toHaveLength(1)

		await updateCombo(created.id, { name: "Renamed", models: ["openai/model-b"] })
		expect(await getComboByName("Main")).toBeNull()
		expect((await getComboByName("Renamed"))?.models).toEqual(["openai/model-b"])

		expect(await deleteCombo(created.id)).toBe(true)
		expect(await getCombos()).toEqual([])
	})

	it("hands each caller its own list", async () => {
		const { createCombo, getCombos } = await import("@9router/db/repos/combosRepo")
		await createCombo({ name: "Main", models: ["openai/model-a"] })

		const first = await getCombos()
		first.push({ ...first[0], id: "injected", name: "Injected" })

		expect(await getCombos()).toHaveLength(1)
	})
})

describe("restore invalidation", () => {
	it("drops every scope memo after a database import", async () => {
		const { setModelAlias, getModelAliases } = await import("@9router/db/repos/aliasRepo")
		await setModelAlias("fast", "openai/model-a")
		expect(await getModelAliases()).toEqual({ fast: "openai/model-a" })

		// The restore writes the kv table directly, behind the repos.
		fx.db?.run("DELETE FROM kv WHERE scope = 'modelAliases'")
		expect(await getModelAliases()).toEqual({ fast: "openai/model-a" })

		const { invalidateAllScopeCaches } = await import("@9router/db/helpers/scopeCache")
		invalidateAllScopeCaches()
		expect(await getModelAliases()).toEqual({})
	})
})
