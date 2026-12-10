import { getAdapter } from "../driver.ts"
import { parseJson, stringifyJson } from "../helpers/jsonCol.ts"
import { makeKv } from "../helpers/kvStore.ts"
import { invalidateScopeCache, readScopeCached } from "../helpers/scopeCache.ts"

/** A custom (dashboard-added) model as stored in the `customModels` scope. */
export interface CustomModel {
	providerAlias: string
	id: string
	type: string
	name: string
	ownedBy?: string
	caps?: unknown
	transport?: unknown
	inputMultiplier?: number
	outputMultiplier?: number
	antiProbe?: boolean
	/** Upstream selector sent in the body when it differs from the stored id (Cloudflare Clairic). */
	upstreamModelId?: string
	[key: string]: unknown
}

/** What a caller supplies to add (or re-add) a custom model. */
export interface CustomModelInput {
	providerAlias: string
	id: string
	type?: string
	name?: string
	ownedBy?: string
	caps?: unknown
	transport?: unknown
	inputMultiplier?: number | string
	outputMultiplier?: number | string
	antiProbe?: unknown
	upstreamModelId?: string
}

/** One tool's anthropic-to-openai alias mappings. */
export type MitmAliasMappings = Record<string, unknown>

const aliasKv = makeKv("modelAliases")
const customKv = makeKv("customModels")
const mitmKv = makeKv("mitmAlias")

// The alias map and the custom-model list are read whole on every chat request
// (model resolution, key access, the catalog) and change only when the operator
// edits them. `makeKv` reads straight from SQLite each call, so these two are
// memoised; every writer below invalidates its scope.
const ALIAS_SCOPE = "modelAliases"
const CUSTOM_SCOPE = "customModels"

// modelAliases: key=alias, value=modelString
export async function getModelAliases(): Promise<Record<string, string>> {
	const cached = await readScopeCached<Record<string, string>>(ALIAS_SCOPE, async (db) => {
		const rows = db.all<{ key: string; value: string }>(`SELECT key, value FROM kv WHERE scope = ?`, [
			ALIAS_SCOPE,
		])
		const out: Record<string, string> = {}
		for (const row of rows) {
			const parsed = parseJson<string>(row.value)
			if (parsed !== null && parsed !== undefined) out[row.key] = parsed
		}
		return out
	})
	// A copy per caller: several readers annotate the map, and one caller's write
	// must not reach the next request.
	return { ...cached }
}

export async function setModelAlias(alias: string, model: string): Promise<void> {
	await aliasKv.set(alias, model)
	invalidateScopeCache(ALIAS_SCOPE)
}

export async function deleteModelAlias(alias: string): Promise<void> {
	await aliasKv.remove(alias)
	invalidateScopeCache(ALIAS_SCOPE)
}

// customModels: key=`${providerAlias}|${id}|${type}`, value=full model object
function customKey(providerAlias: string, id: string, type: string): string {
	return `${providerAlias}|${id}|${type}`
}

export async function getCustomModels(): Promise<CustomModel[]> {
	const cached = await readScopeCached<Record<string, CustomModel>>(CUSTOM_SCOPE, async (db) => {
		const rows = db.all<{ key: string; value: string }>(`SELECT key, value FROM kv WHERE scope = ?`, [
			CUSTOM_SCOPE,
		])
		const out: Record<string, CustomModel> = {}
		for (const row of rows) {
			const parsed = parseJson<CustomModel>(row.value)
			if (parsed !== null && parsed !== undefined) out[row.key] = parsed
		}
		return out
	})
	// The container is copied so a caller sorting or annotating the list cannot
	// reorder the memo; the records inside are read-only at every call site.
	return Object.values(cached)
}

/** A positive multiplier, or `undefined` when the value is absent or non-positive. */
function positiveMultiplier(value: number | string | undefined): number | undefined {
	const parsed = Number(value)
	return parsed > 0 ? parsed : undefined
}

// Atomic upsert inside transaction to prevent duplicate races.
// Re-adding an existing model updates caps/name/transport without resetting omitted fields.
export async function addCustomModel({
	providerAlias,
	id,
	type = "llm",
	name,
	ownedBy,
	caps,
	transport,
	inputMultiplier,
	outputMultiplier,
	antiProbe,
	upstreamModelId,
}: CustomModelInput): Promise<boolean> {
	const k = customKey(providerAlias, id, type)
	const inMult = positiveMultiplier(inputMultiplier)
	const outMult = positiveMultiplier(outputMultiplier)
	const ap = typeof antiProbe === "boolean" ? antiProbe : undefined
	const cleanUpstream =
		typeof upstreamModelId === "string" && upstreamModelId.trim() ? upstreamModelId.trim() : null
	const db = await getAdapter()
	let added = false
	db.transaction(() => {
		const row = db.get<{ value?: string | null }>(
			`SELECT value FROM kv WHERE scope = 'customModels' AND key = ?`,
			[k],
		)
		if (row) {
			const prev = (parseJson(row.value, {}) || {}) as Record<string, unknown>
			const next = {
				...prev,
				...(name ? { name } : {}),
				...(ownedBy ? { ownedBy } : {}),
				...(caps ? { caps } : {}),
				...(transport ? { transport } : {}),
				...(inMult !== undefined ? { inputMultiplier: inMult } : {}),
				...(outMult !== undefined ? { outputMultiplier: outMult } : {}),
				...(ap !== undefined ? { antiProbe: ap } : {}),
				...(cleanUpstream ? { upstreamModelId: cleanUpstream } : {}),
			}
			db.run(`UPDATE kv SET value = ? WHERE scope = 'customModels' AND key = ?`, [
				stringifyJson(next),
				k,
			])
			return
		}
		const value = stringifyJson({
			providerAlias,
			id,
			type,
			name: name || id,
			...(ownedBy ? { ownedBy } : {}),
			...(caps ? { caps } : {}),
			...(transport ? { transport } : {}),
			...(inMult !== undefined ? { inputMultiplier: inMult } : {}),
			...(outMult !== undefined ? { outputMultiplier: outMult } : {}),
			...(ap !== undefined ? { antiProbe: ap } : {}),
			...(cleanUpstream ? { upstreamModelId: cleanUpstream } : {}),
		})
		db.run(`INSERT INTO kv(scope, key, value) VALUES('customModels', ?, ?)`, [k, value])
		added = true
	})
	invalidateScopeCache(CUSTOM_SCOPE)
	return added
}

export async function deleteCustomModel({
	providerAlias,
	id,
	type = "llm",
}: Pick<CustomModelInput, "providerAlias" | "id" | "type">): Promise<void> {
	await customKv.remove(customKey(providerAlias, id, type))
	invalidateScopeCache(CUSTOM_SCOPE)
}

/**
 * One tool's alias mappings, or every tool's keyed by tool name.
 *
 * The return type is the union so a caller that cannot name the tool still gets
 * a usable object rather than `unknown` at each property access.
 */
export async function getMitmAlias(
	toolName?: string,
): Promise<MitmAliasMappings | Record<string, MitmAliasMappings>> {
	if (toolName) {
		const v = await mitmKv.get<MitmAliasMappings>(toolName)
		return v || {}
	}
	return await mitmKv.getAll<MitmAliasMappings>()
}

export async function setMitmAliasAll(
	toolName: string,
	mappings?: MitmAliasMappings,
): Promise<void> {
	await mitmKv.set(toolName, mappings || {})
}
