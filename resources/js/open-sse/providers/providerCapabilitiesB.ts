// Extracted from capabilities.ts — PROVIDER_CAPABILITIES chunk 2/2. Merged back in capabilities.ts; do not import directly.
export const PROVIDER_CAPABILITIES_B = {
	// Poolside Laguna — OpenAI-compatible, all reasoning-capable (32K max output).	// Ollama Cloud — the generic *deepseek-v4* pattern misses the vision badge
	// the library page publishes for this model (text+image in, 1M context).
	// ponytail: thinkingFormat stays "deepseek" to preserve today's body shape;
	// Ollama's native toggle is the top-level `think` field (bool or
	// low/medium/high/max), which no format in thinkingUnified.js emits yet —
	// openai-to-ollama.js drops it. Wire a "think" format when thinking on
	// Ollama Cloud is actually needed.
	ollama: {
		"deepseek-v4.1-flash:cloud": {
			vision: true,
			reasoning: true,
			thinkingFormat: "deepseek",
			contextWindow: 1000000,
			maxOutput: 384000,
		},
	},
	// MiniMax Code (mcode) credits lane — Anthropic messages on mavis; thinking
	// is adaptive effort via output_config (claude-adaptive). Limits from
	// magpie's minimax plugin static catalog (live probes pending). M2.7 pair
	// always thinks and takes no effort knob in MiniMax Code itself.
	"minimax-code": {
		"MiniMax-M3.1-Flash-Preview": {
			vision: true,
			reasoning: true,
			thinkingFormat: "claude-adaptive",
			thinkingCanDisable: false,
			contextWindow: 512000,
			maxOutput: 128000,
		},
		"MiniMax-M3": {
			vision: true,
			reasoning: true,
			thinkingFormat: "claude-adaptive",
			contextWindow: 512000,
			maxOutput: 128000,
		},
		"MiniMax-M2.7": {
			reasoning: true,
			thinkingFormat: "claude-adaptive",
			thinkingCanDisable: false,
			contextWindow: 200000,
			maxOutput: 128000,
		},
		"MiniMax-M2.7-highspeed": {
			reasoning: true,
			thinkingFormat: "claude-adaptive",
			thinkingCanDisable: false,
			contextWindow: 200000,
			maxOutput: 128000,
		},
	},
	// Nous Research Portal free-tier models (probed live against https://inference-api.nousresearch.com/v1/models).
	nous: {
		"meituan/longcat-2.0:free": {
			tools: true,
			reasoning: true,
			thinkingFormat: "nous",
			contextWindow: 1048756,
			maxOutput: 262144,
		},
		"meituan/longcat-2.5-preview:free": {
			tools: true,
			vision: true,
			reasoning: true,
			thinkingFormat: "nous",
			contextWindow: 1048576,
			maxOutput: 131072,
		},
		"stepfun/step-5-preview:free": {
			tools: true,
			vision: true,
			videoInput: true,
			reasoning: true,
			thinkingFormat: "nous",
			contextWindow: 1000000,
			maxOutput: 64000,
		},
		"upstage/solar-mini4:free": {
			tools: true,
			reasoning: true,
			thinkingFormat: "nous",
			contextWindow: 524288,
			maxOutput: 131072,
		},
		"stepfun/step-3.7-flash:free": {
			tools: true,
			vision: true,
			videoInput: true,
			reasoning: true,
			thinkingFormat: "nous",
			contextWindow: 262144,
			maxOutput: 256000,
		},
		"poolside/laguna-s-2.1:free": {
			tools: true,
			reasoning: true,
			thinkingFormat: "nous",
			contextWindow: 262144,
			maxOutput: 131072,
		},
		"poolside/laguna-xs-2.1:free": {
			tools: true,
			reasoning: true,
			thinkingFormat: "nous",
			contextWindow: 262144,
			maxOutput: 32768,
		},
		"stealth/missingno": {
			tools: true,
			reasoning: true,
			thinkingFormat: "nous",
			contextWindow: 262144,
			maxOutput: 131072,
		},
	},
}
