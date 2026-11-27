/**
 * Wait for an OAuth loopback callback with bounded timeout, clearing both the
 * polling interval and timeout on settle and always closing the local server.
 */
export async function waitForOAuthCallback<T>(
	getCallbackParams: () => T | null | undefined,
	close: (() => void) | undefined,
	timeoutMs = 300000,
): Promise<T> {
	try {
		return await new Promise<T>((resolve, reject) => {
			let settled = false
			const finish = (fn: () => void) => {
				if (settled) return
				settled = true
				clearInterval(checkInterval)
				clearTimeout(timeout)
				fn()
			}

			const timeout = setTimeout(() => {
				finish(() => reject(new Error("Authentication timeout (5 minutes)")))
			}, timeoutMs)

			const checkInterval = setInterval(() => {
				const params = getCallbackParams()
				if (params) {
					finish(() => resolve(params))
				}
			}, 100)
		})
	} finally {
		close?.()
	}
}
