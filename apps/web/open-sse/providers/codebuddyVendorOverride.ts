/**
 * Read side of CodeBuddy's own model catalogue, for the capability resolver.
 *
 * Why this exists: `capabilities.ts` is bundled into the browser, so it cannot read a file.
 * It resolves CodeBuddy's models from `PROVIDER_CAPABILITIES`, and that table deliberately
 * carries no window or output limit — the copies there had drifted from the vendor's file
 * (glm-5.2 131072 output against 48000, deepseek-v4.1-flash 393216 against 128000). Commit
 * 3aeb95a7 removed them and left a comment saying the numbers "are read from the vendor file
 * ... so there is one source and it cannot drift". Nothing read it on this path: only the
 * settings card (`catalogueFromModelIds`) and the `/v1/models` cost text did. So every
 * CodeBuddy row fell through to `DEFAULT_CAPABILITIES.contextWindow` (200000) while the
 * vendor file said 300000 for `deepseek-v4.1-flash`, and `maxOutput` read 64000 against 128000.
 *
 * This module closes that loop the same way `catalogOverride.ts` does for the synced
 * models.dev file: a small server-only reader, installed into `capabilities.ts` with
 * `setCodebuddyVendorSource`, with the parse cached until the file's mtime changes.
 *
 * A missing file is not an error. A machine without CodeBuddy installed is the normal case
 * for every other provider's screen, and the caller keeps its table numbers then — which is
 * what it did before this existed. What must never happen is inventing a number: the source
 * only ever reports what the vendor file declares, and only positive finite values.
 */
import { statSync } from "node:fs"
import {
	codebuddyVendorProductPaths,
	readCodebuddyVendorModels,
} from "9router-api/domain/codebuddy-vendor-catalogue"
import { setCodebuddyVendorSource } from "./capabilities.ts"

/**
 * The providers whose windows come from CodeBuddy's own catalogue.
 *
 * Both spellings of each host are listed because a request can address a provider by its
 * registry id or by its short alias, and `getCapabilitiesForModel` passes through whichever
 * the caller used.
 */
const CODEBUDDY_PROVIDERS = new Set(["codebuddy-cn", "codebuddy-intl", "cbai", "cbcn"])

/** A vendor entry's limits, in the shape `capabilities.ts` consumes. */
export interface CodebuddyVendorLimits {
	readonly contextWindow: number
	readonly maxOutput: number
}

let cachedLimits: Map<string, CodebuddyVendorLimits> | null = null
let cachedFingerprint = ""

/**
 * Identity of the catalogue on disk: every candidate path with its mtime and size.
 *
 * `readCodebuddyVendorModels` resolves the path itself and re-parses on every call, so this
 * module cannot ask it which file won. Statting the candidates is how the parse is avoided on
 * the hot path — `getCapabilitiesForModel` runs per request — while still re-reading the
 * moment an upgrade rewrites the file. A stat is ~1us; the parse of the ~368KB file is not.
 */
function catalogueFingerprint(): string {
	return codebuddyVendorProductPaths()
		.map((candidate) => {
			try {
				const stat = statSync(candidate)
				return `${candidate}:${stat.mtimeMs}:${stat.size}`
			} catch {
				return `${candidate}:-`
			}
		})
		.join("|")
}

/** The vendor's limits keyed by bare model id, or null when no catalogue is readable. */
function loadLimits(): Map<string, CodebuddyVendorLimits> | null {
	const fingerprint = catalogueFingerprint()
	if (fingerprint === cachedFingerprint) return cachedLimits

	cachedFingerprint = fingerprint
	const models = readCodebuddyVendorModels()
	if (!models) {
		cachedLimits = null
		return null
	}
	const limits = new Map<string, CodebuddyVendorLimits>()
	for (const model of models) {
		// `effectiveContextWindow` is already the resolved budget: the declared
		// `contextWindow.defaultLength` when the entry lists one, otherwise the
		// `maxInputTokens` ceiling. A model that declares neither reports 0, and a 0 here
		// would zero out a window the table had, so it is reported as absent instead.
		//
		// The two limits are kept independent on purpose. An entry can declare an output
		// limit and no input window at all (the fixture's glm-5.2 does), and gating the whole
		// entry on the window dropped a limit the vendor had stated.
		const contextWindow = Number.isFinite(model.effectiveContextWindow)
			? Math.max(model.effectiveContextWindow, 0)
			: 0
		const maxOutput = Number.isFinite(model.maxOutputTokens) ? Math.max(model.maxOutputTokens, 0) : 0
		if (contextWindow === 0 && maxOutput === 0) continue
		limits.set(model.id, { contextWindow, maxOutput })
	}
	cachedLimits = limits.size > 0 ? limits : null
	return cachedLimits
}

/**
 * The vendor's limits for one provider's model, or null when it declares none.
 *
 * Returns null for every provider outside CodeBuddy, so the resolver can call this on its
 * single exit path without a branch per caller.
 */
export function getCodebuddyVendorLimits(
	provider: string | null,
	model: string | null | undefined,
): CodebuddyVendorLimits | null {
	if (!provider || !model) return null
	if (!CODEBUDDY_PROVIDERS.has(provider)) return null
	const limits = loadLimits()
	if (!limits) return null
	const bare = model.includes("/") ? model.split("/").pop() : model
	return bare ? (limits.get(bare) ?? null) : null
}

/**
 * Hand the reader to `capabilities.ts` (server only).
 *
 * Same shape and same reason as `installCatalogSource`: the module that resolves capabilities
 * is bundled into the dashboard, so the server pushes the file reader in instead of the module
 * importing it. Called from `instrumentation.ts` at Node startup.
 */
export async function installCodebuddyVendorSource(): Promise<void> {
	setCodebuddyVendorSource({ getLimits: getCodebuddyVendorLimits })
}
