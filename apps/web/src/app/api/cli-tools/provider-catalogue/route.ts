/**
 * The model list a CLI tool's own catalogue defines, keyed by the id that tool sends.
 *
 * MITM cards (Antigravity, Kiro) map the ids their IDE sends to a 9Router model. Those ids
 * are the provider's, not 9Router's, so the generic model picker cannot supply them — which
 * is why the cards carried a hand-written list. A hand-written list is a copy of the
 * registry that nothing regenerates: at the time of writing it had drifted by 8 missing
 * Antigravity models and 11 missing Kiro ones, so a model the provider had added could not
 * be mapped at all, and ids it had dropped were still offered.
 *
 * Read them from the provider registry instead. `PROVIDER_MODELS` is built from the same
 * per-provider files the executors use, so the card and the router cannot disagree about
 * which models exist.
 *
 * The session is required explicitly: `dashboardGuard` denies `/api/*` by default, and a
 * path it does not know falls through to that denial — but relying on the guard alone would
 * make this endpoint's safety depend on a list elsewhere, so the check is stated here.
 */
import { getSessionContext } from "@9router/auth/dashboardPermissions"
import { NextResponse } from "next/server"
import { getProviderModels } from "open-sse/config/providerModels"

export const dynamic = "force-dynamic"

/**
 * Provider alias per CLI tool.
 *
 * The registry keys models by the provider's short alias, not by the tool's id: Antigravity
 * is `ag`, Kiro is `kr`, Claude Code is `cc`. A tool whose alias is absent has no
 * registry-backed catalogue, and saying so is better than returning an empty list that
 * reads as "no models exist".
 */
const PROVIDER_ALIAS_BY_TOOL: Record<string, string> = {
	antigravity: "ag",
	kiro: "kr",
	claude: "cc",
}

/**
 * Claude Code's model slots.
 *
 * These four names are Claude Code's own contract — `sonnet`, `opus`, `haiku` are values the
 * CLI accepts for `--model` and `fable` is the fourth slot its settings file understands —
 * so the slots are not ours to discover at runtime. What *is* discoverable is which model
 * each slot should point at, and that was hard-coded to ids that had gone stale: the shipped
 * default for `opus` was `claude-opus-5` while the registry already listed
 * `claude-opus-5-5`. Derive the default from the registry instead, taking the first model of
 * that family, because the provider file is authored newest-first.
 */
const CLAUDE_SLOTS: Array<{ id: string; envKey: string; family: string }> = [
	{ id: "fable", envKey: "ANTHROPIC_DEFAULT_FABLE_MODEL", family: "fable" },
	{ id: "opus", envKey: "ANTHROPIC_DEFAULT_OPUS_MODEL", family: "opus" },
	{ id: "sonnet", envKey: "ANTHROPIC_DEFAULT_SONNET_MODEL", family: "sonnet" },
	{ id: "haiku", envKey: "ANTHROPIC_DEFAULT_HAIKU_MODEL", family: "haiku" },
]

/**
 * The newest registry model whose id names `family`.
 *
 * Registry order is authored newest-first, so the first match is the newest. `claude-haiku-4-5-20251001`
 * is why this matches on a family substring rather than a version parse: its id carries a date,
 * not a version, and a parser would rank it above `claude-haiku-5-5`.
 */
function newestOfFamily<T extends { id?: string; name?: string }>(
	models: T[],
	family: string,
): T | undefined {
	return models.find((model) => typeof model.id === "string" && model.id.includes(family))
}

export async function GET(request: Request) {
	const { session } = await getSessionContext()
	if (!session) {
		return NextResponse.json({ error: "Unauthorized" }, { status: 401 })
	}

	const tool = new URL(request.url).searchParams.get("tool") || ""
	const alias = PROVIDER_ALIAS_BY_TOOL[tool]
	if (!alias) {
		return NextResponse.json({ error: `No provider catalogue for tool "${tool}"` }, { status: 404 })
	}

	const registryModels = getProviderModels(alias).filter(
		(model) => typeof model?.id === "string" && model.id,
	)

	if (tool === "claude") {
		// Slots are fixed by Claude Code; only their default target comes from the registry.
		const slots = CLAUDE_SLOTS.map((slot) => {
			const newest = newestOfFamily(registryModels, slot.family)
			return {
				id: slot.id,
				name: newest?.name || slot.id,
				alias: slot.id,
				envKey: slot.envKey,
				defaultValue: newest ? `${alias}/${newest.id}` : undefined,
			}
		}).filter((slot) => slot.defaultValue)
		return NextResponse.json({ tool, alias, slots, models: slots })
	}

	const models = registryModels.map((model) => ({
		id: model.id,
		name: model.name || model.id,
	}))

	return NextResponse.json({ tool, alias, models })
}
