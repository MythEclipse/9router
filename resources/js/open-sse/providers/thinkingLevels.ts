// Resolve valid thinking levels per model — drives UI level picker (suffix "model(level)").
// Reuses capabilities.js (thinkingFormat/canDisable) so this file only maps format→levels (DRY).

import { matchPattern } from "@/packages/pricing/src/index"
import { resolveKiroEffortPath } from "../config/kiroConstants.ts"
import { getProviderModels } from "../config/providerModels.ts"
import { getCapabilitiesForModel } from "./capabilities.ts"

// Shared level sets (deduped) — verified against provider docs + wire in thinkingUnified.applyFormat.
const L = {
	base: ["none", "low", "medium", "high"], // qwen, step, hunyuan, gemini-budget
	onOff: ["none", "thinking"], // zai (binary), minimax (adaptive)
	openai: ["none", "minimal", "low", "medium", "high", "xhigh"], // GPT-5.x / o-series (no "max")
	levelMax: ["none", "low", "medium", "high", "max"], // kimi
	budgetX: ["none", "low", "medium", "high", "xhigh", "max"], // claude-budget, claude-adaptive
	gemini: ["minimal", "low", "medium", "high"], // gemini-3 thinkingLevel (no disable)
	hiMax: ["none", "high", "max"], // deepseek (low/med→high, xhigh→max)
}

// thinkingFormat → valid selectable levels (source of truth for UI options).
const FORMAT_LEVELS = {
	openai: L.openai,
	"claude-adaptive": L.budgetX,
	"claude-budget": L.budgetX,
	"gemini-level": L.gemini,
	"gemini-budget": L.base,
	zai: L.onOff,
	qwen: L.base,
	kimi: L.levelMax,
	deepseek: L.hiMax,
	commandcode: ["none", "low", "medium", "high", "xhigh", "max"],
	minimax: L.onOff,
	hunyuan: L.base,
	step: L.base,
	nous: L.base,
}

const CODEX_GPT_5_6_LEVELS = ["none", "minimal", "low", "medium", "high", "xhigh", "max"]
// Codex (ChatGPT backend) live wire set. "minimal" is a hard 400 on every model
// the backend serves, and "none" is accepted but absent from both the catalogue
// and the CLI picker, so neither is offered. "ultra" is a client-side level the
// CLI turns into `effort: "max"` before sending; the executor does the same.
const CODEX_LIVE_LEVELS = ["low", "medium", "high", "xhigh", "max"]
const CODEX_LIVE_ULTRA_LEVELS = [...CODEX_LIVE_LEVELS, "ultra"]
const OPENAI_MAX_EFFORT_MODEL = /(?:^|\/)gpt-(?:5\.6|6)(?:[.-]|$)/i
const isOpenAICompatibleNode = (provider) => String(provider || "").startsWith("openai-compatible-")

// Opus/Sonnet 4.6 lack xhigh (Anthropic + Kiro docs) — keep the 4-level+max set.
const CLAUDE_NO_XHIGH = ["none", "low", "medium", "high", "max"]

// Antigravity Claude 5.5 serves low/medium/high/max — no xhigh, and thinking cannot be disabled.
const AG_CLAUDE_5_5_LEVELS = ["low", "medium", "high", "max"]

