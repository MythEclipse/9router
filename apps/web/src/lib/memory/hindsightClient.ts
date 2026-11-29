/**
 * Hindsight HTTP client for the memory stage.
 *
 * Deliberately a plain `fetch` wrapper rather than `@vectorize-io/hindsight-client`:
 * this runs on the chat request path, and a dependency that pulls its own
 * transport would add to the cold-start of every route that imports `handleChat`.
 *
 * Three properties this module owns, because no caller can see them:
 *
 * 1. **Every call has a deadline.** A memory lookup that hangs is a chat request
 *    that hangs, so the `AbortController` fires whether or not the caller passed a
 *    signal. On timeout the caller gets `null` and continues without memory.
 * 2. **A dead service stops being asked.** `HINDSIGHT_CIRCUIT` opens after a few
 *    consecutive failures and short-circuits to `null` for a cooldown window. Without
 *    it, every request pays the full timeout while the service is down — the
 *    failure mode that turns one broken dependency into a slow gateway.
 * 3. **Nothing here throws.** Fail-open is the contract: `recall` and `retain` answer
 *    with a value or `null`, never with an exception, because the caller is a chat
 *    request that must not fail because a side service did.
 *
 * The deadline and the breaker are separate concerns and must stay separate: a
 * deadline that is too tight manufactures failures that look like an outage, and a
 * health probe sharing the data-path breaker reports an outage that does not exist.
 * Both are handled below — see `DEFAULT_TIMEOUT_MS` and `skipBreaker`.
 */

/**
 * Consecutive failures before the breaker opens.
 *
 * Only failures that say something about the *service* count: a 5xx, a refused
 * connection, a timeout. A 4xx is this caller's request being wrong and is not
 * evidence the service is down, so it neither opens the breaker nor resets it.
 */
const BREAKER_THRESHOLD = 3
/** How long the breaker stays open before one probe is allowed through. */
const BREAKER_COOLDOWN_MS = 30_000
/**
 * Default per-call deadline, in milliseconds.
 *
 * Deliberately NOT sub-second. A recall against a real bank with a cross-encoder
 * reranker measures ~2.5 s at p50 and ~14 s under eight-way concurrency (measured
 * against `hermes-gemini`, 80 reranker candidates); a chat turn's first byte is not
 * the binding constraint, the backend's own latency is. An 800 ms deadline — the
 * previous value — timed out on *every* call against a perfectly healthy service,
 * opened the breaker after three, and made the dashboard report `Unreachable` for a
 * bank answering `/health` in 3 ms.
 *
 * Callers that genuinely need a tighter bound (the admin health probe) pass
 * `timeoutMs` explicitly.
 */
const DEFAULT_TIMEOUT_MS = 10_000

interface BreakerState {
	failures: number
	openUntil: number
	/** The instant the last failure was recorded, for the status route's age. */
	lastFailureAt: number
	/** The last reason the breaker counted, so an operator reads a cause not a count. */
	lastReason: string
}

/** Keyed by base URL: two configured Hindsight instances fail independently. */
const breakers = new Map<string, BreakerState>()

export interface HindsightRequestOptions {
	/** Per-call deadline in milliseconds. */
	timeoutMs?: number
	/** Caller's abort signal (client disconnected); aborts the upstream call too. */
	signal?: AbortSignal | null
	/** Label for the failure path, so a log line names the operation. */
	operation: string
	/**
	 * Do not consult or update the breaker.
	 *
	 * For probes that must answer "is the service reachable?" rather than "may the
	 * chat path spend latency on it?". The admin health check is the case this
	 * exists for: reading it through the data-path breaker made the dashboard
	 * report `Unreachable` whenever recall was slow, because a probe that never
	 * dials cannot observe reachability — it only replays a stale verdict.
	 *
	 * Such a probe also must not *count*: a health check is not user traffic, and
	 * three admin page loads against a genuinely dead service should not be what
	 * opens the breaker for the chat path.
	 */
	skipBreaker?: boolean
}

