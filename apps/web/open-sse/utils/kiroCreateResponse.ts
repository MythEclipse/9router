/**
 * Kiro CreateResponse protocol adapter (`POST /v1/responses`).
 *
 * Accounts enrolled in Kiro's `create_response_api` experiment (AWS Builder ID, Kiro
 * Student) get 429 `USER_REQUEST_RATE_EXCEEDED` on `/generateAssistantResponse` even
 * with monthly quota left, because AWS throttles that path when it is used as the main
 * inference route. The executor replays such a turn against this endpoint.
 *
 * This module converts the Kiro conversation state into the CreateResponse body,
 * builds its headers, and translates the upstream SSE back into OpenAI-compatible
 * chunks so the existing kiro→openai passthrough serves both streaming and
 * non-streaming clients.
 */

import { AWS_REGION_PATTERN } from "../config/awsConstants.ts"
import { KIRO_RUNTIME_REGIONS } from "../config/kiroConstants.ts"
import { KIRO_IDE_VERSION } from "../shared/kiroIdentity.ts"

const encoder = new TextEncoder()
const decoder = new TextDecoder()

export const KIRO_RESPONSES_DEFAULT_HOST = "https://runtime.us-east-1.kiro.dev/v1/responses"
export const KIRO_IDE_ACP_USER_AGENT = `KiroIDE-${KIRO_IDE_VERSION}-KiroIDE/acp-client`

/** CreateResponse URL for an AWS region. */
export function buildKiroCreateResponseUrl(region = "us-east-1"): string {
	const requested = typeof region === "string" ? region.trim() : ""
	// The region is spliced into the hostname that receives the bearer token, so only a
	// validated runtime region may reach it; anything else keeps us-east-1.
	const reg =
		AWS_REGION_PATTERN.test(requested) && KIRO_RUNTIME_REGIONS.has(requested)
			? requested
			: "us-east-1"
	return `https://runtime.${reg}.kiro.dev/v1/responses`
}

type KiroTurn = {
	userInputMessage?: {
		content?: string
		modelId?: string
		origin?: string
		images?: Array<{ format?: string; source?: { bytes?: string } }>
		userInputMessageContext?: {
			toolResults?: Array<{ toolUseId?: string; content?: Array<{ text?: string }> }>
			tools?: Array<{
				toolSpecification?: {
					name?: string
					description?: string
					inputSchema?: { json?: unknown }
				}
			}>
		}
	}
	assistantResponseMessage?: {
		content?: string
		toolUses?: Array<{ toolUseId?: string; name?: string; input?: unknown }>
	}
}

/** Convert a Kiro conversation-state body into a CreateResponse request body. */
export function buildKiroCreateResponseBody({
	body,
	credentials,
	model,
}: {
	body?: Record<string, any> | null
	credentials?: Record<string, any> | null
	model: string
}): Record<string, unknown> {
	const cs = body?.conversationState
	const current = cs?.currentMessage
	const history: KiroTurn[] = cs?.history || []
	const turns = [...history, current].filter(Boolean) as KiroTurn[]

	const input: Array<Record<string, unknown>> = []
	for (const turn of turns) {
		const u = turn.userInputMessage
		if (u) {
			// Tool results arrive as their own function_call_output items.
			for (const r of u.userInputMessageContext?.toolResults || []) {
				input.push({
					type: "function_call_output",
					call_id: r.toolUseId,
					output: (r.content || []).map((p) => p.text ?? "").join("\n"),
				})
			}

			const images = (u.images || [])
				.filter((img) => img.source?.bytes)
				.map((img) => ({
					type: "input_image",
					image_url: `data:image/${String(img.format || "png").toLowerCase()};base64,${img.source?.bytes}`,
				}))

			const text = typeof u.content === "string" ? u.content : ""
			if (images.length > 0) {
				input.push({
					role: "user",
					content: [...(text ? [{ type: "input_text", text }] : []), ...images],
				})
			} else if (text) {
				input.push({ role: "user", content: text })
			}
		}

		const m = turn.assistantResponseMessage
		if (m) {
			if (typeof m.content === "string" && m.content) {
				input.push({ role: "assistant", content: m.content })
			}
			for (const c of m.toolUses || []) {
				input.push({
					type: "function_call",
					call_id: c.toolUseId,
					name: c.name,
					arguments: typeof c.input === "string" ? c.input : JSON.stringify(c.input ?? {}),
				})
			}
		}
	}

	const tools: Array<Record<string, unknown>> = []
	for (const t of current?.userInputMessage?.userInputMessageContext?.tools || []) {
		const s = t.toolSpecification
		if (s?.name) {
			tools.push({
				type: "function",
				name: s.name,
				description: s.description || "",
				parameters: s.inputSchema?.json || {},
			})
		}
	}

	let reasoning: Record<string, string> | undefined
	const f = body?.additionalModelRequestFields
	if (f && typeof f === "object") {
		const str = (v: unknown) => (typeof v === "string" && v ? v : undefined)
		const type = str(f.thinking?.type)
		const effort = str(f.output_config?.effort) ?? str(f.reasoning?.effort)
		const summary = str(f.thinking?.display)
		if (type || effort || summary) {
			reasoning = {
				...(type ? { type } : {}),
				...(effort ? { effort } : {}),
				...(summary ? { summary } : {}),
			}
		}
	}

	const profileArn = body?.profileArn || credentials?.providerSpecificData?.profileArn || undefined
	const conversationId = cs?.conversationId
	const metadata: Record<string, string> = {
		"kiro:agent_mode": "vibe",
		...(conversationId ? { "kiro:conversation_id": conversationId } : {}),
	}

	const resolvedModel = current?.userInputMessage?.modelId || body?._kiroUpstreamModel || model

	return {
		model: resolvedModel,
		input,
		...(tools.length ? { tools } : {}),
		stream: true,
		origin: current?.userInputMessage?.origin || "AI_EDITOR",
		...(profileArn ? { profileArn } : {}),
		metadata,
		...(reasoning ? { reasoning } : {}),
	}
}