// Model-name pattern overrides (glob, first match wins) — more precise than format default.
const PATTERN_THINKING = [
	// Antigravity's Gemini 3.8 lane rejects "minimal" with 400 ("Thinking level
	// MINIMAL is not supported for this model") on every tier, so LOW is the floor.
	// This set is what the clamp in thinkingUnified reads: advertising "minimal"
	// makes `reasoning_effort: "none"` map to it and the request dies at the first
	// token. Scoped to the provider because the direct Gemini API is not the same
	// backend and may well accept it — `gemini-3.8-flash` on `gemini` keeps minimal.
	{ provider: "antigravity", pattern: "*gemini-3.8*", levels: ["low", "medium", "high"] },
	// Gemini 4 Neon & Hydrogen support xhigh in addition to low/medium/high (no minimal/none).
	{ pattern: "*gemini-4-neon*", levels: ["low", "medium", "high", "xhigh"] },
	{ pattern: "*gemini-4-hydrogen*", levels: ["low", "medium", "high", "xhigh"] },
	// Gemini 4 (Argon, Carbon) rejects "minimal" with 400 — LOW is the floor; cannot disable thinking.
	{ pattern: "*gemini-4*", levels: ["low", "medium", "high"] },
	// Antigravity Claude 5.5 supports low, medium, high, max (no xhigh, no none).
	{ provider: "antigravity", pattern: "*claude*sonnet-5-5*", levels: AG_CLAUDE_5_5_LEVELS },
	{ provider: "antigravity", pattern: "*claude*sonnet-5.5*", levels: AG_CLAUDE_5_5_LEVELS },
	{ provider: "antigravity", pattern: "*claude*opus-5-5*", levels: AG_CLAUDE_5_5_LEVELS },
	{ provider: "antigravity", pattern: "*claude*opus-5.5*", levels: AG_CLAUDE_5_5_LEVELS },
	{ pattern: "*claude*4.6*", levels: CLAUDE_NO_XHIGH },
	{ pattern: "*claude*4-6*", levels: CLAUDE_NO_XHIGH },
	// Codex serves only the ids in backend-api/codex/models, and all of them share
	// one wire enum: low..max, no "minimal", no "none". gpt-5.6-terra additionally
	// offers the client-side "ultra" level. The registry entries win for the ids
	// it declares; these patterns cover a bare slug sent straight through.
	{ provider: "codex", pattern: "*gpt-6*", levels: CODEX_LIVE_LEVELS },
	{ provider: "codex", pattern: "*gpt-5.6-terra*", levels: CODEX_LIVE_ULTRA_LEVELS },
	{ provider: "codex", pattern: "*gpt-5.6*", levels: CODEX_LIVE_LEVELS },
	{ provider: "codex", pattern: "*gpt-reserve*", levels: CODEX_LIVE_LEVELS },
	{ provider: "codex", pattern: "*codex-auto-review*", levels: CODEX_LIVE_LEVELS },
	{ pattern: "*codex*", levels: ["low", "medium", "high", "xhigh"] }, // codex cannot disable thinking
	// OpenCode Free (oc) MiMo rides the same OpenRouter-backed route as the rest of
	// that lane and takes the full OpenAI effort enum verbatim (probed live: all
	// seven values 200, anything else 400 "Invalid option"), so it owns the entry
	// ahead of the unqualified *mimo*v2.6* one below — that one describes Xiaomi's
	// own API, and its [none..xhigh] set would make max unreachable here (the
	// deepseek wire branch clamps max→high when the declared set lacks it).
	{
		provider: "opencode",
		pattern: "*mimo*v2.6*",
		levels: ["none", "minimal", "low", "medium", "high", "xhigh", "max"],
	},
	// mimo-v2.5-pro on opencode-go rejects reasoning_effort "max" (probed live); v2.5 accepts it.
	{
		provider: "opencode-go",
		pattern: "*mimo*v2.5-pro*",
		levels: ["none", "low", "medium", "high", "xhigh"],
	},
	// Xiaomi's own mimo-v2.6 API (opencode-go/xiaomi-mimo lane, not OpenCode free)
	// takes low|medium|high|xhigh — no none, no max.
	{ provider: "xiaomi-mimo", pattern: "*mimo*v2.6*", levels: ["low", "medium", "high", "xhigh"] },
	{
		provider: "xiaomi-mimo",
		pattern: "*mimo*v2.5*",
		levels: ["none", "low", "medium", "high", "xhigh"],
	},
	// DeepSeek v4.* (Alibaba MaaS, probed live): effort low|medium|high|xhigh|max
	// all 200 via output_config.effort; "none" is a 400 on the anthropic route
	// (disable thinking instead). none kept for the picker = disable.
	// ⚠️ CodeBuddy's per-model effort sets are NOT listed here. It publishes
	// `reasoning.supportedEfforts` per model in its product config, and these hand-written
	// copies had drifted from it on 11 of 16 models (glm-5.2 offered minimal/low/medium that
	// the gateway clamps away, hy4-preview offered five levels where it declares one,
	// gpt-5.5 was switchable when it is not). Server callers read that file and pass the
	// declaration to getThinkingLevels; the dashboard receives the same set as
	// `thinking_levels` on its catalogue row. Models the file does not list (glm-5.1,
	// minimax-m3, kimi-k3-1, deepseek-v4-pro) fall through to the format default below.
	// OpenCode free deepseek-v4.1-flash-free serves exactly low|high|max — pinned
	// ahead of the *deepseek-v4.* catch-all so its declared set wins. Matches both
	// the bare id and the oc/ prefixed id chatCore hands in, including the
	// `(max)` / `(min)` effort suffix chatCore appends.
	{ provider: "opencode", pattern: "*deepseek-v4.1-flash-free*", levels: ["low", "high", "max"] },
	{ provider: "oc", pattern: "*deepseek-v4.1-flash-free*", levels: ["low", "high", "max"] },
	{
		provider: "opencode-zen",
		pattern: "*deepseek-v4.1-flash-free*",
		levels: ["low", "high", "max"],
	},
	{ provider: "ocz", pattern: "*deepseek-v4.1-flash-free*", levels: ["low", "high", "max"] },
	// TokenRouter's deepseek-v4.1-flash-1214-free serves exactly none|low|high|max
	// (400 "reasoning_effort must be one of: none, low, high, max" on medium/xhigh/minimal).
	{
		provider: "tokenrouter",
		pattern: "*deepseek-v4.1-flash*",
		levels: ["none", "low", "high", "max"],
	},
	{
		provider: "tr",
		pattern: "*deepseek-v4.1-flash*",
		levels: ["none", "low", "high", "max"],
	},
	{ pattern: "*deepseek-v4.*", levels: ["none", "low", "medium", "high", "xhigh", "max"] },
	// MiniMax Code (mcode) — adaptive effort via output_config.effort. M3.1
	// always thinks (no none); M3 is switchable with none/high only, per the
	// magpie static catalog. M2.7 pair falls through to the claude-adaptive
	// set minus none (canDisable: false).
	{
		provider: "minimax-code",
		pattern: "MiniMax-M3.1*",
		levels: ["low", "medium", "high", "xhigh", "max"],
	},
	{ provider: "minimax-code", pattern: "MiniMax-M3", levels: ["none", "high"] },
	{
		provider: "minimax-code-global",
		pattern: "MiniMax-M3.1*",
		levels: ["low", "medium", "high", "xhigh", "max"],
	},
	{ provider: "minimax-code-global", pattern: "MiniMax-M3", levels: ["none", "high"] },
]

