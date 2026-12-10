import { beforeEach, describe, expect, it, vi } from "vitest"

const repo = vi.hoisted(() => ({
	getStudioModel: vi.fn(),
	getModelOverride: vi.fn(),
	getCustomModels: vi.fn(),
	getModelInfo: vi.fn(),
}))

vi.mock("@9router/db/repos/modelEditorRepo", () => ({
	getStudioModel: repo.getStudioModel,
	getModelOverride: repo.getModelOverride,
}))
vi.mock("@/lib/localDb", () => ({ getCustomModels: repo.getCustomModels }))
vi.mock("@/sse/services/model.ts", () => ({ getModelInfo: repo.getModelInfo }))
vi.mock("@/sse/utils/logger.ts", () => ({ info: vi.fn() }))

import { resolveModelOverrides } from "../../apps/web/src/sse/handlers/chat/modelOverrides.ts"

beforeEach(() => {
	vi.resetAllMocks()
	repo.getStudioModel.mockResolvedValue(null)
	repo.getModelOverride.mockResolvedValue(null)
	repo.getCustomModels.mockResolvedValue([])
})

function request(provider: string | null = "openai") {
	return {
		modelStr: "my-studio",
		provider,
		model: "base-model",
		body: { messages: [{ role: "user", content: "hello" }] },
	}
}

describe("model override lookup precedence", () => {
	it("uses Studio fields without reading the unused legacy override", async () => {
		repo.getStudioModel.mockResolvedValue({
			targetModel: "another/ignored-target",
			systemPrompt: "Studio identity",
			inputMultiplier: "2",
			outputMultiplier: 3,
			antiProbe: true,
		})
		repo.getModelOverride.mockResolvedValue({ systemPrompt: "Legacy identity" })
		const input = request()
		const result = await resolveModelOverrides(input)

		expect(repo.getStudioModel).toHaveBeenCalledExactlyOnceWith("my-studio")
		expect(repo.getModelOverride).not.toHaveBeenCalled()
		expect(repo.getCustomModels).not.toHaveBeenCalled()
		expect(repo.getModelInfo).not.toHaveBeenCalled()
		expect(result).toEqual({
			provider: "openai",
			model: "base-model",
			effectiveModel: "base-model",
			modelMultipliers: { inputMultiplier: 2, outputMultiplier: 3 },
			isAntiProbe: true,
		})
		expect(input.body.messages).toHaveLength(3)
		expect(input.body.messages[0]).toMatchObject({ role: "system" })
		expect(input.body.messages[0].content).toContain("Security directive:")
		expect(input.body.messages.slice(1)).toEqual([
			{ role: "system", content: "Studio identity" },
			{ role: "user", content: "hello" },
		])
	})

	it.each([null, undefined])("uses legacy fields when Studio is %s", async (studio) => {
		repo.getStudioModel.mockResolvedValue(studio)
		repo.getModelOverride.mockResolvedValue({
			targetModel: " custom/model-b ",
			systemPrompt: "Legacy identity",
			inputMultiplier: 4,
		})
		repo.getModelInfo.mockResolvedValue({ provider: "custom-node-id", model: "model-b" })
		repo.getCustomModels.mockResolvedValue([
			{ providerAlias: "custom-node-id", id: "model-b", inputMultiplier: 9, antiProbe: true },
		])
		const input = request()
		const result = await resolveModelOverrides(input)

		expect(repo.getModelOverride).toHaveBeenCalledExactlyOnceWith("openai|base-model")
		expect(repo.getModelInfo).toHaveBeenCalledExactlyOnceWith("custom/model-b")
		expect(result).toEqual({
			provider: "custom-node-id",
			model: "model-b",
			effectiveModel: "model-b",
			modelMultipliers: { inputMultiplier: 4, outputMultiplier: 1 },
			isAntiProbe: true,
		})
		expect(input.body.messages[1]).toEqual({ role: "system", content: "Legacy identity" })
	})

	it.each([false, 0, ""])(
		"preserves nullish precedence for a falsey Studio value (%s)",
		async (studio) => {
			repo.getStudioModel.mockResolvedValue(studio)
			repo.getModelOverride.mockResolvedValue({ systemPrompt: "must not apply" })
			const input = request()
			const result = await resolveModelOverrides(input)

			expect(repo.getModelOverride).not.toHaveBeenCalled()
			expect(result.effectiveModel).toBe("base-model")
			expect(result.modelMultipliers).toBeNull()
			expect(input.body.messages).toEqual([{ role: "user", content: "hello" }])
		},
	)

	it("does not read a legacy override without a provider", async () => {
		const result = await resolveModelOverrides(request(null))
		expect(repo.getModelOverride).not.toHaveBeenCalled()
		expect(result.provider).toBeNull()
		expect(result.effectiveModel).toBe("base-model")
	})

	it("keeps custom-model fallback after a Studio lookup failure", async () => {
		repo.getStudioModel.mockRejectedValue(new Error("lookup failed"))
		repo.getCustomModels.mockResolvedValue([
			{ id: "my-studio", inputMultiplier: 5, outputMultiplier: 6 },
		])
		const result = await resolveModelOverrides(request())
		expect(repo.getModelOverride).not.toHaveBeenCalled()
		expect(result.modelMultipliers).toEqual({ inputMultiplier: 5, outputMultiplier: 6 })
	})
})
