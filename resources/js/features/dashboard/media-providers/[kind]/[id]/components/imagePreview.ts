/**
 * Turning provider image payloads into something an `<img src>` accepts.
 *
 * Only strictly validated `https:`/`http:` URLs and raster base64 `data:image/*`
 * URLs are returned. Everything else (including `image/svg+xml`, `javascript:`,
 * `data:text/html`, or malformed strings) returns "".
 */

const RASTER_DATA_URL_RE = /^data:image\/(png|jpeg|jpg|webp|gif|avif);base64,([A-Za-z0-9+/]+={0,2})$/i
const BASE64_RE = /^[A-Za-z0-9+/]+={0,2}$/

export function toImagePreviewSrc(value: unknown): string {
	const trimmed = typeof value === "string" ? value.trim() : ""
	if (!trimmed) return ""

	const dataMatch = RASTER_DATA_URL_RE.exec(trimmed)
	if (dataMatch) {
		return `data:image/${dataMatch[1].toLowerCase()};base64,${dataMatch[2]}`
	}

	if (/^https?:\/\//i.test(trimmed)) {
		try {
			const parsed = new URL(trimmed)
			if (parsed.protocol === "https:" || parsed.protocol === "http:") {
				return parsed.href
			}
		} catch {
			return ""
		}
		return ""
	}

	const compact = trimmed.replace(/\s+/g, "")
	if (compact.length >= 16 && BASE64_RE.test(compact)) {
		return `data:image/png;base64,${compact}`
	}

	return ""
}

export function base64PngDataUrl(b64: unknown): string {
	const trimmed = typeof b64 === "string" ? b64.trim().replace(/\s+/g, "") : ""
	if (!trimmed || !BASE64_RE.test(trimmed)) return ""
	return `data:image/png;base64,${trimmed}`
}
