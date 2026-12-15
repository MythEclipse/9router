/**
 * Reads the model catalogue CodeBuddy itself ships, and converts it to the shape this
 * gateway publishes.
 *
 * Why this exists: the gateway was describing CodeBuddy's models from its own generic
 * tables, and those tables describe DeepSeek's public API, not CodeBuddy's. The difference
 * is not cosmetic. Measured against the shipped `product.json` on 2026-12-08:
 *
 *   model                     our table                  CodeBuddy's own file
 *   deepseek-v4.1-flash       $0.14/M in, out 384000     x0.00 credits, out 128000
 *   glm-5.2                   $1.00/M in, out 131072     x0.79 credits, out 48000
 *
 * So the picker advertised a free model as billed, and a 128K-output model as 384K. Neither
 * number came from CodeBuddy. The vendor file is the only authority on what CodeBuddy
 * charges and how much room its models have, so it is the source read here.
 *
 * `maxInputTokens` is not the whole story: CodeBuddy resolves the *effective* budget through
 * `resolveEffectiveContextBudget`, which prefers `contextWindow.defaultLength` and only falls
 * back to `maxInputTokens` when no supported-lengths list is declared. `deepseek-v4.1-flash`
 * declares `[300000, 1000000]` with a default of 300000, so the client actually runs at 300K
 * even though its ceiling is 1M. Reporting the ceiling is why the picker read "1M".
 */
import { readFileSync } from "node:fs"
import os from "node:os"
import path from "node:path"

/** One entry of CodeBuddy's `models` array, as the shipped file declares it. */
interface VendorModel {
	readonly id?: string
	readonly name?: string
	readonly credits?: string
	readonly maxInputTokens?: number
	readonly maxOutputTokens?: number
	readonly supportsToolCall?: boolean
	readonly supportsImages?: boolean
	readonly supportsReasoning?: boolean
	readonly contextWindow?: {
		readonly supportedLengths?: readonly number[]
		readonly defaultLength?: number
	}
}

export interface CodebuddyVendorModel {
	readonly id: string
	readonly name: string
	/** The vendor's own cost text, e.g. `x0.00 credits` for a model it bills nothing for. */
	readonly credits: string
	/**
	 * The context budget CodeBuddy will actually use.
	 *
	 * `defaultLength` when the entry declares one, because that is what
	 * `resolveEffectiveContextBudget` returns; otherwise the ceiling. Reporting the ceiling
	 * for a model that defaults lower overstates the window the client runs at.
	 */
	readonly effectiveContextWindow: number
	readonly maxInputTokens: number
	readonly maxOutputTokens: number
	readonly supportsToolCall: boolean
	readonly supportsImages: boolean
	readonly supportsReasoning: boolean
}

/**
 * Where CodeBuddy keeps its product config.
 *
 * `ACC_PRODUCT_CONFIG_PATH` wins when set, because that is the file a running client reads.
 * Otherwise it is the `product.json` inside the installed package — the same resolution the
 * CLI's own `ClientProductProvider` performs (it looks in `__dirname`, then one and two
 * levels up).
 */
export function codebuddyVendorProductPaths(): string[] {
	const fromEnv = process.env.ACC_PRODUCT_CONFIG_PATH
	if (fromEnv) return [fromEnv]
	const pkg = path.join(
		os.homedir(),
		".local",
		"lib",
		"node_modules",
		"@tencent-ai",
		"codebuddy-code",
	)
	return [
		path.join(pkg, "dist", "product.json"),
		path.join(pkg, "product.json"),
		path.join(pkg, "..", "product.json"),
		path.join(os.homedir(), ".codebuddy", "product.json"),
	]
}

/**
 * Whether a vendor `credits` string says the model bills nothing, e.g. `x0.00 credits`.
 *
 * This is the same test `/v1/models` applies when it publishes `is_free`, kept here so the
 * request path and the catalogue cannot disagree about what "free" means.
 */
const FREE_CREDITS_PATTERN = /\bx?0(?:\.0+)?\s*credits?\b/i

export function isCodebuddyFreeCredits(credits: unknown): boolean {
	return typeof credits === "string" && FREE_CREDITS_PATTERN.test(credits)
}

/**
 * Whether CodeBuddy's own product config lists this model as free (`x0... credits`).
 *
 * The catalogue is the authority, so a missing/unreadable config answers `false`: an unknown
 * model is not proven free and must not be treated as one. Callers use this to decide whether
 * a frequency-limit 429 is the free-model limit; paid and unknown models keep the account.
 */
export function isCodebuddyFreeModel(modelId: string | null | undefined): boolean {
	if (typeof modelId !== "string" || !modelId.trim()) return false
	const bare = modelId.includes("/") ? modelId.slice(modelId.lastIndexOf("/") + 1) : modelId
	const models = readCodebuddyVendorModels()
	if (!models) return false
	const entry =
		models.find((m) => m.id === bare) ?? models.find((m) => m.id.toLowerCase() === bare.toLowerCase())
	return isCodebuddyFreeCredits(entry?.credits)
}

/**
 * Reads the vendor catalogue, or null when no product config is on disk.
 *
 * Null rather than throwing: a machine with CodeBuddy uninstalled is the normal case for
 * every other provider's screen, and an unreadable file must not break the dashboard. The
 * caller keeps its own numbers in that case, which is what it did before this existed.
 */
export function readCodebuddyVendorModels(): CodebuddyVendorModel[] | null {
	for (const candidate of codebuddyVendorProductPaths()) {
		let raw: string
		try {
			raw = readFileSync(/*turbopackIgnore: true*/ candidate, "utf-8")
		} catch {
			continue
		}
		let parsed: { models?: VendorModel[] }
		try {
			parsed = JSON.parse(raw)
		} catch {
			continue
		}
		const models = Array.isArray(parsed?.models) ? parsed.models : []
		const out: CodebuddyVendorModel[] = []
		for (const model of models) {
			if (typeof model?.id !== "string" || !model.id) continue
			const ceiling =
				Number.isFinite(model.maxInputTokens) && (model.maxInputTokens as number) > 0
					? (model.maxInputTokens as number)
					: 0
			const declaredDefault = model.contextWindow?.defaultLength
			// Only honour a default the entry also lists as supported: a default outside its
			// own supported-lengths list is a malformed entry, and the ceiling is the safer
			// claim than a number the client would reject.
			const supported = model.contextWindow?.supportedLengths
			const defaultIsSupported =
				Number.isFinite(declaredDefault) &&
				(declaredDefault as number) > 0 &&
				(!Array.isArray(supported) || supported.includes(declaredDefault as number))
			const effectiveContextWindow = defaultIsSupported ? (declaredDefault as number) : ceiling
			out.push({
				id: model.id,
				name: model.name || model.id,
				credits: typeof model.credits === "string" ? model.credits : "",
				effectiveContextWindow,
				maxInputTokens: ceiling,
				maxOutputTokens:
					Number.isFinite(model.maxOutputTokens) && (model.maxOutputTokens as number) > 0
						? (model.maxOutputTokens as number)
						: 0,
				supportsToolCall: model.supportsToolCall !== false,
				supportsImages: model.supportsImages === true,
				supportsReasoning: model.supportsReasoning === true,
			})
		}
		if (out.length > 0) return out
	}
	return null
}
