/**
 * Build Cursor / Claude default combo presets.
 * Combo names match client-native model IDs (no provider prefix);
 * each is seeded with the matching prefixed 9router model so routing works.
 */

import { getProviderModels } from "open-sse/config/providerModels"
import { CLI_TOOLS, type CLIToolEntry } from "@/shared/constants/cliTools"

export const VALID_COMBO_NAME_REGEX = /^[a-zA-Z0-9_.-]+$/
export const PRESET_SOURCES = new Set(["cursor", "claude"])

const CURSOR_ALIAS = "cu"
const CLAUDE_ALIAS = "cc"

/**
 * The four role aliases Claude Code accepts, in the order its settings file lists them.
 *
 * These names are the CLI's contract — it resolves `--model sonnet` and the matching
 * `ANTHROPIC_DEFAULT_*_MODEL` variables itself — so the set cannot be discovered from the
 * provider registry. Only the model each points at comes from the registry.
 */
const CLAUDE_ROLE_FAMILIES = ["fable", "opus", "sonnet", "haiku"]

/**
 * The model each Claude Code alias resolves to when the alias is not a model id.
 *
 * `default` and `opusplan` are Claude Code's own alias names, so they cannot be discovered
 * from the registry — but the model they point at can, and hard-coding it went stale: the
 * shipped `opusplan` target was `claude-opus-5` while the registry already listed
 * `claude-opus-5-5`. Resolve through the registry, newest-first, so a provider release
 * moves the alias with it.
 */
function newestClaudeModel(family: string): string | null {
	const models = getProviderModels(CLAUDE_ALIAS)
	const newest = models.find((model) => typeof model?.id === "string" && model.id.includes(family))
	return newest ? `${CLAUDE_ALIAS}/${newest.id}` : null
}

/**
 * @param {string} name
 * @returns {boolean}
 */
export function isValidComboPresetName(name) {
	return typeof name === "string" && name.length > 0 && VALID_COMBO_NAME_REGEX.test(name)
}

/**
 * @param {string} name
 * @param {string[]} models
 * @param {Set<string>} [seen]
 * @returns {{ name: string, models: string[] }|null}
 */
function pushItem(name, models, seen) {
	if (!isValidComboPresetName(name)) return null
	if (seen?.has(name)) return null
	if (!Array.isArray(models) || models.length === 0) return null
	seen?.add(name)
	return { name, models }
}

/**
 * @param {Array<{id?: string}|string>} modelList
 * @param {string} providerAlias
 * @param {Set<string>} seen
 * @returns {{ name: string, models: string[] }[]}
 */
function itemsFromProviderModels(modelList, providerAlias, seen) {
	const out = []
	for (const entry of modelList || []) {
		const id = typeof entry === "string" ? entry : entry?.id
		if (!id) continue
		const item = pushItem(id, [`${providerAlias}/${id}`], seen)
		if (item) out.push(item)
	}
	return out
}

/**
 * Build Cursor default presets.
 * Prefer live catalog when provided; otherwise static cu registry.
 * @param {{ liveModels?: Array<{id: string}|string> }} [opts]
 * @returns {{ name: string, models: string[] }[]}
 */
export function buildCursorPresetItems(opts: { liveModels?: Array<{ id: string } | string> } = {}) {
	const seen = new Set()
	const live = Array.isArray(opts.liveModels) ? opts.liveModels : null
	if (live?.length) {
		return itemsFromProviderModels(live, CURSOR_ALIAS, seen)
	}
	return itemsFromProviderModels(getProviderModels(CURSOR_ALIAS), CURSOR_ALIAS, seen)
}

/**
 * Build Claude default presets from cc registry + Claude Code aliases.
 * @returns {{ name: string, models: string[] }[]}
 */
export function buildClaudePresetItems() {
	const seen = new Set()
	const out = itemsFromProviderModels(getProviderModels(CLAUDE_ALIAS), CLAUDE_ALIAS, seen)

	const claudeTool: CLIToolEntry = CLI_TOOLS.claude || ({} as CLIToolEntry)

	// The four role aliases Claude Code understands, each pointing at the newest model of its
	// family. These used to be carried as `defaultModels` entries in the tool constants; the
	// list was a copy of the registry and its targets had gone stale (`opus` pointed at
	// `claude-opus-5` when `claude-opus-5-5` was already published). Deriving them keeps the
	// aliases — which are Claude Code's own contract and must exist — while letting the
	// target follow the registry.
	for (const role of CLAUDE_ROLE_FAMILIES) {
		const target = newestClaudeModel(role)
		if (!target) continue
		const item = pushItem(role, [target], seen)
		if (item) out.push(item)
	}

	for (const alias of claudeTool.modelAliases || []) {
		if (seen.has(alias)) continue
		const target =
			alias === "default"
				? newestClaudeModel("sonnet")
				: alias === "opusplan"
					? newestClaudeModel("opus")
					: null
		if (!target) continue
		const item = pushItem(alias, [target], seen)
		if (item) out.push(item)
	}

	return out
}

/**
 * @param {"cursor"|"claude"} source
 * @param {{ liveModels?: Array<{id: string}|string>, existingNames?: Iterable<string> }} [opts]
 * @returns {{ name: string, models: string[], exists: boolean }[]}
 */
export function buildPresetItems(
	source: "cursor" | "claude",
	opts: {
		liveModels?: Array<{ id: string } | string>
		existingNames?: Iterable<string>
	} = {},
) {
	if (!PRESET_SOURCES.has(source)) return []

	const items =
		source === "cursor"
			? buildCursorPresetItems({ liveModels: opts.liveModels })
			: buildClaudePresetItems()

	const existing = new Set(opts.existingNames || [])
	return items.map((item) => ({
		...item,
		exists: existing.has(item.name),
	}))
}
