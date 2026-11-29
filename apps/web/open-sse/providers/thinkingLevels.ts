// Resolve valid thinking levels per model — drives UI level picker (suffix "model(level)").
// Reuses capabilities.js (thinkingFormat/canDisable) so this file only maps format→levels (DRY).

import { matchPattern } from "@9router/pricing"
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
	// ⚠️ The codebuddy-cn exact ids below MUST stay above this unqualified glob —
	// PATTERN_THINKING is first-match-wins, so a later provider-qualified entry
	// would never fire for dotted ids like deepseek-v4.1-flash.
	{ provider: "codebuddy-cn", pattern: "deepseek-v4-pro", levels: ["low", "high", "xhigh"] },
	{ provider: "codebuddy-cn", pattern: "deepseek-v4.1-flash", levels: ["low", "high", "max"] },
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
	{ pattern: "*deepseek-v4.*", levels: ["none", "low", "medium", "high", "xhigh", "max"] },
	// codebuddy-cn per-model effort sets — the server's product-config payload
	// publishes `reasoning.supportedEfforts` per model. NOTE: the chat endpoint
	// accepts any level you send (probed none/minimal/low/medium/high/xhigh/max
	// → all 200), but values outside a model's supportedEfforts are silently
	// clamped, so the declared set stays authoritative for the picker. Models
	// that publish no supportedEfforts (glm-5.1 / kimi-k3-1 / minimax-m3)
	// fall through to the openai format default.
	{ provider: "codebuddy-cn", pattern: "glm-5.3", levels: ["low", "high", "max"] },
	{ provider: "codebuddy-cn", pattern: "glm-5.3-flash", levels: ["low", "high", "max"] },
	{ provider: "codebuddy-cn", pattern: "glm-5.2", levels: ["high", "xhigh"] },
	{ provider: "codebuddy-cn", pattern: "kimi-k2.8-preview", levels: ["low", "medium", "high"] },
	{ provider: "codebuddy-cn", pattern: "hy3", levels: ["low", "high"] },
	{ provider: "codebuddy-cn", pattern: "hy4-preview", levels: ["high"] },
	// codebuddy-intl rides the same gateway catalog, so its deepseek levels match.
	{ provider: "codebuddy-intl", pattern: "deepseek-v4*", levels: ["low", "high", "xhigh"] },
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

// Returns valid thinking levels for a model, or null when the model has no reasoning.
export function getThinkingLevels(provider, model) {
	// "ag" is the Antigravity alias; normalize once so provider-scoped pattern entries match either spelling.
	const normalizedProvider = provider === "ag" ? "antigravity" : provider
	if (normalizedProvider === "kiro" && resolveKiroEffortPath(model) === null) return null
	const caps = getCapabilitiesForModel(normalizedProvider, model)
	if (!caps.reasoning) return null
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
