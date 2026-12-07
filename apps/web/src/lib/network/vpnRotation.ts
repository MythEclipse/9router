/**
 * Rotate a proxy pool's *upstream exit* instead of excluding the pool.
 *
 * A pool that fronts a VPN (or any gateway that can re-dial) has a second axis the
 * existing rotation cannot see. `excludePoolIds` and `markProxyUnhealthy` both assume the
 * pool is the thing that is spent: exclude it, and the next pool gets a clean IP. That is
 * right for a list of independent proxies and wrong for one VPN with many servers — with a
 * single pool the exclusion leaves nothing to fall back to, so the request dies while a
 * fresh exit was one re-dial away.
 *
 * So a pool may declare `vpnRotateUrl`. On a rate limit the exit behind it is re-dialled
 * and the SAME pool is retried. The pool is not excluded, because the pool did not fail;
 * the address it was leaving from did.
 *
 * Three guards, because rotation is a slow, disruptive, shared operation:
 *   • in-flight dedupe — concurrent 429s must not stack rotations on one another.
 *   • cooldown — a rotation that just happened is not repeated for the next N seconds;
 *     otherwise a burst of parallel requests each waits for a fresh tunnel and the last
 *     one to arrive invalidates the exit the earlier ones already validated.
 *   • fail-open — an unreachable rotator returns `false` and the caller falls back to the
 *     old behaviour (exclude the pool). A broken rotator must not turn a rate limit into a
 *     hang, and must not silently pretend the exit changed when it did not.
 */

const ROTATE_KEY = "__9r_vpn_rotation__"

/** How long a rotation is considered fresh enough not to repeat. */
export const VPN_ROTATE_COOLDOWN_MS = 20_000
const ROTATE_TIMEOUT_MS = 30_000

function store(): Map<string, { at: number; inflight: Promise<boolean> | null }> {
	const g = globalThis as Record<string, any>
	if (!g[ROTATE_KEY]) g[ROTATE_KEY] = new Map()
	return g[ROTATE_KEY]
}

/** Does this pool ask for exit rotation rather than pool exclusion? */
export function isRotatablePool(pool: any): boolean {
	return Boolean(pool && typeof pool.vpnRotateUrl === "string" && pool.vpnRotateUrl.trim())
}

/**
 * Re-dial the exit behind `pool`.
 *
 * Resolves true only when the rotator reported success — the caller uses that to decide
 * whether retrying the same pool is worthwhile, so a "maybe" has to read as false.
 */
export async function rotateVpnExit(pool: any, reason = "rate_limit"): Promise<boolean> {
	if (!isRotatablePool(pool)) return false
	const poolId = String(pool.id || pool.name || "pool")
	const entry = store().get(poolId) || { at: 0, inflight: null }

	// Someone is already rotating this pool: wait for that result rather than dialing a
	// second tunnel. The waiters all want the same thing — a new exit — and the one in
	// flight delivers it.
	if (entry.inflight) return entry.inflight

	const now = Date.now()
	if (now - entry.at < VPN_ROTATE_COOLDOWN_MS) {
		// Fresh enough. Report success so the caller retries on the exit that was just
		// dialled, instead of excluding the pool over a limit the new exit may not share.
		return true
	}

	const run = (async () => {
		try {
			const res = await fetch(String(pool.vpnRotateUrl).trim(), {
				method: "POST",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({ reason }),
				signal: AbortSignal.timeout(ROTATE_TIMEOUT_MS),
			})
			if (!res.ok) return false
			const body = await res.json().catch(() => null)
			return body?.ok === true
		} catch {
			// Unreachable rotator: fail open, the caller excludes the pool as before.
			return false
		}
	})()

	store().set(poolId, { at: entry.at, inflight: run })
	const ok = await run
	store().set(poolId, { at: ok ? Date.now() : entry.at, inflight: null })
	return ok
}

/** Test hook: forget rotation history. */
export function resetVpnRotation(poolId?: string): void {
	const s = store()
	if (poolId) s.delete(poolId)
	else s.clear()
}
