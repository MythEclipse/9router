// CodeBuddy CLI release this provider impersonates. Single source for the
// User-Agent / X-IDE-Version pair, the oauth `userAgent` and the request body's
// harnessMetadata.harnessVersion — keep them level with the published CLI.
// Source: `npm view @tencent-ai/codebuddy-code version` (2.190.0 on 2026-12-07)
// and the installed CLI's own wire capture. The constants live in
// shared/codebuddyIdentity.ts so the intl lane derives from the same module.
import {
	CODEBUDDY_CN_CLI_VERSION,
	CODEBUDDY_CN_UA,
	CODEBUDDY_STAINLESS,
} from "@/open-sse/shared/codebuddyIdentity.ts"

export const CODEBUDDY_CLI_VERSION = CODEBUDDY_CN_CLI_VERSION

const CodebuddyCn = {
	id: "codebuddy-cn",
	// Short model prefix (cbcn/glm-5.2). "cbcn" = CodeBuddy CN; reserve "cbai"
	// for a future codebuddy-ai (intl) provider. The full id still resolves.
	alias: "cbcn",
	uiAlias: "cbcn",
	hidden: false,
	priority: 90,
	display: {
		name: "CodeBuddy CN",
		icon: "smart_toy",
		color: "#006EFF",
		website: "https://copilot.tencent.com",
		notice: {
			signupUrl: "https://copilot.tencent.com",
		},
	},
	category: "oauth",
	authModes: ["oauth", "apikey"],
	hasOAuth: true,
	transport: {
		baseUrl: "https://copilot.tencent.com/v2/chat/completions",
		forceStream: true,
		// CodeBuddy is a unified OpenAI-compatible gateway: every model (GLM, Kimi,
		// MiniMax, DeepSeek, Hunyuan) takes reasoning via OpenAI-style reasoning_effort,
		// not its vendor-native thinking shape. Force the openai thinking format.
		thinkingFormat: "openai",
		headers: {
			// @tencent-ai/codebuddy-code@2.190.0 (npm latest) sends
			// `${brand}/${version} CodeBuddy/${version}` — TWO tokens. Captured
			// verbatim from the installed CLI's POST /v2/chat/completions
			// (2026-12-07): "CLI/2.190.0 CodeBuddy/2.190.0". The single-token
			// "CLI/<v>" form this registry used before does not occur on the wire.
			"User-Agent": CODEBUDDY_CN_UA,
			"X-Product": "SaaS",
			"X-IDE-Type": "CLI",
			"X-IDE-Name": "CLI",
			"X-IDE-Version": CODEBUDDY_CLI_VERSION,
			// Agent-plane identity the CLI always carries. Without these the
			// gateway still answers, but the request is not attributable to the
			// CLI lane and quota/telemetry attribution differs from a real client.
			"X-Agent-Core": "agent-cli",
			"X-Agent-Intent": "craft",
			"X-Agent-Purpose": "conversation",
			"X-Agent-Runtime": "other",
			"X-Agent-Type": "main",
			"X-Feature-Module": "cli_local",
			"X-Private-Data": "false",
			"x-requested-with": "XMLHttpRequest",
			"x-codebuddy-request": "1",
			// Stainless SDK fingerprint the CLI's bundled @anthropic-ai/sdk emits.
			// Package version is the CLI's own pinned SDK, not a guess; the arch/os
			// pair is what the SDK derives from the runtime it is on.
			"X-Stainless-Lang": CODEBUDDY_STAINLESS.lang,
			"X-Stainless-Package-Version": CODEBUDDY_STAINLESS.packageVersion,
			"X-Stainless-Retry-Count": CODEBUDDY_STAINLESS.retryCount,
			"X-Stainless-Runtime": CODEBUDDY_STAINLESS.runtime,
			"X-Stainless-Runtime-Version": CODEBUDDY_STAINLESS.runtimeVersion,
			"X-Stainless-Arch": CODEBUDDY_STAINLESS.arch,
			"X-Stainless-OS": CODEBUDDY_STAINLESS.os,
		},
		auth: {
			combined: true,
			header: "Authorization",
			scheme: "bearer",
			// Channel check requires the plugin's request/conversation ids — without
			// them upstream rejects with 400 / 11128 "request illegal".
			hooks: ["codebuddyHeaders"],
		},
		// Quota endpoint differs from the chat gateway: POST returns nested Tencent
		// billing payload (data.Response.Data.Accounts[]). See services/usage/codebuddy-cn.js.
		usage: {
			url: "https://copilot.tencent.com/v2/billing/meter/get-user-resource",
		},
	},
	models: [
		{ id: "glm-5.2", name: "GLM-5.2" },
		{ id: "glm-5.1", name: "GLM-5.1" },
		{ id: "minimax-m3", name: "MiniMax-M3" },
		// Catalog mirrors the server's product-config payload (the plugin fetches
		// it from copilot.tencent.com). Models the server no longer publishes are
		// removed even when the chat endpoint still answers them - the published
		// list is the contract. Drop log: glm-5.0 / glm-4.7 and hy4-preview-x
		// (endpoint returns 11102 "model service info not found"), plus
		// glm-5.0-turbo / minimax-m2.7 / kimi-k2.5 / hy3-preview /
		// deepseek-v3-2-volc (absent from the server list, though still answering
		// 200), glm-5v-turbo / kimi-k2.7 / kimi-k2.6 (absent from the server list
		// since the 2026-09-30 snapshot, replaced by kimi-k2.8-preview), and
		// deepseek-v4-flash (replaced server-side by deepseek-v4.1-flash, then
		// re-listed briefly — kept out; endpoint still answers 200 but the list
		// is the contract). hy3-x is the paid tier of hy3 and stays excluded.
		// "-x" suffix = paid tier of the same model (free id rides the promo quota).
		{ id: "hy3", name: "Hy3" },
		{ id: "hy4-preview", name: "Hy4-Preview" },
		{ id: "glm-5.3", name: "GLM-5.3" },
		{ id: "glm-5.3-flash", name: "GLM-5.3-Flash" },
		{ id: "kimi-k3-1", name: "Kimi-K3" },
		{ id: "kimi-k2.8-preview", name: "Kimi-K2.8-Preview" },
		{ id: "deepseek-v4-pro", name: "DeepSeek-V4-Pro" },
		{ id: "deepseek-v4.1-flash", name: "DeepSeek-V4.1-Flash" },
	],
	oauth: {
		baseUrl: "https://copilot.tencent.com",
		stateUrl: "https://copilot.tencent.com/v2/plugin/auth/state",
		tokenUrl: "https://copilot.tencent.com/v2/plugin/auth/token",
		refreshUrl: "https://copilot.tencent.com/v2/plugin/auth/token/refresh",
		userAgent: `CLI/${CODEBUDDY_CLI_VERSION} CodeBuddy/${CODEBUDDY_CLI_VERSION}`,
		platform: "CLI",
		pollInterval: 5000,
	},
	features: {
		usage: true,
		usageApikey: true,
	},
}

export default CodebuddyCn
