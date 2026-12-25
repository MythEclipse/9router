// Unified thinking normalization: extract client intent → apply provider-native format.
// Config-driven: thinking format/limits come from capabilities.js + registry transport,
// never hardcoded per-model here. See .docs/thinking/plan.md MATRIX VI-A.

import { getCapabilitiesForModel } from "../../providers/capabilities.ts"
import { PROVIDERS } from "../../providers/index.ts"
import { isMuseSparkModel } from "../../providers/models/helpers.ts"
import type { TransportConfig } from "../../providers/schema.ts"
import { getThinkingLevels } from "../../providers/thinkingLevels.ts"
import {
	budgetToLevel,
	effortToBudget,
	effortToThinkingLevel,
	LEVEL_TO_BUDGET,
} from "./thinking.ts"

// Map a target wire-format to its native thinking format (when capability has none).
const FORMAT_TO_NATIVE = {
	openai: "openai",
	"openai-responses": "openai",
	"openai-response": "openai",
	codex: "openai",
	claude: "claude-budget",
	gemini: "gemini-budget",
	vertex: "gemini-budget",
	antigravity: "gemini-budget",
	kiro: "kiro",
	commandcode: "commandcode",
}

// Strip a trailing thinking suffix "model(value)" → "model" (no-op when absent).
export function stripThinkingSuffix(model) {
	if (typeof model !== "string") return model
	const m = model.match(/^(.*)\([^()]+\)\s*$/)
	return m ? m[1].trim() : model
}

// Parse model-name suffix "model(value)" → { cleanModel, override }.
// value: level name (high) | number (8192) | auto | none. null override when absent.
export function parseSuffix(model) {
	if (typeof model !== "string") return { cleanModel: model, override: null }
	const m = model.match(/^(.*)\(([^()]+)\)\s*$/)
	if (!m) return { cleanModel: model, override: null }
	const cleanModel = m[1].trim()
	const raw = m[2].trim().toLowerCase()
	if (raw === "none" || raw === "off") return { cleanModel, override: { mode: "none" } }
	if (raw === "auto") return { cleanModel, override: { mode: "auto" } }
	if (raw === "ultra") return { cleanModel, override: { mode: "level", level: raw } }
	if (/^\d+$/.test(raw)) return { cleanModel, override: { mode: "budget", budget: Number(raw) } }
	if (LEVEL_TO_BUDGET[raw] !== undefined)
		return { cleanModel, override: { mode: "level", level: raw } }
	return { cleanModel, override: null }
}

// Extract unified thinking intent from a request body (post-translation, mixed shapes).
// Returns { mode, budget?, level? } or null when no thinking intent present.
export function extractThinking(body) {
	if (!body || typeof body !== "object") return null

	// Claude output_config.effort (explicit) - priority over adaptive thinking
	const oc = body.output_config?.effort
	if (typeof oc === "string" && oc) {
		const e = oc.toLowerCase()
		if (e === "none" || e === "off") return { mode: "none" }
		if (e === "auto") return { mode: "auto" }
		return { mode: "level", level: e }
	}

	// OpenAI chat / Responses shape - check effort first (zai sends both thinking object and reasoning.effort)
	const effort =
		body.reasoning_effort ?? (typeof body.reasoning === "object" ? body.reasoning?.effort : null)
	if (typeof effort === "string" && effort) {
		const e = effort.toLowerCase()
		if (e === "none" || e === "off") return { mode: "none" }
		if (e === "auto") return { mode: "auto" }
		return { mode: "level", level: e }
	}

	// Claude shape
	const t = body.thinking
	if (t && typeof t === "object") {
		if (t.type === "disabled") return { mode: "none" }
		if (t.type === "adaptive" || t.type === "enabled") {
			const budget = Number(t.budget_tokens)
			if (Number.isFinite(budget) && budget > 0) return { mode: "budget", budget }
			return { mode: "auto" }
		}
	}

	// Gemini shape (top-level, generationConfig, or request envelope)
	const tc =
		body.thinkingConfig ||
		body.generationConfig?.thinkingConfig ||
		body.request?.generationConfig?.thinkingConfig
	if (tc && typeof tc === "object") {
		if (typeof tc.thinkingLevel === "string")
			return { mode: "level", level: tc.thinkingLevel.toLowerCase() }
		const tb = Number(tc.thinkingBudget)
		if (Number.isFinite(tb)) {
			if (tb === 0) return { mode: "none" }
			if (tb < 0) return { mode: "auto" }
			return { mode: "budget", budget: tb }
		}
	}

	// Qwen shape
	if (body.enable_thinking === false) return { mode: "none" }
	if (body.enable_thinking === true) {
		const tb = Number(body.thinking_budget)
		if (Number.isFinite(tb) && tb > 0) return { mode: "budget", budget: tb }
		return { mode: "auto" }
	}

	return null
}