/** Headers CreateResponse expects, including the identity its gate validates. */
export function buildKiroCreateResponseHeaders({
	credentials,
	body,
}: {
	credentials?: Record<string, any> | null
	body?: Record<string, any> | null
}): Record<string, string> {
	const token = credentials?.accessToken || credentials?.apiKey || ""
	const authMethod = credentials?.providerSpecificData?.authMethod
	const profileArn = credentials?.providerSpecificData?.profileArn || body?.profileArn

	const headers: Record<string, string> = {
		"Content-Type": "application/json",
		Authorization: `Bearer ${token}`,
		"x-amzn-kiro-origin": "AI_EDITOR",
		"x-amzn-codewhisperer-optout": "true",
		"User-Agent": KIRO_IDE_ACP_USER_AGENT,
		"x-amzn-kiro-attempt": "1;max=3",
	}

	if (profileArn) headers["x-amzn-kiro-profile"] = profileArn

	if (authMethod === "api_key" && (credentials?.apiKey || credentials?.accessToken)) {
		headers.TokenType = "API_KEY"
	} else if (authMethod === "external_idp") {
		headers.TokenType = "EXTERNAL_IDP"
	}

	if (credentials?.accessToken) headers["x-amz-sso-bearer"] = credentials.accessToken

	return headers
}

type CreateResponseEvent = {
	type?: string
	delta?: string
	refusal?: string
	item?: {
		type?: string
		id?: string
		call_id?: string
		name?: string
		arguments?: string
	}
	error?: unknown
	response?: {
		status?: string
		usage?: { input_tokens?: number; output_tokens?: number }
		error?: unknown
		incomplete_details?: { reason?: string }
	}
}

/**
 * Translate a CreateResponse SSE stream into OpenAI chat-completion chunks.
 *
 * Tool calls are numbered as they open and their arguments stream through
 * `input_json_delta`-style fragments, matching what the kiro→openai passthrough
 * already consumes.
 */
