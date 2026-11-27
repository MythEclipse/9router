import { OPENAI_BLOCK } from "../schema/index.ts"

// Client billing metadata must not become cached system instructions.
//
// Claude Code prefixes its system text with an x-anthropic-billing-header line that
// varies per turn (cc_workload, cc_is_subagent, client version). Joined into a system
// block carrying the 1h cache marker it becomes ordinary cached prompt text and splits
// the prompt cache in two; Anthropic ignores the line only when it stands alone as
// system[0], which cloaking supplies for OAuth. Strip it before joining.
export function stripAnthropicBillingHeader(text: unknown): string {
	if (typeof text !== "string") return ""
	return text.replace(/^x-anthropic-billing-header:[^\n]*(?:\r?\n)?/i, "")
}

// Collapse an OpenAI content-part array: a lone text part becomes a plain string,
// otherwise the array is returned as-is. Matches existing translator behavior.
// Cache-aware targets (opts.preserveCacheControl) retain a marked block as-is so
// its cache_control boundary survives the flattening.
export function collapseTextParts(parts, opts: { preserveCacheControl?: boolean } = {}) {
	return parts.length === 1 &&
		parts[0].type === OPENAI_BLOCK.TEXT &&
		!(opts.preserveCacheControl && parts[0].cache_control)
		? parts[0].text
		: parts
}