export interface HindsightEndpoint {
	baseUrl: string
	/** Bearer token, when the deployment requires one. Never logged. */
	apiKey?: string | null
}

/**
 * The state of the breaker for one endpoint — for the admin status route.
 *
 * `open` is the breaker's own verdict, not a reachability measurement. Callers
 * that render it must say so, because an open breaker is also what makes the
 * reachability probe return nothing unless it opts out via `skipBreaker`.
 */
export function hindsightBreakerState(baseUrl: string): {
	open: boolean
	failures: number
	retryInMs: number
	lastFailureAt: number | null
	lastReason: string | null
} {
	const state = breakers.get(baseUrl)
	if (!state)
		return { open: false, failures: 0, retryInMs: 0, lastFailureAt: null, lastReason: null }
	const retryInMs = Math.max(0, state.openUntil - Date.now())
	return {
		open: retryInMs > 0,
		failures: state.failures,
		retryInMs,
		lastFailureAt: state.lastFailureAt || null,
		lastReason: state.lastReason || null,
	}
}

function recordSuccess(baseUrl: string) {
	breakers.set(baseUrl, { failures: 0, openUntil: 0, lastFailureAt: 0, lastReason: "" })
}

function recordFailure(baseUrl: string, reason: string) {
	const previous = breakers.get(baseUrl) ?? {
		failures: 0,
		openUntil: 0,
		lastFailureAt: 0,
		lastReason: "",
	}
	const failures = previous.failures + 1
	breakers.set(baseUrl, {
		failures,
		openUntil: failures >= BREAKER_THRESHOLD ? Date.now() + BREAKER_COOLDOWN_MS : 0,
		lastFailureAt: Date.now(),
		lastReason: reason,
	})
}

/** Test seam: forget every breaker so one case cannot leak into the next. */
export function resetHindsightBreakers() {
	breakers.clear()
}

/**
 * POST one Hindsight endpoint.
 *
 * Answers the parsed JSON body on 2xx, `null` on any other outcome — non-2xx,
 * timeout, abort, network error, or an open breaker. Nothing is thrown: the
 * caller is a chat request that must continue without memory.
 */
export async function postHindsight<T = unknown>(
	endpoint: HindsightEndpoint,
	path: string,
	payload: unknown,
	options: HindsightRequestOptions,
): Promise<T | null> {
	const result = await requestHindsight<T>(endpoint, path, options, {
		method: "POST",
		body: JSON.stringify(payload),
	})
	return result.ok ? result.data : null
}

/** GET one Hindsight endpoint, same fail-open contract. */
export async function getHindsight<T = unknown>(
	endpoint: HindsightEndpoint,
	path: string,
	options: HindsightRequestOptions,
): Promise<T | null> {
	const result = await requestHindsight<T>(endpoint, path, options, { method: "GET" })
	return result.ok ? result.data : null
}

/**
 * PATCH one Hindsight endpoint, same fail-open contract.
 *
 * Used to rewrite a document's tags in place (`add_tags`/`remove_tags`) and its
 * consolidation scope, which is the only way to move an existing document onto a
 * new tag vocabulary without re-extracting its text.
 */
export async function patchHindsight<T = unknown>(
	endpoint: HindsightEndpoint,
	path: string,
	payload: unknown,
	options: HindsightRequestOptions,
): Promise<T | null> {
	const result = await requestHindsight<T>(endpoint, path, options, {
		method: "PATCH",
		body: JSON.stringify(payload),
	})
	return result.ok ? result.data : null
}

/** DELETE one Hindsight endpoint, same fail-open contract. */
export async function deleteHindsight(
	endpoint: HindsightEndpoint,
	path: string,
	options: HindsightRequestOptions,
): Promise<boolean> {
	const result = await requestHindsight<unknown>(endpoint, path, options, { method: "DELETE" })
	return result.ok
}