// Capture thinking intent from a body before format translation strips it.
// Besides the effort, records whether an OpenAI-shaped client wants the thinking
// text itself: Claude returns it only with thinking.display "summarized", a field
// OpenAI has no equivalent for, so the intent cannot survive translation on its own.
export function captureThinking(body) {
	const cfg = extractThinking(body)
	if (!cfg || cfg.mode === "none") return cfg
	const display = openAIThinkingDisplay(body)
	return display ? { ...cfg, display } : cfg
}

function openAIThinkingDisplay(body) {
	// Responses API: reasoning.summary is the explicit request for reasoning text.
	if (body.reasoning && typeof body.reasoning === "object") {
		const summary = body.reasoning.summary
		return typeof summary === "string" && summary && summary !== "none" ? "summarized" : undefined
	}
	// Chat Completions has no summary knob. A client setting reasoning_effort is
	// asking for reasoning, and reasoning_content is how it would receive it.
	if (typeof body.reasoning_effort === "string") return "summarized"
	return undefined
}

const NATIVE_ONLY_FORMATS = new Set([
	"gemini-level",
	"gemini-budget",
	"claude-budget",
	"claude-adaptive",
	"kiro",
])

// Self-hosted gateways (vLLM/SGLang) validate thinking.budget_tokens; first-party
// DeepSeek ignores it. Only dynamic compat nodes opt into the passthrough.
const isOpenAICompatibleNode = (provider: unknown) =>
	String(provider || "").startsWith("openai-compatible-")

/** Transport entry as declared by the registry, including its thinking shape. */
type ProviderTransport = TransportConfig & { thinkingFormat?: string }

/**
 * Multi-endpoint transports for a provider.
 *
 * Registry entries declare `transports` as an array, but the shared
 * TransportConfig type still describes it as a record, so narrow once here
 * rather than casting at every call site.
 */
function providerTransports(provider: string): ProviderTransport[] {
	const transports = PROVIDERS[provider]?.transports
	return Array.isArray(transports) ? (transports as unknown as ProviderTransport[]) : []
}

function resolveFormat(targetFormat, model, provider) {
	if (targetFormat === "commandcode") return "commandcode"
	// A multi-endpoint provider can declare, per transports[] entry, the thinking shape that
	// endpoint accepts. It wins over the model's thinkingFormat, which describes the Chat wire:
	// strict /responses upstreams (Meta, OpenCode Go) reject Chat-shaped reasoning_effort /
	// thinking:{type} and need reasoning:{effort,summary} instead.
	const transportFmt = provider
		? providerTransports(provider).find((t) => t.format === targetFormat)?.thinkingFormat
		: null
	if (transportFmt) return transportFmt
	const providerFmt = provider ? PROVIDERS[provider]?.thinkingFormat : null
	if (providerFmt) return providerFmt
	const caps = getCapabilitiesForModel(provider, model)
	// Antigravity's Claude lane is a Gemini-shaped envelope, so the adaptive/budget thinking
	// shapes have to be translated to the gemini level/budget wire instead of claude's own.
	if (targetFormat === "antigravity") {
		if (caps.thinkingFormat === "claude-adaptive") return "gemini-level"
		if (caps.thinkingFormat === "claude-budget") return "gemini-budget"
	}
	const isOpenAIWire = targetFormat === "openai" || targetFormat === "openai-responses"
	if (caps.thinkingFormat && !(isOpenAIWire && NATIVE_ONLY_FORMATS.has(caps.thinkingFormat))) {
		// Muse (Meta) strict Responses API rejects top-level reasoning_effort and
		// requires nested reasoning: { effort, summary }. Other upstreams keep Chat-shaped effort.
		if (provider === "muse" && targetFormat === "openai-responses") {
			return "openai-responses"
		}
		return caps.thinkingFormat
	}
	return FORMAT_TO_NATIVE[targetFormat] || "openai"
}

