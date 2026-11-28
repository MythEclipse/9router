import { beforeEach, describe, expect, it, vi } from "vitest"

import {
	getRotatedModels,
	handleComboChat,
	resetComboRotation,
} from "../../apps/web/open-sse/services/combo.js"

describe("combo round-robin routing", () => {
	beforeEach(() => {
		resetComboRotation()
	})

	it("keeps existing one-request round-robin behavior by default", () => {
		const models = ["provider/model-a", "provider/model-b"]

		const firstChoices = Array.from(
			{ length: 4 },
			() => getRotatedModels(models, "code-xhigh", "round-robin")[0],
		)

		expect(firstChoices).toEqual([
			"provider/model-a",
			"provider/model-b",
			"provider/model-a",
			"provider/model-b",
		])
	})

	it("sticks to each combo model for the configured number of requests", () => {
		const models = ["provider/model-a", "provider/model-b"]

		const firstChoices = Array.from(
			{ length: 6 },
			() => getRotatedModels(models, "code-xhigh", "round-robin", 2)[0],
		)

		expect(firstChoices).toEqual([
			"provider/model-a",
			"provider/model-a",
			"provider/model-b",
			"provider/model-b",
			"provider/model-a",
			"provider/model-a",
		])
	})

	it("tracks sticky rotation independently per combo", () => {
		const models = ["provider/model-a", "provider/model-b"]

		expect(getRotatedModels(models, "code-high", "round-robin", 2)[0]).toBe("provider/model-a")
		expect(getRotatedModels(models, "code-xhigh", "round-robin", 2)[0]).toBe("provider/model-a")
		expect(getRotatedModels(models, "code-high", "round-robin", 2)[0]).toBe("provider/model-a")
		expect(getRotatedModels(models, "code-high", "round-robin", 2)[0]).toBe("provider/model-b")
		expect(getRotatedModels(models, "code-xhigh", "round-robin", 2)[0]).toBe("provider/model-a")
	})

	it("does not rotate fallback combos", () => {
		const models = ["provider/model-a", "provider/model-b"]

		expect(getRotatedModels(models, "code-xhigh", "fallback", 2)).toEqual(models)
		expect(getRotatedModels(models, "code-xhigh", "fallback", 2)).toEqual(models)
	})

	it("skips 503 with retryAfter immediately without transient cooldown sleep", async () => {
		const log = { info: vi.fn(), warn: vi.fn(), debug: vi.fn(), error: vi.fn() }
		const startedAt = Date.now()
		const response = await handleComboChat({
			body: { model: "fast-combo", messages: [{ role: "user", content: "hi" }] },
			models: ["prov-a/model-1", "prov-b/model-2"],
			comboName: "fast-combo",
			comboStrategy: "fallback",
			log,
			handleSingleModel: async (_b: unknown, modelStr: string) => {
				if (modelStr === "prov-a/model-1") {
					return new Response(
						JSON.stringify({
							error: { message: "[prov-a/model-1] Rate limit exceeded" },
							retryAfter: new Date(Date.now() + 60_000).toISOString(),
						}),
						{ status: 503, headers: { "Content-Type": "application/json" } },
					)
				}
				return new Response(JSON.stringify({ choices: [{ message: { content: "ok" } }] }), {
					status: 200,
					headers: { "Content-Type": "application/json" },
				})
			},
		})

		expect(response.status).toBe(200)
		// Would be >= 2000ms if the transient 503 sleep fired on local exhaustion.
		expect(Date.now() - startedAt).toBeLessThan(500)
	})

	it("advances round-robin past an exhausted head even when stickyLimit > 1", async () => {
		const log = { info: vi.fn(), warn: vi.fn(), debug: vi.fn(), error: vi.fn() }
		const firstAttempts: string[] = []

		for (let r = 0; r < 2; r++) {
			await handleComboChat({
				body: { model: "rr-combo", messages: [{ role: "user", content: "hi" }] },
				models: ["prov-a/model-1", "prov-b/model-2"],
				comboName: "rr-combo",
				comboStrategy: "round-robin",
				comboStickyLimit: 3,
				log,
				handleSingleModel: async (_b: unknown, modelStr: string) => {
					if (r === 0 || firstAttempts.length === 2) firstAttempts.push(modelStr)
					if (modelStr === "prov-a/model-1") {
						return new Response(
							JSON.stringify({
								error: { message: "All accounts unavailable" },
								retryAfter: new Date(Date.now() + 60_000).toISOString(),
							}),
							{ status: 503, headers: { "Content-Type": "application/json" } },
						)
					}
					return new Response(JSON.stringify({ choices: [{ message: { content: "ok" } }] }), {
						status: 200,
						headers: { "Content-Type": "application/json" },
					})
				},
			})
		}

		// Request 1 tried prov-a/model-1 then prov-b/model-2; Request 2 started directly on prov-b/model-2.
		expect(firstAttempts).toEqual(["prov-a/model-1", "prov-b/model-2", "prov-b/model-2"])
	})
})
