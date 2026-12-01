/**
 * Checks if a model is an OpenCode free model or an explicit free tier model.
 * Only returns true for genuine free models. The live catalogue is the source of
 * truth (cost.text 0/0), which is why `big-pickle` counts despite having no
 * "-free" suffix, while retired ids such as `union-alpha` no longer do.
 * Paid models (e.g. claude, gpt, deepseek-pro) return false.
 * @param {string|object} model - Model object or string ID
 * @param {string} [providerId] - Provider ID or alias
 * @param {boolean} [explicitIsFree] - Explicit isFree flag
 * @returns {boolean}
 */
export function isOpencodeFreeModel(model, _providerId = "", explicitIsFree = undefined) {
	if (explicitIsFree === true) return true
	if (explicitIsFree === false) return false

	const rawId = typeof model === "string" ? model : model?.id || model?.value || model?.name || ""
	const lower = String(rawId).toLowerCase()

	if (typeof model === "object" && model !== null && model.isFree === true) {
		return true
	}

	if (
		/(^|[-_/:])(free|contributor|preview-?free)([-_]|$)/i.test(lower) ||
		lower.includes("big-pickle")
	) {
		return true
	}

	return false
}

// Backward-compatible alias: only returns "free" or "" (no PAID, no UNKNOWN)
export function resolveModelTier(model, providerId = "", explicitIsFree = undefined) {
	return isOpencodeFreeModel(model, providerId, explicitIsFree) ? "free" : ""
}
