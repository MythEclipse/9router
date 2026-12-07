// The free-tier gate answers `stream: false` with the SAME error it uses for spent quota.
//
// Measured on the running lane, 3/3 rounds each way, with the executor's own payload and
// every other variable held fixed:
//
//   stream=false, Accept=*/*                 -> 429 FreeUsageLimitError
//   stream=false, Accept=text/event-stream   -> 429 FreeUsageLimitError
//   stream=true,  Accept=*/*                 -> 200
//   stream=true,  Accept=text/event-stream   -> 200
//
// Two things follow, and both are the reason this test exists:
//
//   1. `Accept` is not the signal — the body field is. A client that asks for a
//      non-streamed response and gets a 429 will read it as "quota spent" and back off,
//      when the fix is to stream and aggregate.
//   2. The error is indistinguishable from real quota exhaustion. Any diagnosis that
//      treats `FreeUsageLimitError` as proof about quota, session or exit address is
//      unfounded unless the payload is known to have been stream:true.
//
// So the invariant worth pinning is on transformRequest, not on the wire: it must force
// `stream: true` no matter what the caller asked for.
import { describe, expect, it } from "vitest"
import { OpenCodeExecutor } from "../../apps/web/open-sse/executors/opencode.ts"

function body(overrides: Record<string, unknown> = {}) {
	return {
		model: "big-pickle",
		messages: [{ role: "user", content: "hi" }],
		...overrides,
	}
}

describe("opencode transformRequest forces stream", () => {
	const executor = new OpenCodeExecutor("opencode")

	it("turns a non-streaming request into a streaming one", () => {
		const out = executor.transformRequest("big-pickle", body({ stream: false }), false, {})
		expect(out.stream).toBe(true)
	})

	it("keeps a streaming request streaming", () => {
		const out = executor.transformRequest("big-pickle", body({ stream: true }), true, {})
		expect(out.stream).toBe(true)
	})

	it("adds stream when the caller omitted it", () => {
		const out = executor.transformRequest("big-pickle", body(), false, {})
		expect(out.stream).toBe(true)
	})

	// The caller's `_stream` argument is the handler's flag for aggregating afterwards. It
	// must not decide the upstream field: the gate rejects stream:false regardless of what
	// the client wants, and the handler aggregates for non-streaming clients anyway.
	it("ignores the caller's stream flag", () => {
		expect(executor.transformRequest("big-pickle", body({ stream: false }), false, {}).stream).toBe(
			true,
		)
		expect(executor.transformRequest("big-pickle", body({ stream: false }), true, {}).stream).toBe(
			true,
		)
	})

	// The lane also 400s on an adaptive reasoning_effort; that is a different rejection with
	// a different fix, so it is pinned here rather than left to the wire.
	it("drops reasoning_effort auto", () => {
		const out = executor.transformRequest("big-pickle", body({ reasoning_effort: "auto" }), true, {})
		expect(out.reasoning_effort).toBeUndefined()
	})

	it("keeps an explicit reasoning_effort", () => {
		const out = executor.transformRequest("big-pickle", body({ reasoning_effort: "high" }), true, {})
		expect(out.reasoning_effort).toBe("high")
	})
})
