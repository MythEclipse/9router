import { geminiToolChoice } from "../concerns/geminiConfig.ts"
import { normalizeSchemaTypes } from "../concerns/geminiSchema.ts"
import { createGeminiToolIds } from "../concerns/geminiToolIds.ts"
import { encodeDataUri } from "../concerns/image.ts"
import { collapseTextParts } from "../concerns/message.ts"
import { budgetToEffort } from "../concerns/thinking.ts"
import { adjustMaxTokens } from "../formats/maxTokens.ts"
import { FORMATS } from "../formats.ts"
import { register } from "../index.ts"
import { GEMINI_ROLE, OPENAI_BLOCK, ROLE } from "../schema/index.ts"

// Convert Antigravity request to OpenAI format
// Antigravity body: { project, model, userAgent, requestType, requestId, request: { contents, systemInstruction, tools, toolConfig, generationConfig, sessionId } }
export function antigravityToOpenAIRequest(model, body, stream) {
	const req = body.request || body
	const result: {
		model: unknown
		messages: unknown[]
		stream: unknown
		max_tokens?: unknown
		temperature?: unknown
		top_p?: unknown
		tool_choice?: unknown
		top_k?: unknown
		reasoning_effort?: unknown
		tools?: { type: string; function: { name: unknown; description: unknown; parameters: unknown } }[]
	} = {
		model: model,
		messages: [],
		stream: stream,
	}

	// Generation config
	if (req.generationConfig) {
		const config = req.generationConfig
		if (config.maxOutputTokens) {
			const tempBody = { max_tokens: config.maxOutputTokens, tools: req.tools }
			result.max_tokens = adjustMaxTokens(tempBody)
		}
		if (config.temperature !== undefined) {
			result.temperature = config.temperature
		}
		if (config.topP !== undefined) {
			result.top_p = config.topP
		}
		if (config.topK !== undefined) {
			result.top_k = config.topK
		}

		// Thinking config → reasoning_effort
		if (config.thinkingConfig) {
			const effort = budgetToEffort(config.thinkingConfig.thinkingBudget || 0)
			if (effort) result.reasoning_effort = effort
		}
	}

	// System instruction
	if (req.systemInstruction) {
		const systemText = extractText(req.systemInstruction)
		if (systemText) {
			result.messages.push({ role: ROLE.SYSTEM, content: systemText })
		}
	}

	// Convert contents to messages
	if (req.contents && Array.isArray(req.contents)) {
		const toolIds = createGeminiToolIds(req.contents)
		for (const content of req.contents) {
			const converted = convertContent(content, toolIds)
			if (converted) {
				if (Array.isArray(converted)) {
					result.messages.push(...converted)
				} else {
					result.messages.push(converted)
				}
			}
		}
	}

	// Tools
	if (req.tools && Array.isArray(req.tools)) {
		result.tools = []
		for (const tool of req.tools) {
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

	const toolChoice = geminiToolChoice(req.toolConfig?.functionCallingConfig)
	if (toolChoice !== undefined) result.tool_choice = toolChoice

	return result
}

// Convert Antigravity content to OpenAI message
// Handles: text, thought, thoughtSignature, functionCall, functionResponse, inlineData
function convertContent(content, toolIds) {
	const role = content.role === GEMINI_ROLE.MODEL ? ROLE.ASSISTANT : ROLE.USER

	if (!content.parts || !Array.isArray(content.parts)) {
		return null
	}

	const textParts = []
	const toolCalls = []
	const toolResults = []
	let reasoningContent = ""

	for (const part of content.parts) {
		// Thinking content (thought: true)
		if (part.thought === true && part.text) {
			reasoningContent += part.text
			continue
		}

		// Text with thoughtSignature = regular text after thinking
		if (part.thoughtSignature && part.text !== undefined && !part.functionCall && !part.inlineData) {
			if (part.text) {
				textParts.push({ type: OPENAI_BLOCK.TEXT, text: part.text })
			}
			continue
		}

		// Regular text
		if (part.text !== undefined && part.text !== "") {
			textParts.push({ type: OPENAI_BLOCK.TEXT, text: part.text })
		}

		// Inline data (images)
		const inlineData = part.inlineData || part.inline_data
		if (inlineData) {
			textParts.push({
				type: OPENAI_BLOCK.IMAGE_URL,
				image_url: {
					url: encodeDataUri(inlineData.mimeType || inlineData.mime_type, inlineData.data),
				},
			})
		}

		// Function call
		if (part.functionCall) {
			toolCalls.push({
				// Pair id-less calls by occurrence so parallel calls of one tool remain distinct.
				id: toolIds.call(part.functionCall),
				type: OPENAI_BLOCK.FUNCTION,
				function: {
					name: part.functionCall.name,
					arguments: JSON.stringify(part.functionCall.args || {}),
				},
			})
		}

		// Function response → collect all, each becomes a separate tool message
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

	// Content with functionResponses - return array of tool result messages,
	// plus an assistant message for any co-located tool calls / text.
	if (toolResults.length > 0) {
		if (toolCalls.length > 0 || textParts.length > 0 || reasoningContent) {
			const assistantMsg: {
				role: string
				content?: unknown
				reasoning_content?: unknown
				tool_calls?: unknown
			} = { role: toolCalls.length ? ROLE.ASSISTANT : role }
			if (textParts.length > 0) {
				assistantMsg.content = collapseTextParts(textParts)
			}
			if (reasoningContent) {
				assistantMsg.reasoning_content = reasoningContent
			}
			if (toolCalls.length > 0) {
				assistantMsg.tool_calls = toolCalls
			}
			return [...toolResults, assistantMsg]
		}
		return toolResults
	}

	// Assistant with tool calls
	if (toolCalls.length > 0) {
		const msg: {
			role: string
			content?: unknown
			reasoning_content?: unknown
			tool_calls?: unknown
		} = { role: ROLE.ASSISTANT }
		if (textParts.length > 0) {
			msg.content = collapseTextParts(textParts)
		}
		if (reasoningContent) {
			msg.reasoning_content = reasoningContent
		}
		msg.tool_calls = toolCalls
		return msg
	}

	// Regular message
	if (textParts.length > 0 || reasoningContent) {
		const msg: { role: unknown; content?: unknown; reasoning_content?: unknown } = { role }
		if (textParts.length > 0) {
			msg.content = collapseTextParts(textParts)
		}
		if (reasoningContent) {
			msg.reasoning_content = reasoningContent
		}
		return msg
	}

	return null
}

// Extract text from systemInstruction
function extractText(instruction) {
	if (typeof instruction === "string") return instruction
	if (instruction.parts && Array.isArray(instruction.parts)) {
		return instruction.parts.map((p) => p.text || "").join("")
	}
	return ""
}

// Register
register(FORMATS.ANTIGRAVITY, FORMATS.OPENAI, antigravityToOpenAIRequest, null)
