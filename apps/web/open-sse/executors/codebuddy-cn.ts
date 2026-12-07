import { systemPromptText } from "../shared/cliAgentPrompt.ts"
import { applyCodebuddyBodyDefaults, parseCodebuddyError } from "../shared/codebuddyChat.ts"
import { CODEBUDDY_CN_CLI_VERSION } from "../shared/codebuddyIdentity.ts"
import { composeSystemPrompt } from "../shared/nativeSystemPrompt.ts"
import { DefaultExecutor } from "./default.ts"

/**
 * CodeBuddyExecutor - talks to https://copilot.tencent.com/v2/chat/completions
 *
 * CodeBuddy is OpenAI-compatible but rejects non-stream chat requests
 * (HTTP 400, code 11101 "Non-stream chat request is currently not supported").
 * The same-format (openai→openai) translator path leaves body.stream as the
 * client sent it, so we force it true here - 9router still re-aggregates the
 * SSE into a JSON response for non-streaming clients.
 */
export class CodeBuddyExecutor extends DefaultExecutor {
	constructor() {
		super("codebuddy-cn")
	}

	transformRequest(model, body, stream, credentials) {
		const transformed = super.transformRequest(model, body, stream, credentials)
		applyCodebuddyBodyDefaults(transformed, { cliVersion: CODEBUDDY_CN_CLI_VERSION })

		// Tencent's filter rejects third-party CLI agent identities, so the system
		// prompt is rebuilt from CodeBuddy's own captured prompt. Whatever the client
		// actually asked for is appended after it rather than thrown away — the old
		// neutralise-the-whole-message rule deleted real user instructions that
		// happened to share the message with the identity line.
		if (Array.isArray(transformed.messages)) {
			const clientSystemText = transformed.messages
				.filter((m) => m && ["system", "developer"].includes(m.role))
				.map((m) => systemPromptText(m.content))
				.filter(Boolean)
				.join("\n\n")
			const composed = composeSystemPrompt("codebuddy-cn", clientSystemText, {
				modelId: model,
				modelName: model,
			})
			transformed.messages = [
				{ role: "system", content: composed.text },
				...transformed.messages.filter((m) => m && !["system", "developer"].includes(m.role)),
			]
		}

		// CodeBuddy only surfaces model reasoning when the request carries the CLI's
		// OpenAI-style params: reasoning_effort + reasoning_summary:"auto". 9router's
		// thinking pipeline sets reasoning_effort only when the client asks, and never
		// sets reasoning_summary - so reasoning never shows. Mirror the CLI here.
		const eff = transformed.reasoning_effort
		if (eff === "none" || eff === "off") {
			delete transformed.reasoning_effort // gateway has no "none" - just omit
		} else if (eff) {
			// Client explicitly asked for reasoning - mirror the CLI's reasoning_summary
			// so CodeBuddy surfaces the model's reasoning.
			transformed.reasoning_summary = "auto"
		}
		// No reasoning requested: leave both unset. Forcing reasoning_effort:"medium"
		// + reasoning_summary on plain requests makes CodeBuddy trip its content
		// filter and return an error (#2071).
		return transformed
	}

	parseError(response, bodyText) {
		return parseCodebuddyError(response, bodyText) || super.parseError(response, bodyText)
	}
}

export default CodeBuddyExecutor
