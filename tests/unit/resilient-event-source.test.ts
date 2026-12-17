import { describe, expect, it, vi } from "vitest"
import {
	createResilientEventSource,
	type EventSourceLike,
} from "../../apps/web/src/shared/utils/resilientEventSource.js"

function sleep(ms: number) {
	return new Promise((resolve) => setTimeout(resolve, ms))
}

class MockEventSource implements EventSourceLike {
	static instances: MockEventSource[] = []
	url: string
	onopen: ((ev?: unknown) => void) | null = null
	onmessage: ((ev: { data: string }) => void) | null = null
	onerror: ((ev?: unknown) => void) | null = null
	closed = false
	private listeners = new Map<string, Set<(ev?: unknown) => void>>()

	constructor(url: string) {
		this.url = url
		MockEventSource.instances.push(this)
	}

	addEventListener(type: string, listener: (ev?: unknown) => void) {
		if (!this.listeners.has(type)) this.listeners.set(type, new Set())
		this.listeners.get(type)!.add(listener)
	}

	removeEventListener(type: string, listener: (ev?: unknown) => void) {
		this.listeners.get(type)?.delete(listener)
	}

	emit(type: string, ev?: unknown) {
		for (const fn of this.listeners.get(type) ?? []) {
			fn(ev)
		}
	}

	close() {
		this.closed = true
	}
}

describe("createResilientEventSource", () => {
	it("reconnects after onerror and resets state onopen", async () => {
		MockEventSource.instances = []
		const onStateChange = vi.fn()
		const onMessage = vi.fn()

		const handle = createResilientEventSource(
			"/api/usage/stream",
			{ onMessage, onStateChange },
			{
				EventSourceCtor: MockEventSource,
				staleTimeoutMs: 0,
				initialRetryMs: 10,
				maxRetryMs: 50,
				windowObj: null,
				documentObj: null,
			},
		)

		expect(MockEventSource.instances).toHaveLength(1)
		const first = MockEventSource.instances[0]
		first.onopen?.()
		expect(onStateChange).toHaveBeenCalledWith(true)

		first.onerror?.(new Error("drop"))
		expect(first.closed).toBe(true)
		expect(onStateChange).toHaveBeenCalledWith(false)

		await sleep(300)
		expect(MockEventSource.instances.length).toBeGreaterThanOrEqual(2)
		const second = MockEventSource.instances[1]
		second.onopen?.()
		second.onmessage?.({ data: '{"ok":1}' })
		expect(onMessage).toHaveBeenCalledWith({ data: '{"ok":1}' })

		handle.close()
		expect(second.closed).toBe(true)
	})

	it("detects silent half-open stall and resets timer on heartbeat without calling onMessage", async () => {
		MockEventSource.instances = []
		const onMessage = vi.fn()

		const handle = createResilientEventSource(
			"/api/translator/console-logs/stream",
			{ onMessage },
			{
				EventSourceCtor: MockEventSource,
				staleTimeoutMs: 75,
				initialRetryMs: 10,
				windowObj: null,
				documentObj: null,
			},
		)

		const first = MockEventSource.instances[0]
		first.onopen?.()

		// Heartbeat keeps connection alive past staleTimeoutMs
		await sleep(45)
		first.emit("heartbeat")
		expect(onMessage).not.toHaveBeenCalled()
		expect(first.closed).toBe(false)

		// Now go silent past staleTimeoutMs -> watchdog closes and reconnects
		await sleep(110)
		expect(first.closed).toBe(true)
		expect(MockEventSource.instances.length).toBeGreaterThanOrEqual(2)

		handle.close()
	})

	it("reconnects immediately when window emits online", () => {
		MockEventSource.instances = []
		const winListeners = new Map<string, Set<() => void>>()
		const windowObj = {
			addEventListener(type: string, fn: () => void) {
				if (!winListeners.has(type)) winListeners.set(type, new Set())
				winListeners.get(type)!.add(fn)
			},
			removeEventListener(type: string, fn: () => void) {
				winListeners.get(type)?.delete(fn)
			},
		}

		const handle = createResilientEventSource(
			"/api/usage/stream",
			{ onMessage: vi.fn() },
			{
				EventSourceCtor: MockEventSource,
				staleTimeoutMs: 0,
				windowObj,
				documentObj: null,
			},
		)

		expect(MockEventSource.instances).toHaveLength(1)
		for (const fn of winListeners.get("online") ?? []) fn()
		expect(MockEventSource.instances).toHaveLength(2)

		handle.close()
		expect(winListeners.get("online")?.size ?? 0).toBe(0)
	})
})
