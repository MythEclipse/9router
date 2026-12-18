import { getSessionContext } from "@9router/auth/dashboardPermissions"
import { isReportingPeriod } from "9router-api/domain/reporting-period"
import { NextResponse } from "next/server"
import { getActiveRequests, getUsageStats, statsEmitter } from "@/lib/usageDb"

export const dynamic = "force-dynamic"

const USAGE_STATS_COALESCE_TTL_MS = 500
const USAGE_STREAM_MIN_FULL_INTERVAL_MS = 1000

interface CoalesceState {
	fn: unknown
	inflight: Map<string, Promise<Record<string, unknown>>>
	cache: Map<string, { value: Record<string, unknown>; expiresAt: number }>
}

function getUsageCoalesceState(): CoalesceState {
	const g = globalThis as { _usageStreamCoalesce?: CoalesceState }
	if (!g._usageStreamCoalesce || g._usageStreamCoalesce.fn !== getUsageStats) {
		g._usageStreamCoalesce = {
			fn: getUsageStats,
			inflight: new Map(),
			cache: new Map(),
		}
	}
	return g._usageStreamCoalesce
}

async function getUsageStatsCoalesced(
	period: string,
	apiKeyFilter: string | null,
	allowedModels: string,
): Promise<Record<string, unknown>> {
	const cs = getUsageCoalesceState()
	const key = `${period}\u0000${apiKeyFilter ?? ""}\u0000${allowedModels}`
	const now = Date.now()
	const cached = cs.cache.get(key)
	if (cached && cached.expiresAt > now) {
		return cached.value
	}
	const existing = cs.inflight.get(key)
	if (existing) {
		return existing
	}
	const promise = (
		getUsageStats(period, apiKeyFilter, allowedModels) as Promise<Record<string, unknown>>
	)
		.then((stats) => {
			cs.cache.set(key, { value: stats, expiresAt: Date.now() + USAGE_STATS_COALESCE_TTL_MS })
			return stats
		})
		.finally(() => {
			if (cs.inflight.get(key) === promise) {
				cs.inflight.delete(key)
			}
		})
	cs.inflight.set(key, promise)
	return promise
}

/**
 * GET /api/usage/stream?period= - server-sent usage, the second source the Usage page merges in.
 *
 * `?period=` is refused by the same rule the other usage panels use. This route was the one that
 * skipped it, and an unrefused period here did not fail loudly: `periodCutoff` in the db layer maps
 * an unknown period to `null`, which means unbounded — so `?period=abc` streamed the entire history
 * under a label the caller chose. `usage/leaderboard` fixed exactly this and left a comment about a
 * week of data labelled with what the caller asked for; the SSE route was not covered by it.
 */