// Convert unified config to a budget number (for budget-based formats).
function toBudget(cfg, range) {
	let budget
	if (cfg.mode === "budget") budget = cfg.budget
	else if (cfg.mode === "level") budget = effortToBudget(cfg.level)
	else if (cfg.mode === "auto") return -1
	if (!Number.isFinite(budget)) return undefined
	if (range) {
		if (range.min != null && budget < range.min) budget = range.min
		if (range.max != null && budget > range.max) budget = range.max
	}
	return budget
}

// Convert unified config to a discrete level string.
function toLevel(cfg) {
	if (cfg.mode === "level") return cfg.level
	if (cfg.mode === "budget") return budgetToLevel(cfg.budget) || "medium"
	if (cfg.mode === "auto") return "auto"
	return null
}

function normalizeOpenAILevel(level, supportedLevels, maxAsXhigh = false) {
	if (maxAsXhigh && level === "max" && supportedLevels?.includes("xhigh")) return "xhigh"
	if (level !== "max" && level !== "ultra") return level
	if (supportedLevels?.includes(level)) return level
	if (level === "ultra" && supportedLevels?.includes("max")) return "max"
	// "max" rejected by this backend → clamp to "high", never "xhigh"
	// (Claude Opus/Sonnet 4.6 reject xhigh with 400).
	// Note: level availability alone cannot decide this — opencode-go/mimo-v2.6-flash
	// advertises xhigh yet must still clamp max→high (regression guard in
	// opencode-free-deepseek-effort.test.ts), so the clamp stays conservative.
	return "high"
}

function toGeminiThinkingLevel(cfg, supportedLevels) {
	const raw = (cfg.mode === "auto" ? "high" : toLevel(cfg) || "high").toLowerCase()
	const level = raw === "ultra" ? "max" : raw
	// Honor the model's own tier ladder instead of collapsing through effortToThinkingLevel:
	// Hydrogen/Neon serve xhigh, Antigravity Claude 5.5 serves max, and anything the model
	// does not advertise steps down to high rather than jumping to the floor.
	if (supportedLevels?.length) {
		if (supportedLevels.includes(level)) return level
		if (level === "max" && supportedLevels.includes("xhigh")) return "xhigh"
		if ((level === "max" || level === "xhigh") && supportedLevels.includes("high")) return "high"
	}
	return effortToThinkingLevel(level)
}

function toKimiReasoningEffort(cfg) {
	const level = toLevel(cfg)
	if (level === "auto") return "high"
	if (level === "minimal") return "low"
	if (level === "xhigh") return "max"
	if (["low", "medium", "high", "max"].includes(level)) return level
	return null
}

function normalizeTokenrouterLevel(level, supportedLevels) {
	if (!level || level === "auto") return null
	const normalized = level === "minimal" ? "low" : level === "ultra" ? "max" : level
	if (supportedLevels?.length) {
		if (supportedLevels.includes(normalized)) return normalized
		if (normalized === "medium") {
			if (supportedLevels.includes("high")) return "high"
			if (supportedLevels.includes("low")) return "low"
		}
		if (normalized === "xhigh") {
			if (supportedLevels.includes("max")) return "max"
			if (supportedLevels.includes("high")) return "high"
		}
		if (normalized === "max") {
			if (supportedLevels.includes("xhigh")) return "xhigh"
			if (supportedLevels.includes("high")) return "high"
		}
		if (normalized === "low" && supportedLevels.includes("high")) return "high"
		const fallback = supportedLevels.find((l) => l !== "none" && l !== "minimal")
		return fallback || null
	}
	return normalized
}

const GEMINI_LEVEL_OUTPUT_FLOOR = {
	minimal: 4096,
	low: 8192,
	medium: 16384,
	high: 65535,
}

function geminiBudgetOutputFloor(budget) {
	if (budget === -1) return 32768
	if (!Number.isFinite(budget)) return 32768
	if (budget <= 1024) return 8192
	if (budget <= 8192) return 16384
	if (budget <= 24576) return 32768
	return 65535
}

function geminiLevelOutputFloor(level) {
	return GEMINI_LEVEL_OUTPUT_FLOOR[level] || GEMINI_LEVEL_OUTPUT_FLOOR.high
}