/**
 * The one request path every verb shares, so the deadline, the breaker and the
 * "never throw" contract cannot drift between GET, POST and DELETE.
 *
 * The result distinguishes "succeeded with no body" (a 204 delete, a 202 retain)
 * from "did not succeed" — both would otherwise collapse into `null`, and a purge
 * that reported every delete as a failure is worse than one that reports none.
 */
async function requestHindsight<T>(
	endpoint: HindsightEndpoint,
	path: string,
	options: HindsightRequestOptions,
	init: { method: string; body?: string },
): Promise<{ ok: boolean; data: T | null }> {
	const { baseUrl, apiKey } = endpoint
	if (!baseUrl) return { ok: false, data: null }
	const tracksBreaker = options.skipBreaker !== true
	if (tracksBreaker && hindsightBreakerState(baseUrl).open) return { ok: false, data: null }

	const timeoutMs =
		typeof options.timeoutMs === "number" && options.timeoutMs > 0
			? options.timeoutMs
			: DEFAULT_TIMEOUT_MS
	const controller = new AbortController()
	const timer = setTimeout(() => controller.abort(), timeoutMs)
	const onCallerAbort = () => controller.abort()
	if (options.signal) {
		if (options.signal.aborted) controller.abort()
		else options.signal.addEventListener("abort", onCallerAbort, { once: true })
	}

	try {
		const headers: Record<string, string> = {}
		if (init.body !== undefined) headers["Content-Type"] = "application/json"
		if (apiKey) headers.Authorization = `Bearer ${apiKey}`
		const response = await fetch(`${baseUrl.replace(/\/+$/, "")}${path}`, {
			method: init.method,
			headers,
			body: init.body,
			signal: controller.signal,
		})
		if (!response.ok) {
			// A 4xx is this caller's request being wrong — a bad tag filter, an
			// unknown bank, a rejected body. The service answered, so it is up:
			// counting it would open the breaker on a healthy dependency and then
			// refuse every *other* caller's request for 30 s because of one
			// malformed one. 5xx and 429 are the service saying "not now".
			if (response.status >= 500 || response.status === 429) {
				if (tracksBreaker) recordFailure(baseUrl, `HTTP ${response.status}`)
			}
			return { ok: false, data: null }
		}
		if (tracksBreaker) recordSuccess(baseUrl)
		// A retain answered with 202/204 has no body to parse.
		const text = await response.text()
		return { ok: true, data: text ? (JSON.parse(text) as T) : null }
	} catch (error) {
		// Abort has two causes and they must not be conflated: the deadline firing
		// is the service being too slow (a real failure), while the caller
		// disconnecting says nothing about the service at all. Counting a
		// client-side abort would let a browser tab closing three times open the
		// breaker for everyone.
		const callerGone = options.signal?.aborted === true
		if (tracksBreaker && !callerGone) {
			recordFailure(baseUrl, describeFetchFailure(error, timeoutMs))
		}
		return { ok: false, data: null }
	} finally {
		clearTimeout(timer)
		if (options.signal) options.signal.removeEventListener("abort", onCallerAbort)
	}
}

/**
 * One phrase for why a request failed, for the breaker's status row.
 *
 * A timeout and a refused connection both arrive as a thrown `AbortError` or
 * `TypeError`, and "3 failures" tells an operator nothing. Naming the class is what
 * turns the dashboard badge into a diagnosis: `timeout after 800ms` and
 * `connect ECONNREFUSED` have completely different fixes.
 */
function describeFetchFailure(error: unknown, timeoutMs: number): string {
	const name = (error as { name?: string } | null)?.name
	if (name === "AbortError" || name === "TimeoutError") return `timeout after ${timeoutMs}ms`
	const cause = (error as { cause?: { code?: string } } | null)?.cause?.code
	if (cause) return cause
	const message = (error as { message?: string } | null)?.message
	return message ? message.slice(0, 120) : "request failed"
}
