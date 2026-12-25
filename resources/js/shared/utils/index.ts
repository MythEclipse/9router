// Shared Utils - Export all

export * as api from "./api.ts"
export { cn } from "./cn.ts"
export { filterModelsByQuery, matchesSearch, parseSearchQuery } from "./modelSearchFilter.ts"
export {
	getProviderIconSrc,
	markProviderIconMissing,
	resolveProviderIconId,
} from "./providerIcon.ts"

/**
 * Generate unique ID (UUID v4)
 * @returns {string} UUID v4 string
 */
export function generateId(): string {
	if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
		return crypto.randomUUID()
	}
	const bytes = new Uint8Array(16)
	crypto.getRandomValues(bytes)
	bytes[6] = (bytes[6] & 0x0f) | 0x40
	bytes[8] = (bytes[8] & 0x3f) | 0x80
	const hex = Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("")
	return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`
}

/**
 * Extract error code from error message (401, 429, 503...)
 * @param {string} lastError - Error message
 * @returns {string|null} Error code or null
 */
export function getErrorCode(lastError) {
	if (!lastError) return null
	const match = lastError.match(/\b([45]\d{2})\b/)
	return match ? match[1] : "ERR"
}

/**
 * Get relative time string (e.g. "5 min ago")
 * @param {string} isoDate - ISO date string
 * @returns {string} Relative time
 */
export function getRelativeTime(isoDate) {
	if (!isoDate) return ""
	const diff = Date.now() - new Date(isoDate).getTime()
	const mins = Math.floor(diff / 60000)
	if (mins < 1) return "just now"
	if (mins < 60) return `${mins}m ago`
	const hours = Math.floor(mins / 60)
	if (hours < 24) return `${hours}h ago`
	const days = Math.floor(hours / 24)
	return `${days}d ago`
}