// Gemini nests thinkingConfig under generationConfig. antigravity wraps
// the whole request in a { request: { generationConfig } } envelope - target the
// envelope's generationConfig when present, else the top-level one.
function getGeminiGenerationConfig(body) {
	if (body.request && typeof body.request === "object") {
		if (!body.request.generationConfig || typeof body.request.generationConfig !== "object") {
			body.request.generationConfig = {}
		}
		return body.request.generationConfig
	}
	if (!body.generationConfig || typeof body.generationConfig !== "object") {
		body.generationConfig = {}
	}
	return body.generationConfig
}

function setGeminiThinking(body, tc) {
	const gc = getGeminiGenerationConfig(body)
	gc.thinkingConfig = tc
}

function ensureGeminiOutputFloor(body, floor, caps) {
	const cap = Number.isFinite(caps?.maxOutput) ? caps.maxOutput : floor
	const target = Math.min(floor, cap)
	const gc = getGeminiGenerationConfig(body)
	const current = Number(gc.maxOutputTokens)
	if (!Number.isFinite(current) || current < target) {
		gc.maxOutputTokens = target
	}
}

// Strip every known thinking field from a body (used before re-applying / when unsupported).
function stripAll(body) {
	delete body.thinking
	delete body.reasoning_effort
	delete body.reasoning
	delete body.thinkingConfig
	delete body.enable_thinking
	delete body.thinking_budget
	delete body.output_config
	if (body.generationConfig) delete body.generationConfig.thinkingConfig
	if (body.request?.generationConfig) delete body.request.generationConfig.thinkingConfig
	if (body.params && typeof body.params === "object") {
		delete body.params.reasoning_effort
		delete body.params.thinking
	}
}

