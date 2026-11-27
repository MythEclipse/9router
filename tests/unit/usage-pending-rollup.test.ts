import { describe, expect, it, vi } from "vitest"
import { foldPendingRollupRows } from "../../packages/db/src/repos/usageRecent.js"

describe("usageRecent foldPendingRollupRows", () => {
	it("only deletes pending rows up to the last folded id", () => {
		const run = vi.fn()
		const adapter = {
			all: vi.fn().mockReturnValue([
				{
					id: 41,
					dateKey: "2026-11-27",
					entry: JSON.stringify({
						timestamp: "2026-11-27T10:00:00.000Z",
						provider: "openai",
						model: "gpt-5",
						tokens: { prompt_tokens: 10, completion_tokens: 5 },
						status: "ok",
					}),
				},
				{
					id: 42,
					dateKey: "2026-11-27",
					entry: JSON.stringify({
						timestamp: "2026-11-27T10:01:00.000Z",
						provider: "openai",
						model: "gpt-5",
						tokens: { prompt_tokens: 20, completion_tokens: 10 },
						status: "ok",
					}),
				},
			]),
			get: vi.fn().mockReturnValue(undefined),
			run,
		}

		foldPendingRollupRows(adapter as never)

		expect(run).toHaveBeenLastCalledWith("DELETE FROM usagePending WHERE id <= ?", [42])
	})
})
