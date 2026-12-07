import { randomBytes, randomUUID } from "node:crypto"
import { codebuddyHexId } from "./codebuddyIdentity.ts"

/**
 * Header family both CodeBuddy lanes send, in one place.
 *
 * The gateway runs a channel check per request and answers anything that does
 * not look like the vendor's own client with 400 / 11128 "request illegal"
 * ("failed channel verification"). Beyond the conversation ids that check
 * reads, a real client also stamps a trace family and a user id, and a request
 * missing those is not the request a client makes - the ids, the trace and the
 * Stainless SDK block are all part of one fingerprint, so they are built
 * together here rather than scattered across two executors.
 *
 * Verified against a live capture of CN CLI 2.190.0 (2026-12-07): 42 headers,
 * including the W3C traceparent + B3 pair and `x-user-id`. The intl desktop
 * client emits the same set.
 */

/** 16 random bytes as 32 lowercase hex - the client's trace/span id shape. */
function hexId(): string {
	return codebuddyHexId(randomBytes(16))
}

/** 8 random bytes as 16 hex - the client's parent-span id shape. */
function hexSpan(): string {
	return codebuddyHexId(randomBytes(8))
}

function hasHeader(headers: Record<string, unknown>, name: string): boolean {
	return Object.keys(headers).some((key) => key.toLowerCase() === name.toLowerCase())
}

/**
 * `x-user-id` value the client sends. The real client sends the account's uid;
 * with an API key and no OAuth account it sends the key's anonymous form. Both
 * are accepted by the gateway, and the field is not optional - a chat request
 * without it is not a shape the client produces.
 */
export function codebuddyUserId(credentials: {
	providerSpecificData?: { userId?: string; uid?: string }
	apiKey?: string
	accessToken?: string
}): string {
	const explicit =
		credentials?.providerSpecificData?.userId || credentials?.providerSpecificData?.uid
	if (explicit) return String(explicit)
	if (credentials?.apiKey) return `anonymous_${credentials.apiKey}`
	// No uid available: the client sends an empty string rather than omitting it.
	return ""
}

/**
 * Fill the conversation/request id family. Values already present (a caller, or
 * the intl executor which owns the same ids with its own casing rules) are left
 * alone: writing a second key that differs only in case leaves the gateway
 * reading one and the caller seeing the other.
 *
 * Mapping the client uses:
 *   X-Conversation-ID          per-conversation id, stable across the turn
 *   X-Conversation-Request-ID  per-turn id (also X-Root-Request-ID)
 *   X-Conversation-Message-ID  per-message id (also X-Request-ID)
 */
export function fillCodebuddyConversationHeaders(headers: Record<string, unknown>): void {
	const conversationId = randomUUID()
	const requestId = hexId()
	const messageId = hexId()
	if (!hasHeader(headers, "X-Request-ID")) headers["X-Request-ID"] = messageId
	if (!hasHeader(headers, "X-Conversation-ID")) headers["X-Conversation-ID"] = conversationId
	if (!hasHeader(headers, "X-Conversation-Request-ID")) {
		headers["X-Conversation-Request-ID"] = requestId
	}
	if (!hasHeader(headers, "X-Conversation-Message-ID")) {
		headers["X-Conversation-Message-ID"] = messageId
	}
	if (!hasHeader(headers, "X-Root-Request-ID")) headers["X-Root-Request-ID"] = requestId
}

/**
 * Stamp the trace family the client derives from one root trace: the W3C
 * `traceparent`, its B3 twin (both the combined header and the X-B3-* pair),
 * `baggage`, and the flat `X-Trace-ID`. The client sends all of them on every
 * chat call; a request with the conversation ids but no trace is a shape no
 * client emits.
 *
 * `baggage` carries the session and turn ids, which is where the client's own
 * telemetry links the three together.
 */
export function applyCodebuddyTraceHeaders(headers: Record<string, unknown>): void {
	const trace = hexId()
	const span = hexSpan()
	const parent = hexSpan()

	headers["traceparent"] = `00-${trace}-${span}-01`
	// Combined B3 header: trace-span-sampled-parent.
	headers["b3"] = `${trace}-${span}-1-${parent}`
	headers["X-B3-TraceId"] = trace
	headers["X-B3-SpanId"] = span
	headers["X-B3-ParentSpanId"] = parent
	headers["X-B3-Sampled"] = "1"
	headers["X-Trace-ID"] = trace

	const conversationId = headers["X-Conversation-ID"]
	const requestId = headers["X-Conversation-Request-ID"]
	const parts: string[] = []
	if (conversationId) parts.push(`codebuddy.session_id=${conversationId}`)
	if (requestId) parts.push(`codebuddy.conversation_request_id=${requestId}`)
	if (parts.length) headers.baggage = parts.join(",")
}

/**
 * The full header family a CodeBuddy chat request carries, minus auth. Both
 * lanes start from their registry `transport.headers` (which hold the identity
 * tokens that differ between them) and land here for the shared rest.
 */
export function applyCodebuddyChatHeaders(
	headers: Record<string, unknown>,
	credentials: Parameters<typeof codebuddyUserId>[0],
): void {
	fillCodebuddyConversationHeaders(headers)
	applyCodebuddyTraceHeaders(headers)
	if (!hasHeader(headers, "X-User-Id")) {
		const userId = codebuddyUserId(credentials)
		// An empty uid is what the client sends when it has none; the header is
		// always present so its absence never becomes the signal.
		headers["X-User-Id"] = userId
	}
}