// Apply unified thinking config to body in the resolved provider-native format.
function applyFormat(
	fmt,
	body,
	cfg,
	caps,
	supportedLevels,
	display,
	model,
	targetFormat,
	budgetPassthrough = false,
) {
	const none = cfg.mode === "none"
	const canDisable = caps.thinkingCanDisable !== false
	const maxAsXhigh = targetFormat === "openai-responses" && isMuseSparkModel(model)
	// Model cannot disable thinking → clamp "none" to minimal effort instead.
	const eff = none && !canDisable ? { mode: "level", level: "minimal" } : cfg

	switch (fmt) {
		case "openai": {
			if (none && canDisable) {
				body.reasoning_effort = "none"
				break
			}
			const level = toLevel(eff)
			if (level) body.reasoning_effort = normalizeOpenAILevel(level, supportedLevels, maxAsXhigh)
			break
		}
		case "openai-responses": {
			// The Responses API nests effort: reasoning:{effort,summary}. A top-level
			// reasoning_effort is rejected by strict upstreams (Meta: "unknown
			// parameter `reasoning_effort`"). "none" is expressed by omitting reasoning.
			if (none && canDisable) {
				delete body.reasoning
				break
			}
			const level = toLevel(eff)
			if (level) {
				const current =
					body.reasoning && typeof body.reasoning === "object" && !Array.isArray(body.reasoning)
						? body.reasoning
						: {}
				body.reasoning = {
					...current,
					effort: normalizeOpenAILevel(level, supportedLevels, maxAsXhigh),
				}
				if (!body.reasoning.summary) body.reasoning.summary = "auto"
			}
			delete body.reasoning_effort
			break
		}
		case "claude-adaptive": {
			if (none && canDisable) {
				body.thinking = { type: "disabled" }
				break
			}
			const level = toLevel(eff)
			// Models that can disable thinking need the explicit adaptive switch.
			// Permanently adaptive models such as Fable 5.1 accept effort directly. Claude
			// ones still get the switch when it carries a requested display: display
			// defaults to "omitted" there, so dropping it hides the thinking text. A
			// thinking-off request (clamped to minimal) asks for no thinking text.
			if (canDisable) body.thinking = { type: "adaptive", ...(display ? { display } : {}) }
			else if (display && level !== "minimal" && /claude/i.test(model))
				body.thinking = { type: "adaptive", display }
			else delete body.thinking
			// xhigh is model-gated (Opus/Sonnet 4.6 reject it) — clamp when not advertised.
			// Claude effort has no "minimal" (always-on models clamp "none" to it).
			body.output_config = {
				effort:
					level === "auto"
						? "high"
						: level === "minimal"
							? "low"
							: level === "xhigh" && !supportedLevels?.includes("xhigh")
								? "high"
								: level,
			}
			break
		}
		case "claude-budget": {
			if (none && canDisable) {
				body.thinking = { type: "disabled" }
				break
			}
			const budget = toBudget(eff, caps.thinkingRange)
			body.thinking =
				budget === -1
					? { type: "enabled", ...(display ? { display } : {}) }
					: { type: "enabled", budget_tokens: budget || 8192, ...(display ? { display } : {}) }
			break
		}
		case "gemini-level": {
			let level = none ? "minimal" : toGeminiThinkingLevel(eff, supportedLevels)
			// Models without a "minimal" tier (Gemini 4) reject it with 400 — clamp to the lowest supported level.
			const lowest = supportedLevels?.find((l) => l !== "none")
			if (supportedLevels?.length && lowest && !supportedLevels.includes(level)) level = lowest
			setGeminiThinking(body, { thinkingLevel: level, includeThoughts: level !== "minimal" })
			ensureGeminiOutputFloor(body, geminiLevelOutputFloor(level), caps)
			break
		}
		case "gemini-budget": {
			if (none && canDisable) {
				setGeminiThinking(body, { thinkingBudget: 0, includeThoughts: false })
				break
			}
			const budget = toBudget(eff, caps.thinkingRange)
			setGeminiThinking(body, { thinkingBudget: budget ?? -1, includeThoughts: true })
			ensureGeminiOutputFloor(body, geminiBudgetOutputFloor(budget ?? -1), caps)
			break
		}
		case "zai": {
			// Z.ai ignores thinking.disabled → must use enable_thinking:false to turn off.
			if (none && canDisable) {
				body.enable_thinking = false
				delete body.thinking
				break
			}
			body.thinking = { type: "enabled" }
			// reasoning_effort is only read by z.ai from GLM-5.2 onward - older GLM ignores it
			// (see thinkingEffortSupported in capabilities.js). Skip on unsupported models so we
			// don't send a field the API doesn't recognize.
			if (caps.thinkingEffortSupported) {
				const zaiLvl = toLevel(eff)
				// GLM-5.3 only accepts exactly low|high|max (anything else errors); GLM-5.2 accepts
				// a wider set but z.ai maps low/medium->high and xhigh->max server-side anyway, so
				// this 3-value mapping matches both.
				body.reasoning_effort =
					zaiLvl === "low" || zaiLvl === "minimal"
						? "low"
						: zaiLvl === "high" || zaiLvl === "medium"
							? "high"
							: "max"
			}
			break
		}
		case "qwen": {
			if (none && canDisable) {
				body.enable_thinking = false
				break
			}
			body.enable_thinking = true
			const budget = toBudget(eff, caps.thinkingRange)
			if (Number.isFinite(budget) && budget > 0) body.thinking_budget = budget
			break
		}
		case "deepseek": {
			if (none && canDisable) {
				body.thinking = { type: "disabled" }
				break
			}
			// Keep an explicit budget captured before translation/stripAll; strict
			// DeepSeek-compatible hosts validate it when thinking is enabled.
			body.thinking =
				budgetPassthrough && cfg.mode === "budget" && Number.isFinite(cfg.budget) && cfg.budget > 0
					? { type: "enabled", budget_tokens: cfg.budget }
					: { type: "enabled" }
			// DeepSeek: low/medium→high, xhigh/max→max. Some backends (mimo v2.5-pro/v2.6
			// on opencode-go, probed live) 400 on "max" - clamp to high when the declared
			// levels exclude it.
			const level = toLevel(eff)
			const want =
				level === "xhigh" || level === "max"
					? "max"
					: (level === "low" || level === "minimal") && supportedLevels?.includes("low")
						? "low"
						: "high"
			body.reasoning_effort =
				want === "max" && supportedLevels && !supportedLevels.includes("max") ? "high" : want
			break
		}
		case "kimi": {
			if (none && canDisable) {
				body.thinking = { type: "disabled" }
				break
			}
			const effort = toKimiReasoningEffort(eff)
			if (effort) body.reasoning_effort = effort
			break
		}
		case "minimax": {
			// M3 adaptive; M2.x cannot disable (handled via canDisable clamp).
			body.thinking = { type: none && canDisable ? "disabled" : "adaptive" }
			break
		}
		case "hunyuan": {
			if (none && canDisable) {
				body.thinking = { type: "disabled" }
				break
			}
			const budget = toBudget(eff, caps.thinkingRange)
			body.thinking =
				budget === -1 ? { type: "enabled" } : { type: "enabled", budget_tokens: budget || 8192 }
			break
		}
		case "step": {
			if (none && canDisable) break
			// Step-compatible upstreams define accepted effort levels; preserve explicit intent.
			if (eff.mode === "level") {
				body.reasoning_effort = eff.level
				break
			}
			const level = toLevel(eff)
			if (level) body.reasoning_effort = level === "xhigh" || level === "max" ? "high" : level
			break
		}
		case "nous": {
			// Nous's first-party client omits `reasoning` when disabled and sends a
			// nested object when enabled. The API does not advertise top-level
			// `reasoning_effort` for all models, so send nested `reasoning`.
			if (none && canDisable) break
			const level = eff.mode === "auto" ? "medium" : toLevel(eff)
			body.reasoning = {
				enabled: true,
				...(level ? { effort: level } : {}),
			}
			break
		}
		case "tokenrouter": {
			// TokenRouter's default reasoning_effort enum is low/medium/high/xhigh/max and rejects
			// "none"/"auto" on most models, while deepseek-v4.1-flash-* accepts none|low|high|max
			// and rejects medium/xhigh/minimal. Clamp non-none levels to supportedLevels.
			if (none) {
				if (/deepseek-v4\.1-flash/i.test(String(model || ""))) {
					body.reasoning_effort = "none"
				}
				break
			}
			if (eff.mode === "auto") break
			const level = normalizeTokenrouterLevel(toLevel(eff), supportedLevels)
			if (level) body.reasoning_effort = level
			break
		}
		case "kiro":
			// Kiro thinking handled via system-tag injection in openai-to-kiro.js; no body field here.
			break
		case "commandcode": {
			// Native CLI sends reasoning_effort inside params of the /alpha/generate envelope.
			if (!body.params || typeof body.params !== "object") body.params = {}
			if (none && canDisable) {
				delete body.params.reasoning_effort
				break
			}
			// The CLI accepts a fixed level set; "auto"/"minimal" are not members and
			// would be sent verbatim. Clamp them the way the CLI itself does, and drop
			// anything still outside the set rather than emit an invalid value.
			const rawLevel = toLevel(eff)
			const level = rawLevel === "auto" ? "high" : rawLevel === "minimal" ? "low" : rawLevel
			const validLevels = ["off", "low", "medium", "high", "xhigh", "max"]
			if (level && validLevels.includes(level)) {
				body.params.reasoning_effort = level
			}
			break
		}
		default:
			break
	}
}

