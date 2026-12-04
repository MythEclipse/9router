import { OPENAI_BLOCK } from "../schema/index.ts"

export function geminiToolChoice(config) {
	if (!config) return undefined
	switch (config.mode) {
		case "NONE":
			return "none"
		case "ANY":
			return config.allowedFunctionNames?.length === 1
				? { type: OPENAI_BLOCK.FUNCTION, function: { name: config.allowedFunctionNames[0] } }
				: "required"
		case "AUTO":
		case "VALIDATED":
			return "auto"
		default:
			return undefined
	}
}

export function openaiToolConfig(choice) {
	if (!choice) return undefined
	if (choice === "none") return { functionCallingConfig: { mode: "NONE" } }
	if (choice === "required") return { functionCallingConfig: { mode: "ANY" } }
	if (choice?.function?.name)
		return {
			functionCallingConfig: { mode: "ANY", allowedFunctionNames: [choice.function.name] },
		}
	return { functionCallingConfig: { mode: "AUTO" } }
}
