import { describe, expect, it, vi } from "vitest"
import { createDisconnectAwareStream } from "../../apps/web/open-sse/utils/streamHandler.js"

describe("createDisconnectAwareStream", () => {
	it("cancels upstream reader and aborts writer when disconnected before pull", async () => {
		const onCancel = vi.fn()
		const source = new ReadableStream<Uint8Array>({
			start(controller) {
				controller.enqueue(new TextEncoder().encode("data: hi\n\n"))
			},
			cancel: onCancel,
		})

		const connected = false
		const streamController = {
			provider: "test",
			model: "test-model",
			isConnected: () => connected,
			handleComplete: vi.fn(),
			handleDisconnect: vi.fn(),
			handleError: vi.fn(),
		}

		const wrapped = createDisconnectAwareStream(source, streamController)
		const reader = wrapped.getReader()
		const first = await reader.read()

		expect(first.done).toBe(true)
		expect(onCancel).toHaveBeenCalledTimes(1)
	})
})
