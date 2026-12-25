import { verifySessionOrRedirect } from "@/lib/authRedirect"

export interface EventSourceLike {
	onopen: ((ev?: unknown) => void) | null
	onmessage: ((ev: { data: string }) => void) | null
	onerror: ((ev?: unknown) => void) | null
	addEventListener(type: string, listener: (ev?: unknown) => void): void
	removeEventListener?(type: string, listener: (ev?: unknown) => void): void
	close(): void
	readyState?: number
}

export interface ResilientEventSourceHandlers {
	onOpen?: () => void
	onMessage: (event: { data: string }) => void
	onError?: (error?: unknown) => void
	onStateChange?: (connected: boolean) => void
}

export interface ResilientEventSourceOptions {
	staleTimeoutMs?: number
	initialRetryMs?: number
	maxRetryMs?: number
	EventSourceCtor?: new (url: string) => EventSourceLike
	windowObj?: {
		addEventListener(type: string, listener: () => void): void
		removeEventListener(type: string, listener: () => void): void
	} | null
	documentObj?: {
		visibilityState?: string
		addEventListener(type: string, listener: () => void): void
		removeEventListener(type: string, listener: () => void): void
	} | null
}

export interface ResilientEventSourceHandle {
	close: () => void
	reconnectNow: () => void
}

/**
 * Wraps browser `EventSource` with:
 * - A stale-connection watchdog (closes & reconnects if no message or `heartbeat` arrives within `staleTimeoutMs`)
 * - Exponential backoff with jitter on `onerror`
 * - Instant reconnect on `window` `"online"` and `document` `"visibilitychange"` when visible
 */
export function createResilientEventSource(
	url: string,
	handlers: ResilientEventSourceHandlers,
	options: ResilientEventSourceOptions = {},
): ResilientEventSourceHandle {
	const staleTimeoutMs = options.staleTimeoutMs ?? 35_000
	const initialRetryMs = options.initialRetryMs ?? 1_000
	const maxRetryMs = options.maxRetryMs ?? 15_000
	const EventSourceCtor =
		options.EventSourceCtor ??
		(typeof EventSource !== "undefined"
			? (EventSource as unknown as new (
					url: string,
				) => EventSourceLike)
			: null)
	const win =
		options.windowObj !== undefined
			? options.windowObj
			: typeof window !== "undefined"
				? window
				: null
	const doc =
		options.documentObj !== undefined
			? options.documentObj
			: typeof document !== "undefined"
				? document
				: null

	let disposed = false
	let connected = false
	let authCheckInFlight = false
	let currentRetryMs = initialRetryMs
	let lastActivityAt = Date.now()
	let es: EventSourceLike | null = null
	let reconnectTimer: ReturnType<typeof setTimeout> | null = null
	let watchdogTimer: ReturnType<typeof setInterval> | null = null

	const clearReconnectTimer = () => {
		if (reconnectTimer) {
			clearTimeout(reconnectTimer)
			reconnectTimer = null
		}
	}

	const setConnected = (next: boolean) => {
		if (connected !== next) {
			connected = next
			handlers.onStateChange?.(next)
		}
	}

	const closeCurrentEs = () => {
		if (!es) return
		try {
			es.onopen = null
			es.onmessage = null
			es.onerror = null
			es.close()
		} catch {
			/* ignore */
		}
		es = null
	}

	const scheduleReconnect = (immediate = false) => {
		if (disposed || reconnectTimer) return
		const delay = immediate
			? 0
			: Math.min(maxRetryMs, currentRetryMs) + Math.floor(Math.random() * 250)
		if (!immediate) {
			currentRetryMs = Math.min(maxRetryMs, currentRetryMs * 2)
		}
		reconnectTimer = setTimeout(() => {
			reconnectTimer = null
			if (!disposed) connect()
		}, delay)
	}

	const onHeartbeat = () => {
		lastActivityAt = Date.now()
		currentRetryMs = initialRetryMs
	}

	const connect = () => {
		if (disposed || !EventSourceCtor) return
		clearReconnectTimer()
		closeCurrentEs()

		lastActivityAt = Date.now()
		const instance = new EventSourceCtor(url)
		es = instance

		instance.onopen = () => {
			if (disposed || es !== instance) return
			lastActivityAt = Date.now()
			currentRetryMs = initialRetryMs
			setConnected(true)
			handlers.onOpen?.()
		}

		instance.onmessage = (event) => {
			if (disposed || es !== instance) return
			lastActivityAt = Date.now()
			currentRetryMs = initialRetryMs
			handlers.onMessage(event)
		}

		instance.addEventListener("heartbeat", onHeartbeat)

		instance.onerror = (err) => {
			if (disposed || es !== instance) return
			setConnected(false)
			closeCurrentEs()
			handlers.onError?.(err)
			if (!options.EventSourceCtor && typeof window !== "undefined" && !authCheckInFlight) {
				authCheckInFlight = true
				void verifySessionOrRedirect()
					.then((allowed) => {
						if (!allowed) {
							disposed = true
							clearReconnectTimer()
							closeCurrentEs()
						}
					})
					.finally(() => {
						authCheckInFlight = false
					})
			}
			scheduleReconnect(false)
		}
	}

	const reconnectNow = () => {
		if (disposed) return
		currentRetryMs = initialRetryMs
		clearReconnectTimer()
		connect()
	}

	const onOnline = () => {
		if (!disposed) reconnectNow()
	}

	const onVisibilityChange = () => {
		if (disposed) return
		if (doc?.visibilityState === "visible") {
			const isStale = Date.now() - lastActivityAt > staleTimeoutMs
			if (!connected || isStale) {
				reconnectNow()
			}
		}
	}

	win?.addEventListener("online", onOnline)
	doc?.addEventListener("visibilitychange", onVisibilityChange)

	if (staleTimeoutMs > 0) {
		const checkMs = Math.max(25, Math.min(5_000, Math.floor(staleTimeoutMs / 3) || 25))
		watchdogTimer = setInterval(() => {
			if (disposed || !es) return
			if (Date.now() - lastActivityAt > staleTimeoutMs) {
				setConnected(false)
				closeCurrentEs()
				scheduleReconnect(true)
			}
		}, checkMs)
		if (typeof watchdogTimer === "object" && typeof watchdogTimer.unref === "function") {
			watchdogTimer.unref()
		}
	}

	connect()

	return {
		close: () => {
			if (disposed) return
			disposed = true
			clearReconnectTimer()
			if (watchdogTimer) {
				clearInterval(watchdogTimer)
				watchdogTimer = null
			}
			win?.removeEventListener("online", onOnline)
			doc?.removeEventListener("visibilitychange", onVisibilityChange)
			closeCurrentEs()
		},
		reconnectNow,
	}
}