export async function GET(request) {
	const encoder = new TextEncoder()
	const { searchParams } = new URL(request.url)
	const requested = searchParams.get("period") ?? "today"
	if (!isReportingPeriod(requested)) {
		return NextResponse.json({ error: `Unknown period: ${requested}` }, { status: 400 })
	}
	const period = requested

	const ctx = await getSessionContext()
	// Narrowed locally: the session payload fields are typed `unknown`, but the
	// filter is a key string or null and the model scope is always a string.
	const apiKeyFilter = typeof ctx.apiKeyFilter === "string" ? ctx.apiKeyFilter : null
	const allowedModels = typeof ctx.allowedModels === "string" ? ctx.allowedModels : "*"

	const state: {
		closed: boolean
		keepalive: ReturnType<typeof setInterval> | null
		send: (() => Promise<void>) | null
		sendPending: (() => Promise<void>) | null
		cachedStats: Record<string, unknown> | null
		sendingFull: boolean
		dirtyFull: boolean
		lastFullAt: number
		deferredTimer: ReturnType<typeof setTimeout> | null
	} = {
		closed: false,
		keepalive: null,
		send: null,
		sendPending: null,
		cachedStats: null,
		sendingFull: false,
		dirtyFull: false,
		lastFullAt: 0,
		deferredTimer: null,
	}

	const cleanup = () => {
		if (state.closed) return
		state.closed = true
		if (state.send) statsEmitter.off("update", state.send)
		if (state.sendPending) statsEmitter.off("pending", state.sendPending)
		if (state.keepalive) {
			clearInterval(state.keepalive)
			state.keepalive = null
		}
		if (state.deferredTimer) {
			clearTimeout(state.deferredTimer)
			state.deferredTimer = null
		}
	}

	request.signal?.addEventListener?.("abort", cleanup, { once: true })

	const stream = new ReadableStream({
		async start(controller) {
			try {
				controller.enqueue(encoder.encode("retry: 3000\n\n"))
			} catch {
				cleanup()
				return
			}

			state.send = async () => {
				if (state.closed) return
				if (state.sendingFull) {
					state.dirtyFull = true
					return
				}
				const elapsed = Date.now() - state.lastFullAt
				if (state.lastFullAt > 0 && elapsed < USAGE_STREAM_MIN_FULL_INTERVAL_MS) {
					if (!state.deferredTimer) {
						state.deferredTimer = setTimeout(() => {
							state.deferredTimer = null
							void state.send?.()
						}, USAGE_STREAM_MIN_FULL_INTERVAL_MS - elapsed)
						if (typeof state.deferredTimer.unref === "function") state.deferredTimer.unref()
					}
					return
				}

				state.sendingFull = true
				try {
					if (state.cachedStats) {
						const { activeRequests, recentRequests, errorProvider } = await getActiveRequests(
							apiKeyFilter,
							allowedModels,
						)
						const quickStats = {
							...state.cachedStats,
							activeRequests,
							recentRequests,
							errorProvider,
							_type: "pending",
						}
						controller.enqueue(encoder.encode(`data: ${JSON.stringify(quickStats)}\n\n`))
					}
					// allowedModels is not optional here: this stream is the second source the
					// Usage page merges in, and omitting it silently widens the scope to every
					// model, which is what let unrelated providers show up under an API-key login.
					const stats = await getUsageStatsCoalesced(period, apiKeyFilter, allowedModels)
					if (state.closed) return
					state.cachedStats = stats
					state.lastFullAt = Date.now()
					controller.enqueue(encoder.encode(`data: ${JSON.stringify({ ...stats, _type: "full" })}\n\n`))
				} catch {
					cleanup()
				} finally {
					state.sendingFull = false
					if (state.dirtyFull && !state.closed) {
						state.dirtyFull = false
						void state.send?.()
					}
				}
			}

			state.sendPending = async () => {
				if (state.closed || !state.cachedStats) return
				try {
					const { activeRequests, recentRequests, errorProvider } = await getActiveRequests(
						apiKeyFilter,
						allowedModels,
					)
					const stats = {
						...state.cachedStats,
						activeRequests,
						recentRequests,
						errorProvider,
						_type: "pending",
					}
					controller.enqueue(encoder.encode(`data: ${JSON.stringify(stats)}\n\n`))
				} catch {
					cleanup()
				}
			}

			await state.send()
			if (state.closed) return

			statsEmitter.on("update", state.send)
			statsEmitter.on("pending", state.sendPending)

			state.keepalive = setInterval(() => {
				if (state.closed) {
					clearInterval(state.keepalive)
					return
				}
				try {
					controller.enqueue(encoder.encode("event: heartbeat\ndata: {}\n\n"))
				} catch {
					cleanup()
				}
			}, 15000)
		},

		cancel() {
			cleanup()
		},
	})

	return new Response(stream, {
		headers: {
			"Content-Type": "text/event-stream",
			"Cache-Control": "no-cache, no-transform",
			Connection: "keep-alive",
			"X-Accel-Buffering": "no",
		},
	})
}