// Public entry: normalize thinking for the resolved target format.
// Mutates and returns body. No-op when model has no reasoning capability.
// `intent` is a pre-captured config (from captureThinking on the original body);
// falls back to extracting from the current body when omitted.
export function applyThinking(targetFormat, model, body, provider = null, intent = undefined) {
	if (!body || typeof body !== "object") return body

	const { cleanModel, override } = parseSuffix(model)
	const cfg = override || intent || extractThinking(body)
	const caps = getCapabilitiesForModel(provider, cleanModel)

	// Model cannot reason → strip any stray thinking fields.
	if (!caps.reasoning) {
		stripAll(body)
		return body
	}
	if (!cfg) return body

	const fmt = resolveFormat(targetFormat, cleanModel, provider)
	// A provider that publishes its own effort set is the authority on what it will honour.
	// CodeBuddy declares `reasoning.supportedEfforts` per model, and the static table had
	// drifted from it on 11 of 16 models, so an effort outside that set would be sent and then
	// silently clamped upstream — the request would say "max" and run at "high". Reading the
	// declaration here makes the clamp happen on our side, where the level is visible.
	const supportedLevels = getThinkingLevels(provider, cleanModel)
	// Anthropic's `display` (summarized | omitted) decides whether thinking text
	// comes back at all; keep what the client asked for instead of resetting it.
	// An OpenAI-shaped client's ask arrives via the captured intent instead.
	const display =
		typeof body.thinking?.display === "string" ? body.thinking.display : intent?.display
	stripAll(body)
	applyFormat(
		fmt,
		body,
		cfg,
		caps,
		supportedLevels,
		display,
		cleanModel,
		targetFormat,
		isOpenAICompatibleNode(provider),
	)
	return body
}
