/**
 * CodeBuddy's own thinking declarations, read from the product config it ships.
 *
 * Why this exists: the effort sets in `providers/thinkingLevels.ts` were written by hand and
 * have drifted from what CodeBuddy declares. Measured against the shipped `product.json` on
 * 2026-12-08, on the intl host:
 *
 *   model                our levels                    CodeBuddy's supportedEfforts
 *   glm-5.2              none,minimal,low..xhigh       high, xhigh
 *   glm-5.3              none,minimal,low..xhigh       low, high, max
 *   gpt-5.6-sol          none,minimal,low..xhigh       low, medium, high, xhigh, max
 *   kimi-k2.8-preview    none,minimal,low..xhigh       low, high, max
 *   hy3                  minimal,low..xhigh            low, high
 *   hy4-preview          minimal,low..xhigh            high
 *
 * So the picker offered levels CodeBuddy clamps away (`minimal` on glm-5.2, `max` on
 * gpt-5.6-sol) and hid ones it serves. `hy4-preview` is the worst case: it declares exactly
 * one effort, and we offered five.
 *
 * `canDisableThinking` is equally load-bearing: it decides whether "none" means "turn it off"
 * or "clamp to the floor". It was `true` for glm-5.2 in our table and is `true` in the vendor
 * file, but `false` for gpt-5.5, which we had as `true`.
 */
import { readFileSync } from "node:fs"
import { codebuddyVendorProductPaths } from "./codebuddy-vendor-catalogue"

/** A model's thinking contract, as CodeBuddy declares it. */
export interface CodebuddyThinkingDeclaration {
	/** The efforts the gateway will honour. Values outside this set are clamped. */
	readonly supportedEfforts: readonly string[]
	/** The effort used when the request names none. */
	readonly defaultEffort: string | null
	/** Whether thinking can be switched off at all. */
	readonly canDisableThinking: boolean
	/** What the vendor sends for `reasoning_summary`. */
	readonly summary: string | null
	/** The vendor's fixed effort, for models that pin one instead of declaring a set. */
	readonly fixedEffort: string | null
}

interface VendorReasoning {
	readonly supportedEfforts?: readonly string[]
	readonly defaultEffort?: string
	readonly canDisableThinking?: boolean
	readonly summary?: string
	readonly effort?: string
}

/** A model id as the vendor keys it: no provider prefix, no `(level)` effort suffix. */
export function bareCodebuddyModelId(model: unknown): string {
	const raw = String(model ?? "")
	const withoutPrefix = raw.includes("/") ? raw.slice(raw.lastIndexOf("/") + 1) : raw
	// chatCore appends the picked effort as `(level)`; the vendor file keys the bare id.
	return withoutPrefix.replace(/\([^()]+\)\s*$/, "").trim()
}

/**
 * Reads every model's thinking declaration, keyed by bare model id.
 *
 * Null when no product config is on disk, so a machine without CodeBuddy installed keeps
 * using the tables. Models that carry only a fixed `effort` (no `supportedEfforts`) are
 * omitted: they declare one level rather than a set, and the caller treats them as having no
 * selectable levels, which is what "the vendor pins this model's effort" means.
 */
export function readCodebuddyThinkingDeclarations(): Map<
	string,
	CodebuddyThinkingDeclaration
> | null {
	for (const candidate of codebuddyVendorProductPaths()) {
		let raw: string
		try {
			raw = readFileSync(/*turbopackIgnore: true*/ candidate, "utf-8")
		} catch {
			continue
		}
		let parsed: { models?: Array<{ id?: string; reasoning?: VendorReasoning }> }
		try {
			parsed = JSON.parse(raw)
		} catch {
			continue
		}
		const models = Array.isArray(parsed?.models) ? parsed.models : []
		const out = new Map<string, CodebuddyThinkingDeclaration>()
		for (const model of models) {
			if (typeof model?.id !== "string" || !model.id) continue
			const reasoning = model.reasoning
			if (!reasoning || typeof reasoning !== "object") continue
			const efforts = Array.isArray(reasoning.supportedEfforts)
				? reasoning.supportedEfforts.filter((e): e is string => typeof e === "string" && !!e)
				: []
			// A model can pin one effort instead of declaring a set (`{ effort: "high" }`).
			// The CLI treats that as "no selectable levels, this is the effort", so it is
			// carried separately rather than as a one-element set — a one-element set would
			// render a picker with a single choice that cannot be changed.
			const fixedEffort = typeof reasoning.effort === "string" ? reasoning.effort : null
			if (efforts.length === 0 && !fixedEffort) continue
			out.set(model.id, {
				supportedEfforts: efforts,
				defaultEffort: typeof reasoning.defaultEffort === "string" ? reasoning.defaultEffort : null,
				canDisableThinking: reasoning.canDisableThinking === true,
				summary: typeof reasoning.summary === "string" ? reasoning.summary : null,
				fixedEffort,
			})
		}
		if (out.size > 0) return out
	}
	return null
}

/** The effort ladder CodeBuddy orders levels by, from the lowest to the highest. */
const EFFORT_LADDER = ["minimal", "low", "medium", "high", "xhigh", "max"] as const

/**
 * Clamp an effort to what the model supports, the way CodeBuddy's own client does.
 *
 * Mirrors `clampEffortToSupported` from the shipped bundle, because the clamp must happen on
 * our side too: an effort outside `supportedEfforts` is rewritten upstream without telling
 * anyone, so a request saying "max" runs at "high" and the caller never learns. Behaviour:
 *
 *   - no declaration, or an empty set → leave the effort alone (nothing to clamp against)
 *   - already supported              → keep it
 *   - otherwise                      → step down the ladder to the nearest lower supported
 *                                      effort, and only if none is lower, take the lowest
 *
 * Without a declared set, `max`/`xhigh` collapse to `high` — the same fallback the client
 * applies when a model declares no supportedEfforts.
 */
export function clampCodebuddyEffort(
	effort: string,
	declaration: CodebuddyThinkingDeclaration | null | undefined,
): string {
	// A model that pins one effort (e.g. deepseek-v4.1-flash -> "high") always runs
	// at that effort; never leak "auto" or an unsupported level onto the wire.
	if (declaration?.fixedEffort) {
		return declaration.fixedEffort
	}

	const supported = (declaration?.supportedEfforts ?? []).filter(
		(level): level is string => typeof level === "string" && level.length > 0,
	)
	if (supported.length === 0) {
		if (effort === "auto") return declaration?.defaultEffort || "high"
		if (effort === "minimal") return "low"
		if (effort === "max" || effort === "xhigh" || effort === "ultra") return "high"
		if (effort === "low" || effort === "medium" || effort === "high") return effort
		return declaration?.defaultEffort || "high"
	}
	if (effort === "auto") {
		if (declaration?.defaultEffort && supported.includes(declaration.defaultEffort)) {
			return declaration.defaultEffort
		}
		return supported.includes("high") ? "high" : supported[0]
	}
	if (supported.includes(effort)) return effort
	const index = EFFORT_LADDER.indexOf(effort as (typeof EFFORT_LADDER)[number])
	// An effort outside the ladder entirely has no position to step down from.
	if (index < 0) return supported[0]
	for (let i = index - 1; i >= 0; i--) {
		if (supported.includes(EFFORT_LADDER[i])) return EFFORT_LADDER[i]
	}
	// Nothing lower is supported, so the lowest declared effort is the closest available.
	return [...supported].sort(
		(a, b) => EFFORT_LADDER.indexOf(a as never) - EFFORT_LADDER.indexOf(b as never),
	)[0]
}
