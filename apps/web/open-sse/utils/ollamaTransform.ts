import { safePipeResponseBody } from "./streamHandler.ts"

// Transform OpenAI SSE stream to Ollama JSON lines format
export function transformToOllama(response, model) {
	let buffer = ""
	let pendingToolCalls: Record<string, any> = {}
	let sentDone = false
	const decoder = new TextDecoder()
	const encoder = new TextEncoder()

	const processLine = (line: string, controller: TransformStreamDefaultController<Uint8Array>) => {
		if (!line.startsWith("data:")) return
		const data = line.slice(5).trim()

		if (data === "[DONE]") {
			if (!sentDone) {
				sentDone = true
				const ollamaEnd =
					JSON.stringify({ model, message: { role: "assistant", content: "" }, done: true }) + "\n"
				controller.enqueue(encoder.encode(ollamaEnd))
			}
			return
		}

		try {
			const parsed = JSON.parse(data)
			const delta = parsed.choices?.[0]?.delta || {}
			const content = delta.content || ""
			const toolCalls = delta.tool_calls

			if (toolCalls) {
				for (const tc of toolCalls) {
					const idx = tc.index
					if (!pendingToolCalls[idx]) {
						pendingToolCalls[idx] = { id: tc.id, function: { name: "", arguments: "" } }
					}
					if (tc.function?.name) pendingToolCalls[idx].function.name += tc.function.name
					if (tc.function?.arguments) pendingToolCalls[idx].function.arguments += tc.function.arguments
				}
			}

			if (content) {
				const ollama =
					JSON.stringify({ model, message: { role: "assistant", content }, done: false }) + "\n"
				controller.enqueue(encoder.encode(ollama))
			}

			const finishReason = parsed.choices?.[0]?.finish_reason
			if (finishReason === "tool_calls" || finishReason === "stop") {
				const toolCallsArr = Object.values(pendingToolCalls)
				if (toolCallsArr.length > 0) {
					const formattedCalls = toolCallsArr.map((tc) => ({
						function: {
							name: tc.function.name,
							arguments: (() => {
								try {
									return JSON.parse(tc.function.arguments || "{}")
								} catch {
									return {}
								}
							})(),
						},
					}))
					sentDone = true
					const ollama =
						JSON.stringify({
							model,
							message: { role: "assistant", content: "", tool_calls: formattedCalls },
							done: true,
						}) + "\n"
					controller.enqueue(encoder.encode(ollama))
					pendingToolCalls = {}
				} else if (finishReason === "stop" && !sentDone) {
					sentDone = true
					const ollamaEnd =
						JSON.stringify({ model, message: { role: "assistant", content: "" }, done: true }) + "\n"
					controller.enqueue(encoder.encode(ollamaEnd))
				}
			}
		} catch (_e) {
			// Silently ignore parse errors
		}
	}

	const transform = new TransformStream({
		transform(chunk, controller) {
			buffer += decoder.decode(chunk, { stream: true })
			const lines = buffer.split("\n")
			buffer = lines.pop() || ""

			for (const line of lines) {
				processLine(line, controller)
			}
		},
		flush(controller) {
			buffer += decoder.decode()
			if (buffer.trim()) {
				for (const line of buffer.split("\n")) {
					processLine(line, controller)
				}
				buffer = ""
			}
			if (!sentDone) {
				sentDone = true
				const ollamaEnd =
					JSON.stringify({ model, message: { role: "assistant", content: "" }, done: true }) + "\n"
				controller.enqueue(encoder.encode(ollamaEnd))
			}
		},
	})

	if (!response.body) {
		return new Response("", {
			status: response.status,
			headers: { "Content-Type": "application/x-ndjson" },
		})
	}
	const pipedBody = safePipeResponseBody(response, transform, { context: "Ollama SSE transform" })
	return new Response(pipedBody, {
		headers: { "Content-Type": "application/x-ndjson", "Access-Control-Allow-Origin": "*" },
	})
}
