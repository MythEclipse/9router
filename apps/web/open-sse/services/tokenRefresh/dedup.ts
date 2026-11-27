const REFRESH_RESULT_TTL_MS = 10_000
const refreshDedupCache = new Map()

function pruneExpiredRefreshEntries(now = Date.now()) {
	for (const [entryKey, entry] of refreshDedupCache) {
		if (!entry.promise && entry.expiresAt <= now) {
			refreshDedupCache.delete(entryKey)
		}
	}
}

export async function dedupRefresh(provider, oldToken, fn, log) {
	if (!oldToken) return fn()
	const key = `${provider}:${oldToken}`
	const now = Date.now()
	pruneExpiredRefreshEntries(now)
	const hit = refreshDedupCache.get(key)
	if (hit) {
		if (hit.promise) {
			log?.info?.("TOKEN_REFRESH", `Reusing in-flight refresh for ${provider}`)
			return hit.promise
		}
		if (hit.expiresAt > now) {
			log?.info?.("TOKEN_REFRESH", `Reusing recent refresh result for ${provider}`)
			return hit.result
		}
		refreshDedupCache.delete(key)
	}
	const promise = (async () => {
		try {
			const result = await fn()
			refreshDedupCache.set(key, { result, expiresAt: Date.now() + REFRESH_RESULT_TTL_MS })
			const cleanupTimer = setTimeout(() => {
				const cur = refreshDedupCache.get(key)
				if (cur && !cur.promise && cur.expiresAt <= Date.now()) {
					refreshDedupCache.delete(key)
				}
			}, REFRESH_RESULT_TTL_MS + 50)
			if (typeof cleanupTimer.unref === "function") cleanupTimer.unref()
			return result
		} catch (err) {
			refreshDedupCache.delete(key)
			throw err
		}
	})()
	refreshDedupCache.set(key, { promise })
	return promise
}
