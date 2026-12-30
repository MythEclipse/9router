// Codex CLI version seen by OpenAI's backend — single source for the Version /
// User-Agent identity headers. Keep in step with the installed CLI: the backend
// gates catalogue entries on `minimal_client_version`, and `openai-codex` ships
// the binary at /usr/lib/openai-codex/bin/codex (`codex --version`).
const CODEX_CLI_VERSION = "0.180.0"
// Levels the Codex wire accepts for every live model. "none" answers 200 but the
// catalogue and the CLI picker both omit it, and "minimal" is a hard 400
// ("'minimal' is not supported with the '<model>' model"), so neither is offered.
const CODEX_THINKING_LEVELS = ["low", "medium", "high", "xhigh", "max"]
// gpt-5.6-terra and newer models carry "ultra" in their catalogue row.
const CODEX_ULTRA_THINKING_LEVELS = [...CODEX_THINKING_LEVELS, "ultra"]
// gpt-6.3-astra (minimal_client_version 0.177.0) adds "persistent".
const CODEX_PERSISTENT_THINKING_LEVELS = [...CODEX_ULTRA_THINKING_LEVELS, "persistent"]

const Codex = {
	id: "codex",
	priority: 30,
	alias: "cx",
	uiAlias: "cx",
	display: {
		name: "OpenAI Codex",
		icon: "code",
		color: "#3B82F6",
		website: "https://chatgpt.com/codex",
		notice: {
			signupUrl: "https://chatgpt.com/codex",
		},
		deprecated: true,
		deprecationNotice: "RISK_NOTICE",
		kindNotice: {
			stt: "Uses the same Codex OAuth connection as chat, not an OpenAI API key. Requires ffmpeg; maximum 25 MiB and 120 seconds. Returns json or text only; language, prompt and timestamps are unsupported. This internal ChatGPT endpoint may change without notice.",
			image:
				"Requires a ChatGPT Plus (or higher) account. Free accounts are not supported for image generation.",
		},
	},
	category: "oauth",
	thinkingConfig: {
		options: ["auto", "none", "low", "medium", "high"],
		defaultMode: "auto",
	},
	transport: {
		baseUrl: "https://chatgpt.com/backend-api/codex/responses",
		format: "openai-responses",
		forceStream: true,
		cliVersion: CODEX_CLI_VERSION,
		headers: {
			originator: "codex_cli_rs",
			"User-Agent": `codex_cli_rs/${CODEX_CLI_VERSION}`,
			version: CODEX_CLI_VERSION,
		},
		usage: {
			url: "https://chatgpt.com/backend-api/wham/usage",
			resetCreditsUrl: "https://chatgpt.com/backend-api/wham/rate-limit-reset-credits",
			resetCreditsConsumeUrl: "https://chatgpt.com/backend-api/wham/rate-limit-reset-credits/consume",
		},
	},
	models: [
		// Live catalogue for ChatGPT accounts, read from
		// GET backend-api/codex/models?client_version=<CODEX_CLI_VERSION>.
		// Everything the backend does not serve answers 400 "The '<id>' model is
		// not supported when using Codex with a ChatGPT account" (subreason
		// model_not_in_accessible_catalog), which the error rules turn into a
		// 30-minute model lock shared by every connection. Re-read that catalogue
		// after an upgrade instead of adding ids back from memory:
		// visibility=list is the picker set, visibility=hide is still servable.
		{
			id: "gpt-6.3-astra",
			name: "GPT-6.3-Astra",
			responsesLite: true,
			thinkingLevels: CODEX_PERSISTENT_THINKING_LEVELS,
		},
		{
			id: "gpt-6.2-sol",
			name: "GPT-6.2-Sol",
			responsesLite: true,
			thinkingLevels: CODEX_ULTRA_THINKING_LEVELS,
		},
		{
			id: "gpt-6.2-astra",
			name: "GPT-6.2-Astra",
			responsesLite: true,
			thinkingLevels: CODEX_ULTRA_THINKING_LEVELS,
		},
		{
			id: "gpt-6.1-sol",
			name: "GPT-6.1-Sol",
			responsesLite: true,
			thinkingLevels: CODEX_ULTRA_THINKING_LEVELS,
		},
		{
			id: "gpt-6.1-terra",
			name: "GPT-6.1-Terra",
			responsesLite: true,
			thinkingLevels: CODEX_ULTRA_THINKING_LEVELS,
		},
		{
			id: "gpt-6-astra",
			name: "GPT-6-Astra",
			responsesLite: true,
			thinkingLevels: CODEX_ULTRA_THINKING_LEVELS,
		},
		{
			id: "gpt-6-sol",
			name: "GPT-6-Sol",
			responsesLite: true,
			thinkingLevels: CODEX_ULTRA_THINKING_LEVELS,
		},
		{
			id: "gpt-6-luna",
			name: "GPT-6-Luna",
			responsesLite: true,
			thinkingLevels: CODEX_THINKING_LEVELS,
		},
		{
			id: "gpt-6-luna[1m]",
			name: "GPT-6-Luna (extended context)",
			upstreamModelId: "gpt-6-luna",
			responsesLite: true,
			thinkingLevels: CODEX_THINKING_LEVELS,
		},
		{
			id: "gpt-5.6-sol",
			name: "GPT-5.6-Sol",
			responsesLite: true,
			thinkingLevels: CODEX_ULTRA_THINKING_LEVELS,
		},
		{
			id: "gpt-5.6-terra",
			name: "GPT-5.6-Terra",
			responsesLite: true,
			thinkingLevels: CODEX_ULTRA_THINKING_LEVELS,
		},
		{
			id: "gpt-5.6-terra[1m]",
			name: "GPT-5.6-Terra (extended context)",
			upstreamModelId: "gpt-5.6-terra",
			responsesLite: true,
			thinkingLevels: CODEX_ULTRA_THINKING_LEVELS,
		},
		{
			id: "gpt-5.6-terra-review",
			name: "GPT-5.6-Terra Review",
			upstreamModelId: "gpt-5.6-terra",
			responsesLite: true,
			thinkingLevels: CODEX_ULTRA_THINKING_LEVELS,
			quotaFamily: "review",
		},
		{
			id: "gpt-5.6-luna",
			name: "GPT-5.6-Luna",
			responsesLite: true,
			thinkingLevels: CODEX_THINKING_LEVELS,
		},
		{
			id: "gpt-5.6-luna[1m]",
			name: "GPT-5.6-Luna (extended context)",
			upstreamModelId: "gpt-5.6-luna",
			responsesLite: true,
			thinkingLevels: CODEX_THINKING_LEVELS,
		},
		{
			id: "gpt-5.6-luna-review",
			name: "GPT-5.6-Luna Review",
			upstreamModelId: "gpt-5.6-luna",
			responsesLite: true,
			thinkingLevels: CODEX_THINKING_LEVELS,
			quotaFamily: "review",
		},
		// visibility=hide upstream: served to the account, absent from the CLI
		// picker. Kept because they answer 200, and the reserve lane is what a
		// depleted account falls back to.
		{
			id: "gpt-reserve",
			name: "GPT-Reserve",
			responsesLite: true,
			thinkingLevels: CODEX_THINKING_LEVELS,
		},
		{
			id: "gpt-reserve[1m]",
			name: "GPT-Reserve (extended context)",
			upstreamModelId: "gpt-reserve",
			responsesLite: true,
			thinkingLevels: CODEX_THINKING_LEVELS,
		},
		// Codex CLI's auto-review virtual model. Unlike the "-review" variants above it is not derived
		// from a base model, so it is forwarded verbatim instead of having "-review" stripped (#1398).
		{
			id: "codex-auto-review",
			name: "Codex Auto Review",
			upstreamModelId: "codex-auto-review",
			responsesLite: true,
			thinkingLevels: CODEX_THINKING_LEVELS,
			quotaFamily: "review",
		},
		{
			id: "gpt-image-2.5",
			name: "GPT Image 2.5",
			capabilities: ["text2img", "edit", "multiImage"],
			params: ["size", "quality", "background", "image_detail", "output_format"],
			kind: "image",
		},
		{
			id: "gpt-image-2.5-flare",
			name: "GPT Image 2.5 Flare",
			capabilities: ["text2img", "edit", "multiImage"],
			params: ["size", "quality", "background", "image_detail", "output_format"],
			kind: "image",
		},
		{
			id: "gpt-image-2.5-sunburst",
			name: "GPT Image 2.5 Sunburst",
			capabilities: ["text2img", "edit", "multiImage"],
			params: ["size", "quality", "background", "image_detail", "output_format"],
			kind: "image",
		},
		{
			id: "gpt-image-2.6-flare",
			name: "GPT Image 2.6 Flare",
			capabilities: ["text2img", "edit", "multiImage"],
			params: ["size", "quality", "background", "image_detail", "output_format"],
			kind: "image",
		},
		{
			id: "gpt-image-2.6-sunburst",
			name: "GPT Image 2.6 Sunburst",
			capabilities: ["text2img", "edit", "multiImage"],
			params: ["size", "quality", "background", "image_detail", "output_format"],
			kind: "image",
		},
		{
			id: "gpt-image-2",
			name: "GPT Image 2",
			capabilities: ["text2img", "edit", "multiImage"],
			params: ["size", "quality", "background", "image_detail", "output_format"],
			kind: "image",
		},
		{
			id: "gpt-image-1.5",
			name: "GPT Image 1.5",
			capabilities: ["text2img", "edit", "multiImage"],
			params: ["size", "quality", "background", "image_detail", "output_format"],
			kind: "image",
		},
		{
			id: "gpt-6-sol-image",
			name: "GPT 6.0 Sol Image",
			capabilities: ["text2img", "edit"],
			params: ["size", "quality", "background", "image_detail", "output_format"],
			kind: "image",
		},
		// gpt-5.5-image / gpt-5.4-image / gpt-5.3-image removed alongside base models.
		{
			id: "transcribe",
			name: "Whisper Transcription",
			kind: "stt",
			params: ["response_format"],
			responseFormats: ["json", "text"],
		},
	],
	serviceKinds: ["llm", "image", "stt"],
	imageConfig: { baseUrl: "https://chatgpt.com/backend-api/codex/images/generations" },
	sttConfig: {
		baseUrl: "https://chatgpt.com/backend-api/transcribe",
		authType: "oauth",
		format: "codex-transcribe",
	},
	oauth: {
		clientId: "app_EMoamEEZ73f0CkXaXp7hrann",
		authorizeUrl: "https://auth.openai.com/oauth/authorize",
		tokenUrl: "https://auth.openai.com/oauth/token",
		scope: "openid profile email offline_access",
		codeChallengeMethod: "S256",
		fixedPort: 1455,
		callbackPath: "/auth/callback",
		extraParams: {
			id_token_add_organizations: "true",
			codex_cli_simplified_flow: "true",
			originator: "codex_cli_rs",
		},
		// Access tokens live ~1h; a 5d lead rotated the refresh token on EVERY call —
		// reuse of a rotated token revokes the whole OpenAI session (account logout).
		refreshLeadMs: 600000,
		refresh: {
			encoding: "form",
			scope: "openid profile email offline_access",
		},
		maxRefreshAgeMs: 691200000,
		trackRefreshAt: true,
	},
	features: {
		usage: true,
	},
}

export default Codex
