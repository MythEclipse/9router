const GeminiCli = {
	id: "gemini-cli",
	priority: 20,
	hasFree: true,
	alias: "gc",
	uiAlias: "gc",
	display: {
		name: "Gemini CLI",
		icon: "terminal",
		color: "#4285F4",
		website: "https://github.com/google-gemini/gemini-cli",
		notice: {
			signupUrl: "https://github.com/google-gemini/gemini-cli",
		},
		deprecated: true,
		deprecationNotice: "RISK_NOTICE",
	},
	category: "free",
	transport: {
		baseUrl: "https://cloudcode-pa.googleapis.com/v1internal",
		format: "gemini-cli",
		// Installed CLI release (@google/gemini-cli@0.71.1, `gemini --version`).
		// Cloud Code Assist gates new models on a minimum client version, and the
		// UA builder below sends it verbatim, so this tracks the published CLI.
		cliVersion: "0.71.1",
		// What the CLI's own @google/genai client sends on X-Goog-Api-Client:
		// LIBRARY_LABEL + " " + LANGUAGE_LABEL_PREFIX + process.version, i.e.
		// google-genai-sdk/<bundled sdk> gl-node/v<node>. 1.30.0 is the SDK the
		// 0.71.1 bundle embeds (SDK_VERSION in bundle/chunk-*.js).
		apiClient: "google-genai-sdk/1.30.0 gl-node/v24.14.0",
		usage: {
			quotaUrl: "https://cloudcode-pa.googleapis.com/v1internal:retrieveUserQuota",
			loadCodeAssistUrl: "https://cloudcode-pa.googleapis.com/v1internal:loadCodeAssist",
		},
		clientId: "681255809395-oo8ft2oprdrnp9e3aqf6av3hmdib135j.apps.googleusercontent.com",
		clientSecret: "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",
	},
	models: [
		{ id: "gemini-3.1-pro-preview", name: "Gemini 3.1 Pro Preview" },
		{ id: "gemini-3-pro-preview", name: "Gemini 3 Pro Preview" },
		{ id: "gemini-3-flash-preview", name: "Gemini 3 Flash Preview" },
		{ id: "gemini-3.1-flash-lite-preview", name: "Gemini 3.1 Flash Lite Preview" },
		{ id: "gemini-2.5-pro", name: "Gemini 2.5 Pro" },
		{ id: "gemini-2.5-flash", name: "Gemini 2.5 Flash" },
		{ id: "gemini-2.5-flash-lite", name: "Gemini 2.5 Flash Lite" },
	],
	oauth: {
		authorizeUrl: "https://accounts.google.com/o/oauth2/v2/auth",
		tokenUrl: "https://oauth2.googleapis.com/token",
		userInfoUrl: "https://www.googleapis.com/oauth2/v1/userinfo",
		scopes: [
			"https://www.googleapis.com/auth/cloud-platform",
			"https://www.googleapis.com/auth/userinfo.email",
			"https://www.googleapis.com/auth/userinfo.profile",
		],
		refresh: {
			encoding: "form",
		},
	},
	features: {
		usage: true,
	},
}

export default GeminiCli
