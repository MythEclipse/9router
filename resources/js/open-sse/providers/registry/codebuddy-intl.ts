// WorkBuddy AI international (workbuddy.ai) — the same product built for the
// international market, so it shares the wire shape in shared/codebuddyIdentity.ts
// and differs only in host, application name and the versions its build pins.
// All OAuth/plugin URLs use the /v2/plugin prefix with platform=ide (CN uses
// platform=CLI).
//
// The identity headers below are the ones the official desktop client puts on
// POST /v2/chat/completions. Chat goes out through the client's bundled CLI
// sub-process, whose env sets CLIENT_INFO_PLATFORM/IDE_TYPE to "WorkBuddy" while
// applicationName still resolves to "workbuddy-ai" from product.json — hence the
// mixed-case UA (`WorkBuddy/<ver> workbuddy-ai/<ver> CLI/<cli>`). The Electron
// main process sends a different, all-lowercase UA on its side channels
// (msg-center / conversations); that one does not belong on chat requests.
//
// Version provenance matters here more than on CN: the client is the desktop
// app, which pins its own CLI. Reading `CLI/<ver>` off npm would fabricate a
// desktop/CLI pair the vendor never ships. Verified 2026-12-07 from
// workbuddy.ai/v2/update (5.12.3.45607466) and the macOS arm64 package it
// serves, whose app.asar.unpacked/.../cli/package.json reports 2.181.0.
import {
	CODEBUDDY_INTL_CLI_VERSION,
	CODEBUDDY_INTL_SERVICE_UA,
	CODEBUDDY_INTL_UA,
	CODEBUDDY_STAINLESS,
} from "@/open-sse/shared/codebuddyIdentity.ts"

const CodebuddyIntl = {
	id: "codebuddy-intl",
	alias: "cbai",
	uiAlias: "cbai",
	hidden: false,
	priority: 90,
	display: {
		name: "CodeBuddy",
		icon: "smart_toy",
		color: "#006EFF",
		website: "https://www.codebuddy.ai",
		notice: {
			signupUrl: "https://www.codebuddy.ai",
		},
	},
	category: "oauth",
	authModes: ["oauth", "apikey"],
	hasOAuth: true,
	transport: {
		// Chat gateway matches installed @tencent-ai/codebuddy-code 2.190.0
		// product.json (`endpoint: "https://www.codebuddy.ai"`).
		baseUrl: "https://www.codebuddy.ai/v2/chat/completions",
		forceStream: true,
		// CodeBuddy intl speaks the same unified OpenAI reasoning_effort shape as CN.
		thinkingFormat: "openai",
		headers: {
			"User-Agent": CODEBUDDY_INTL_UA,
			"X-Product": "SaaS",
			"X-IDE-Type": "CLI",
			"X-IDE-Name": "CLI",
			"X-IDE-Version": CODEBUDDY_INTL_CLI_VERSION,
			"X-Private-Data": "false",
			// The agent-plane block the installed CLI sends on chat requests.
			"X-Agent-Core": "agent-cli",
			"X-Agent-Intent": "craft",
			"X-Agent-Purpose": "conversation",
			"X-Agent-Runtime": "other",
			"X-Agent-Type": "main",
			"X-Feature-Module": "cli_local",
			"X-Domain": "www.codebuddy.ai",
			"x-requested-with": "XMLHttpRequest",
			"x-codebuddy-request": "1",
			// Stainless block the client's bundled SDK stamps on every chat call.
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
			// No `codebuddyHeaders` hook here: executors/codebuddy-intl.ts builds
			// these ids itself, with casing rules the generic hook cannot honour.
		},
		// Intl billing endpoint mirrors CN shape (data.Response.Data.Accounts[]).
		usage: {
			url: "https://www.codebuddy.ai/v2/billing/meter/get-user-resource",
		},
	},
	// Same model lineup exposed by the CN gateway — intl backend is the same catalog.
	models: [
		{ id: "glm-5.2", name: "GLM-5.2" },
		{ id: "glm-5.1", name: "GLM-5.1" },
		{ id: "glm-5.0", name: "GLM-5.0" },
		{ id: "glm-5.0-turbo", name: "GLM-5.0-Turbo" },
		{ id: "glm-5v-turbo", name: "GLM-5v-Turbo" },
		{ id: "glm-4.7", name: "GLM-4.7" },
		{ id: "minimax-m3", name: "MiniMax-M3" },
		{ id: "minimax-m2.7", name: "MiniMax-M2.7" },
		{ id: "kimi-k2.7", name: "Kimi-K2.7-Code" },
		{ id: "kimi-k2.6", name: "Kimi-K2.6" },
		{ id: "kimi-k2.5", name: "Kimi-K2.5" },
		{ id: "hy3-preview", name: "Hy3 Preview" },
		{ id: "deepseek-v4-pro", name: "DeepSeek-V4-Pro" },
		// deepseek-v4-flash replaced server-side by deepseek-v4.1-flash (same
		// catalog as CN; the old endpoint still answers 200 but the list is the contract).
		{ id: "deepseek-v4.1-flash", name: "DeepSeek-V4.1-Flash" },
		{ id: "deepseek-v4.1-flash-sg", name: "DeepSeek-V4.1-Flash (SG)" },
		{ id: "deepseek-v3-2-volc", name: "DeepSeek-V3.2" },
	],
	oauth: {
		baseUrl: "https://www.codebuddy.ai",
		stateUrl: "https://www.codebuddy.ai/v2/plugin/auth/state",
		tokenUrl: "https://www.codebuddy.ai/v2/plugin/auth/token",
		refreshUrl: "https://www.codebuddy.ai/v2/plugin/auth/token/refresh",
		// Refresh goes out from the desktop background service, which uses the
		// two-app-name form rather than the chat UA.
		userAgent: CODEBUDDY_INTL_SERVICE_UA,
		platform: "ide",
		pollInterval: 5000,
	},
	features: {
		usage: true,
		usageApikey: true,
	},
}

export default CodebuddyIntl