export function transformCreateResponseStreamToSSE(
	responseStream: ReadableStream<Uint8Array>,
	model: string,
): ReadableStream<Uint8Array> {
	const id = `chatcmpl-cr-${Date.now()}`
	const created = Math.floor(Date.now() / 1000)

	const sseChunk = (
		delta: Record<string, unknown>,
		finish: string | null = null,
		usage: Record<string, number> | null = null,
	) => {
		const chunkObj = {
			id,
			object: "chat.completion.chunk",
			created,
			model,
			choices: [{ index: 0, delta, finish_reason: finish ?? null }],
			...(usage ? { usage } : {}),
		}
		return encoder.encode(`data: ${JSON.stringify(chunkObj)}\n\n`)
	}

	let toolIdx = -1
	let curCallId: string | null = null
	const openCalls = new Set<string>()
	const arguedCalls = new Set<string>()
	let hasToolCalls = false
	let emittedRole = false

	let reader: ReadableStreamDefaultReader<Uint8Array> | null = null
	let cancelled = false

	return new ReadableStream<Uint8Array>({
		async start(controller) {
			reader = responseStream.getReader()
			let buffer = ""

			const processEvent = (event: CreateResponseEvent) => {
				const type = event?.type ?? ""

				if (type === "response.output_text.delta" && typeof event.delta === "string") {
					controller.enqueue(
						sseChunk(
							emittedRole ? { content: event.delta } : { role: "assistant", content: event.delta },
						),
					)
					emittedRole = true
				} else if (
					(type === "response.reasoning_text.delta" || type === "response.reasoning.delta") &&
					typeof event.delta === "string"
				) {
					controller.enqueue(
						sseChunk(
							emittedRole
								? { reasoning_content: event.delta }
								: { role: "assistant", reasoning_content: event.delta },
						),
					)
					emittedRole = true
				} else if (type === "response.refusal.delta" && typeof event.delta === "string") {
					controller.enqueue(
						sseChunk(
							emittedRole ? { content: event.delta } : { role: "assistant", content: event.delta },
						),
					)
					emittedRole = true
				} else if (
					type === "response.refusal.done" &&
					typeof event.refusal === "string" &&
					event.refusal
				) {
					controller.enqueue(sseChunk({ content: event.refusal }))
				} else if (type === "response.output_item.added" && event.item?.type === "function_call") {
					curCallId = event.item.call_id ?? event.item.id ?? ""
					openCalls.add(curCallId)
					hasToolCalls = true
					toolIdx++
					controller.enqueue(
						sseChunk({
							tool_calls: [
								{
									index: toolIdx,
									id: curCallId,
									type: "function",
									function: { name: event.item.name || "", arguments: "" },
								},
							],
						}),
					)
					emittedRole = true
				} else if (
					type === "response.function_call_arguments.delta" &&
					typeof event.delta === "string"
				) {
					if (curCallId) arguedCalls.add(curCallId)
					controller.enqueue(
						sseChunk({
							tool_calls: [{ index: toolIdx, function: { arguments: event.delta } }],
						}),
					)
				} else if (type === "response.output_item.done" && event.item?.type === "function_call") {
					const callId = event.item.call_id ?? event.item.id ?? ""
					if (openCalls.has(callId)) {
						openCalls.delete(callId)
						// Arguments that never streamed still have to reach the client.
						if (!arguedCalls.delete(callId) && event.item.arguments) {
							controller.enqueue(
								sseChunk({
									tool_calls: [{ index: toolIdx, function: { arguments: event.item.arguments } }],
								}),
							)
						}
					}
				} else if (type === "response.completed" || type === "response.incomplete") {
					const res = event.response || {}
					const incomplete = type === "response.incomplete" || res.status === "incomplete"
					const stopReasonMap: Record<string, string> = {
						max_output_tokens: "length",
						content_filter: "content_filter",
						compaction_required_for_model_handoff: "length",
					}
					const reason = res.incomplete_details?.reason ?? ""
					const finishReason =
						(incomplete && stopReasonMap[reason]) || (hasToolCalls ? "tool_calls" : "stop")

					let usage: Record<string, number> | null = null
					if (res.usage) {
						const inputTokens = res.usage.input_tokens || 0
						const outputTokens = res.usage.output_tokens || 0
						usage = {
							prompt_tokens: inputTokens,
							completion_tokens: outputTokens,
							total_tokens: inputTokens + outputTokens,
						}
					}

					controller.enqueue(sseChunk({}, finishReason, usage))
				} else if (type === "error" || type === "response.failed") {
					const err = type === "error" ? event.error : event.response?.error
					throw new Error(`CreateResponse stream failed: ${JSON.stringify(err ?? {})}`)
				}
			}

			try {
				while (!cancelled) {
					const { value, done } = await reader.read()
					if (cancelled) break
					buffer += done ? decoder.decode() : decoder.decode(value, { stream: true })
					const lines = buffer.split("\n")
					buffer = done ? "" : (lines.pop() ?? "")

					for (const rawLine of lines) {
						if (cancelled) break
						const line = rawLine.replace(/\r$/, "").trim()
						if (!line.startsWith("data:")) continue
						const dataStr = line.slice(5).trim()
						if (!dataStr || dataStr === "[DONE]") continue

						let parsed: CreateResponseEvent
						try {
							parsed = JSON.parse(dataStr)
						} catch {
							continue
						}
						processEvent(parsed)
					}

					if (done) break
				}

				if (!cancelled) {
					controller.enqueue(encoder.encode("data: [DONE]\n\n"))
					controller.close()
				}
			} catch (err) {
				if (!cancelled) {
					try {
						controller.error(err)
					} catch {
						// Controller already closed by the consumer; nothing left to signal.
					}
				}
			}
		},
		cancel(reason) {
			cancelled = true
			try {
				if (reader) {
					void reader.cancel(reason).catch(() => {})
				} else {
					void responseStream.cancel(reason).catch(() => {})
				}
			} catch {
				// Upstream already finished.
			}
		},
	})
}