/**
 * A provider's published thinking contract for one model.
 *
 * Mirrors `capabilities.ts`'s `setCatalogSource` pattern: this module is bundled into the
 * browser (the dashboard imports it), so it must stay free of `node:fs`. The server installs
 * the reader and passes a map in; the client gets the same values as `thinking_levels` on its
 * catalogue rows instead.
 */
export interface ThinkingContract {
	readonly supportedEfforts?: readonly string[]
	readonly canDisableThinking?: boolean
	/** A pinned effort, for models that declare one instead of a set. */
	readonly fixedEffort?: string | null
}

let thinkingContracts: Map<string, ThinkingContract> | null = null
let thinkingContractProviders: Set<string> = new Set()

/**
 * Install the map of published contracts (server only).
 *
 * `providers` limits which providers the map applies to. Without it the lookup is by bare model
 * id alone, so a `glm-5.2` served by a different provider would inherit CodeBuddy's contract —
 * the same id can be a different model with a different effort set elsewhere.
 */
export function setThinkingContracts(
	contracts: Map<string, ThinkingContract> | null,
	providers: Iterable<string> = [],
): void {
	thinkingContracts = contracts
	thinkingContractProviders = new Set(providers)
}

/** A model's published contract, or null when its provider publishes none. */
export function publishedThinkingContract(
	provider: string,
	model: string,
): ThinkingContract | null {
	if (!thinkingContracts) return null
	if (!thinkingContractProviders.has(String(provider || ""))) return null
	const bare = String(model || "")
		.split("/")
		.pop()
	return (bare && thinkingContracts.get(bare)) || null
}

// Returns valid thinking levels for a model, or null when the model has no reasoning.
//
// `declaration` lets a caller pass the model's own published thinking contract. CodeBuddy
// ships one per model in its product config, and the hand-written entries below had drifted
// from it — glm-5.2 offered minimal/low/medium that CodeBuddy clamps away, hy4-preview offered
// five levels where CodeBuddy declares exactly one. Server callers install that contract with
// setThinkingContracts; the dashboard is a client component and cannot touch the filesystem, so
// it receives the same set as `thinking_levels` on the catalogue row instead.
export function getThinkingLevels(provider, model, declaration = null) {
	// Fall back to an installed contract when the caller did not pass one, so the server path
	// (which installs the map once) gets vendor values without threading it through every call.
	if (!declaration) declaration = publishedThinkingContract(provider, model)
	// "ag" is the Antigravity alias; normalize once so provider-scoped pattern entries match either spelling.
	const normalizedProvider = provider === "ag" ? "antigravity" : provider
	if (normalizedProvider === "kiro" && resolveKiroEffortPath(model) === null) return null
	const caps = getCapabilitiesForModel(normalizedProvider, model)
	if (!caps.reasoning) return null
	// A published contract is the authority: it is the set the gateway will actually honour,
	// and the gateway is the one clamping. "none" is offered only when thinking can be
	// switched off — the same rule the format tables get applied below.
	if (declaration?.supportedEfforts?.length) {
		const levels = [...declaration.supportedEfforts]
		if (declaration.canDisableThinking !== false) levels.unshift("none")
		return levels
	}
	// A model that pins one effort (`{ effort: "high" }`) declares no selectable set, and
	// CodeBuddy will run it at that effort whatever the client asks. Returning null hides the
	// picker, which is the honest rendering: there is nothing to choose. Falling through to the
	// table here would offer five levels that are all silently replaced upstream.
	if (declaration?.fixedEffort) return null
	const baseId = String(model || "").replace(/\([^()]+\)\s*$/, "")
	const modelLevels =
		normalizedProvider === "codex"
			? getProviderModels("cx").find((entry) => entry.id === baseId)?.thinkingLevels
			: null
	const hit = PATTERN_THINKING.find(
		(entry) =>
			(!entry.provider || entry.provider === normalizedProvider) && matchPattern(entry.pattern, model),
	)
	let levels =
		modelLevels ||
		hit?.levels ||
		(isOpenAICompatibleNode(normalizedProvider) && OPENAI_MAX_EFFORT_MODEL.test(baseId)
			? CODEX_GPT_5_6_LEVELS
			: null) ||
		FORMAT_LEVELS[caps.thinkingFormat] ||
		L.base
	if (caps.thinkingCanDisable === false) levels = levels.filter((l) => l !== "none")
	return levels
}
