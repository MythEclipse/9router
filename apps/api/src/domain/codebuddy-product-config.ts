/**
 * The model catalogue CodeBuddy reads, in CodeBuddy's own shape.
 *
 * CodeBuddy's picker is not driven by `/v1/models`. It reads a product config file — the
 * one named by `ACC_PRODUCT_CONFIG_PATH`, or the `product.json` it ships with — and renders
 * three columns straight from each entry:
 *
 *   Cost      <- `credits`, a display string ("x0.34 credits", "x0.00 credits")
 *   Reasoning <- `supportsReasoning`
 *   Context   <- `maxInputTokens`
 *
 * The shipped file lists 22 fixed models, so the picker can only ever show those, and its
 * `credits` strings carry no real money. This module builds the same shape from this
 * install's live catalogue plus `@9router/pricing`, so a model that bills nothing reads
 * "FREE" and a paid one reads its actual $/1M rates.
 *
 * The rate text goes into `credits` because that is the field the picker renders in the Cost
 * column — the one place the operator looks. `description` is left to the caller.
 */
import type { ModelPricing } from "@9router/pricing"
import type { CodebuddyVendorModel } from "./codebuddy-vendor-catalogue"

/** One entry of CodeBuddy's `models` array, as far as the picker reads it. */
export interface CodebuddyModelEntry {
	readonly id: string
	readonly name: string
	readonly credits: string
	readonly maxInputTokens: number
	readonly maxOutputTokens: number
	readonly supportsToolCall: boolean
	readonly supportsImages: boolean
	readonly supportsReasoning: boolean
	readonly descriptionEn?: string
	readonly isDefault?: boolean
}

/** A model this install can route, as gathered from its own catalogue. */
export interface CatalogueModel {
	readonly id: string
	readonly name?: string
	readonly contextLength?: number
	readonly maxOutput?: number
	readonly capabilities?: Record<string, unknown>
	readonly pricing?: ModelPricing | null
	readonly isFree?: boolean
	/**
	 * The vendor's own cost text, when the vendor is the authority on its pricing.
	 *
	 * CodeBuddy publishes a `credits` string per model in its product config, and that string
	 * is what its picker renders. Where it exists it replaces a resolved rate: the generic
	 * pricing tables describe the public model APIs, not CodeBuddy's billing, and quoted a
	 * model it gives away free as $0.14/M.
	 */
	readonly vendorCredits?: string
	/** Set for combos, whose cost depends on the member the fallback chain picks. */
	readonly pricingVaries?: boolean
}

/**
 * CodeBuddy's own defaults, used when a model declares no limits.
 *
 * They are the shipped `product.json` values for `default-model`, which is the entry a
 * client falls back to when nothing else is selected. Reusing them keeps an entry with no
 * declared window from claiming a limit this install never verified.
 */
export const CODEBUDDY_DEFAULT_MAX_INPUT = 176_000
export const CODEBUDDY_DEFAULT_MAX_OUTPUT = 24_000

/**
 * Renders a rate as the Cost column text.
 *
 * Free is spelled out rather than shown as `$0.00` because the two read very differently at a
 * glance, and "is this one costing me anything" is the question the column exists to answer.
 * A model with no resolved pricing says so instead of implying it is free — silence and
 * "free" are not the same claim.
 */
export function formatCredits(
	pricing: ModelPricing | null | undefined,
	options: { varies?: boolean; vendorCredits?: string } = {},
): string {
	// A combo has no single rate; saying "varies" is true, where a number would be a guess.
	if (options.varies) return "varies by model"
	// The vendor's own text wins where it exists. It is the only statement of what this
	// vendor actually bills, and the generic tables describe the public model API instead —
	// they priced `deepseek-v4.1-flash` at $0.14/M when CodeBuddy gives it away.
	if (typeof options.vendorCredits === "string" && options.vendorCredits.trim()) {
		return options.vendorCredits.trim()
	}
	if (!pricing) return "unknown"
	const { input, output } = pricing
	if (input === 0 && output === 0) return "FREE"
	const money = (rate: number) => `$${rate.toFixed(2)}`
	return `${money(input)}/M in · ${money(output)}/M out`
}

/**
 * Builds one CodeBuddy entry.
 *
 * `maxInputTokens` is what the picker prints as Context, so an undeclared window falls back to
 * CodeBuddy's default rather than 0 — a 0 there renders as an empty Context column and reads
 * as a broken entry rather than an unknown one.
 */
