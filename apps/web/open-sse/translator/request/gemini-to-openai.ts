import { geminiToolChoice } from "../concerns/geminiConfig.ts"
import { normalizeSchemaTypes } from "../concerns/geminiSchema.ts"
import { createGeminiToolIds } from "../concerns/geminiToolIds.ts"
import { encodeDataUri } from "../concerns/image.ts"
import { collapseTextParts } from "../concerns/message.ts"
import { adjustMaxTokens } from "../formats/maxTokens.ts"
import { FORMATS } from "../formats.ts"
import { register } from "../index.ts"
import { GEMINI_ROLE, OPENAI_BLOCK, ROLE } from "../schema/index.ts"

// Convert Gemini request to OpenAI format
export function geminiToOpenAIRequest(model, body, stream) {
	const result: {
		model: unknown
		messages: unknown[]
		stream: unknown
		max_tokens?: unknown
		temperature?: unknown
		top_p?: unknown
		tool_choice?: unknown
		top_k?: unknown
		stop?: unknown
		tools?: { type: string; function: { name: unknown; description: unknown; parameters: unknown } }[]
	} = {
		model: model,
		messages: [],
		stream: stream,
	}

	// Generation config
	if (body.generationConfig) {
		const config = body.generationConfig
		if (config.maxOutputTokens) {
			const tempBody = { max_tokens: config.maxOutputTokens, tools: body.tools }
			result.max_tokens = adjustMaxTokens(tempBody)
		}
		if (config.temperature !== undefined) {
			result.temperature = config.temperature
		}
		if (config.topP !== undefined) {
			result.top_p = config.topP
		}
	}

	if (body.generationConfig?.topK !== undefined) result.top_k = body.generationConfig.topK
	if (body.generationConfig?.stopSequences) result.stop = body.generationConfig.stopSequences

	// System instruction
	if (body.systemInstruction) {
		const systemText = extractGeminiText(body.systemInstruction)
		if (systemText) {
			result.messages.push({
				role: ROLE.SYSTEM,
				content: systemText,
			})
		}
	}

	// Convert contents to messages
	if (body.contents && Array.isArray(body.contents)) {
		const toolIds = createGeminiToolIds(body.contents)
		for (const content of body.contents) {
			const converted = convertGeminiContent(content, toolIds)
			if (converted) {
				if (Array.isArray(converted)) result.messages.push(...converted)
				else result.messages.push(converted)
			}
		}
	}

	// Tools
	if (body.tools && Array.isArray(body.tools)) {
		result.tools = []
		for (const tool of body.tools) {
			if (tool.functionDeclarations) {
				for (const func of tool.functionDeclarations) {
					result.tools.push({
						type: OPENAI_BLOCK.FUNCTION,
						function: {
							name: func.name,
							description: func.description || "",
							parameters: normalizeSchemaTypes(func.parametersJsonSchema || func.parameters) || {
								type: "object",
								properties: {},
							},
						},
					})
				}
			}
		}
	}

	const toolChoice = geminiToolChoice(body.toolConfig?.functionCallingConfig)
	if (toolChoice !== undefined) result.tool_choice = toolChoice

	return result
}

// Convert Gemini content to OpenAI message
function convertGeminiContent(content, toolIds) {
	const role = content.role === GEMINI_ROLE.MODEL ? ROLE.ASSISTANT : ROLE.USER

	if (!content.parts || !Array.isArray(content.parts)) {
		return null
	}

	const parts = []
	const toolCalls = []
	const toolResults = []
	let reasoningContent = ""

	for (const part of content.parts) {
		if (part.thought === true && typeof part.text === "string") {
			reasoningContent += part.text
		} else if (part.text !== undefined) {
			parts.push({ type: OPENAI_BLOCK.TEXT, text: part.text })
		}

		const inlineData = part.inlineData || part.inline_data
		if (inlineData) {
			parts.push({
				type: OPENAI_BLOCK.IMAGE_URL,
				image_url: {
					url: encodeDataUri(inlineData.mimeType || inlineData.mime_type, inlineData.data),
				},
			})
		}

		if (part.functionCall) {
			// Pair id-less calls by occurrence, including parallel calls of the same tool.
			toolCalls.push({
				id: toolIds.call(part.functionCall),
				type: OPENAI_BLOCK.FUNCTION,
				function: {
					name: part.functionCall.name,
					arguments: JSON.stringify(part.functionCall.args || {}),
				},
			})
		}

		if (part.functionResponse) {
			toolResults.push({
				role: ROLE.TOOL,
				tool_call_id: toolIds.response(part.functionResponse),
				content: JSON.stringify(
					part.functionResponse.response && Object.hasOwn(part.functionResponse.response, "result")
						? part.functionResponse.response.result
						: (part.functionResponse.response ?? {}),
				),
			})
		}
	}

	let message = null
	if (toolCalls.length > 0) {
		message = { role: ROLE.ASSISTANT }
		if (parts.length > 0) {
			message.content = collapseTextParts(parts)
		}
		message.tool_calls = toolCalls
	} else if (parts.length > 0) {
		message = {
			role,
			content: collapseTextParts(parts),
		}
	}

	if (reasoningContent) {
		message ||= { role }
		message.reasoning_content = reasoningContent
	}

	// Complete the parts scan before returning: parallel results must all precede
	// any co-located follow-up text or calls in the OpenAI message sequence.
	if (toolResults.length > 0) {
		return message ? [...toolResults, message] : toolResults
	}
	return message
}

// Extract text from Gemini content
function extractGeminiText(content) {
	if (typeof content === "string") return content
	if (content.parts && Array.isArray(content.parts)) {
		return content.parts.map((p) => p.text || "").join("")
	}
	return ""
}

// Register
register(FORMATS.GEMINI, FORMATS.OPENAI, geminiToOpenAIRequest, null)
register(FORMATS.GEMINI_CLI, FORMATS.OPENAI, geminiToOpenAIRequest, null)
