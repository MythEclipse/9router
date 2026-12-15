import {
	bareCodebuddyModelId,
	clampCodebuddyEffort,
	readCodebuddyThinkingDeclarations,
} from "9router-api/domain/codebuddy-thinking"
import { systemPromptText } from "../shared/cliAgentPrompt.ts"
import {
	applyCodebuddyBodyDefaults,
	encodeCodebuddyRequestBody,
	normalizeCodebuddyMessages,
	parseCodebuddyError,
} from "../shared/codebuddyChat.ts"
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
				...normalizeCodebuddyMessages(transformed.messages, { userAsBlocks: false }),
			]
		}

		applyCodebuddyBodyDefaults(transformed, {
			cliVersion: CODEBUDDY_CN_CLI_VERSION,
			provider: this.provider,
			model,
		})

		// CodeBuddy only surfaces model reasoning when the request carries the CLI's
		// OpenAI-style params: reasoning_effort + reasoning_summary. 9router's thinking
		// pipeline sets reasoning_effort only when the client asks, and never sets
		// reasoning_summary - so reasoning never shows. Mirror the CLI here.
		//
		// The value comes from the model's own contract, not a literal: CodeBuddy declares
		// `reasoning.summary` per model in its product config ("auto" on every model that
		// declares it), and it also declares which efforts it honours. An effort outside
		// `supportedEfforts` is clamped upstream without saying so, so it is clamped here
		// where the caller can see it.
		const declaration = readCodebuddyThinkingDeclarations()?.get(bareCodebuddyModelId(model)) ?? null
		const eff = transformed.reasoning_effort
		if (eff === "none" || eff === "off") {
			delete transformed.reasoning_effort // CodeBuddy has no "none" effort - omit it
		} else if (eff) {
			// Clamp here, using the model's declared set. CodeBuddy rewrites an unsupported
			// effort upstream without saying so, so a request for "max" would run at "high"
			// and the caller would never learn. Clamping on this side keeps what was sent and
			// what ran in agreement.
			transformed.reasoning_effort = clampCodebuddyEffort(eff, declaration)
			// `reasoning_summary` is what makes CodeBuddy emit the reasoning text at all; its
			// value is the model's own declared summary mode, defaulting to "auto".
			transformed.reasoning_summary = declaration?.summary || "auto"
		}
		// No reasoning requested: leave both unset. Forcing reasoning_effort:"medium"
		// + reasoning_summary on plain requests makes CodeBuddy trip its content
		// filter and return an error (#2071).
		return transformed
	}

	protected encodeRequestBody(bodyStr, headers, proxyOptions) {
		return encodeCodebuddyRequestBody(bodyStr, headers, proxyOptions)
	}

	parseError(response, bodyText) {
		return parseCodebuddyError(response, bodyText) || super.parseError(response, bodyText)
	}
}

export default CodeBuddyExecutor