export function toCodebuddyEntry(
	model: CatalogueModel,
	options: { isDefault?: boolean } = {},
): CodebuddyModelEntry {
	const caps = model.capabilities ?? {}
	const maxInputTokens =
		Number.isFinite(model.contextLength) && (model.contextLength as number) > 0
			? (model.contextLength as number)
			: CODEBUDDY_DEFAULT_MAX_INPUT
	const maxOutputTokens =
		Number.isFinite(model.maxOutput) && (model.maxOutput as number) > 0
			? (model.maxOutput as number)
			: CODEBUDDY_DEFAULT_MAX_OUTPUT

	return {
		id: model.id,
		name: model.name || model.id,
		credits: formatCredits(model.pricing, {
			varies: model.pricingVaries,
			vendorCredits: model.vendorCredits,
		}),
		maxInputTokens,
		maxOutputTokens,
		supportsToolCall: caps.tools !== false,
		supportsImages: caps.vision === true,
		supportsReasoning: caps.reasoning === true || caps.thinking === true,
		...(options.isDefault ? { isDefault: true } : {}),
	}
}

/**
 * Builds the whole catalogue, marking exactly one entry as the default.
 *
 * CodeBuddy resolves "auto" to the entry flagged `isDefault`; a file with no flag leaves the
 * client without a default and a file with two is ambiguous, so this picks the first and
 * flags only it.
 */
export function buildCodebuddyCatalogue(models: readonly CatalogueModel[]): CodebuddyModelEntry[] {
	return models.map((model, index) => toCodebuddyEntry(model, { isDefault: index === 0 }))
}

/**
 * Builds the catalogue from model ids alone, resolving caps and rates on the server.
 *
 * The card sends ids; everything that decides what the picker shows — context window, vision
 * and reasoning support, and the Cost text — is resolved here. Doing it in the browser would
 * mean shipping the whole pricing table to the client and letting a stale build state a price
 * the gateway no longer charges.
 */
export function catalogueFromModelIds(
	ids: readonly string[],
	deps: {
		readonly capabilities: (provider: string, model: string) => Record<string, unknown> | undefined
		readonly pricing: (provider: string, model: string) => ModelPricing | null | undefined
		/**
		 * CodeBuddy's own catalogue, keyed by bare model id.
		 *
		 * When an id is present here, its window and cost text replace whatever the generic
		 * tables resolved. Those tables describe the public DeepSeek/GLM APIs, not what
		 * CodeBuddy charges or allows — measured 2026-12-08, they quoted
		 * `deepseek-v4.1-flash` at $0.14/M with 384K output where CodeBuddy's file says
		 * `x0.00 credits` and 128K, and reported its 1M ceiling where the client actually
		 * runs at the declared 300K default.
		 */
		readonly vendor?: (bareModelId: string) => CodebuddyVendorModel | undefined
	},
): CodebuddyModelEntry[] {
	const seen = new Set<string>()
	const models: CatalogueModel[] = []

	for (const raw of ids) {
		const id = typeof raw === "string" ? raw.trim() : ""
		if (!id || seen.has(id)) continue
		seen.add(id)

		// A model id is `alias/model`; the alias is what the pricing and capability tables
		// key on. An id with no slash is used whole, matching how the gateway routes it.
		const slash = id.indexOf("/")
		const provider = slash > 0 ? id.slice(0, slash) : id
		const bare = slash > 0 ? id.slice(slash + 1) : id
		const caps = deps.capabilities(provider, id) ?? {}
		// A combo has no single rate — the fallback chain decides — so it is flagged rather
		// than priced from whichever member happened to match first.
		const isCombo = provider === "combo"
		const vendorModel = isCombo ? undefined : deps.vendor?.(bare)

		if (vendorModel) {
			models.push({
				id,
				name: vendorModel.name,
				contextLength: vendorModel.effectiveContextWindow || undefined,
				maxOutput: vendorModel.maxOutputTokens || undefined,
				capabilities: {
					...caps,
					tools: vendorModel.supportsToolCall,
					vision: vendorModel.supportsImages,
					reasoning: vendorModel.supportsReasoning,
				},
				pricing: null,
				vendorCredits: vendorModel.credits,
			})
			continue
		}

		models.push({
			id,
			contextLength: typeof caps.contextWindow === "number" ? caps.contextWindow : undefined,
			maxOutput: typeof caps.maxOutput === "number" ? caps.maxOutput : undefined,
			capabilities: caps,
			pricing: isCombo ? null : (deps.pricing(provider, id) ?? null),
			pricingVaries: isCombo,
		})
	}

	return buildCodebuddyCatalogue(models)
}

/**
 * The product config document CodeBuddy reads.
 *
 * Only `models` is overridden. Everything else the shipped `product.json` carries —
 * endpoint, authentication, agents, prompts, tools — is left to the file already on disk,
 * which is why the writer merges into the existing document rather than replacing it: a
 * config that dropped those keys would be a client that cannot start.
 */
export function withCodebuddyModels(
	existing: Record<string, unknown>,
	models: readonly CodebuddyModelEntry[],
): Record<string, unknown> {
	return { ...existing, models: [...models] }
}
