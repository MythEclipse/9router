const Commandcode = {
	id: "commandcode",
	priority: 100,
	alias: "commandcode",
	aliases: ["cmc"],
	uiAlias: "cmc",
	display: {
		name: "Command Code",
		icon: "smart_toy",
		color: "#000000",
		textIcon: "CC",
		website: "https://commandcode.ai",
		notice: {
			text:
				"Use your CommandCode CLI API key (starts with user_...) from ~/.commandcode/auth.json or commandcode.ai/studio.",
			apiKeyUrl: "https://commandcode.ai/studio",
		},
	},
	category: "apikey",
	transport: {
		baseUrl: "https://api.commandcode.ai/alpha/generate",
		format: "commandcode",
		forceStream: true,
		// CommandCode thinking models (e.g. reflection/beam:free) reject multi-turn
		// history whose assistant messages carry no reasoning_content (400
		// "Missing required parameter: 'messages[N].reasoning_content'"). Clients in
		// OpenAI format don't send it, and the response pipeline strips it before it
		// reaches the client, so the echo can never come from the client. Inject a
		// placeholder instead — same contract as the opencode zen free lane.
		reasoningInject: {
			scope: "all",
		},
		// Static identity headers of command-code@1.100.3 buildCommandAuthHeaders().
		// Header set verified against the published bundle (dist/cli.mjs: pb="cli"
		// is the User-Agent, mb.CLI_VERSION feeds x-command-code-version).
		// x-project-slug and x-session-id are dynamic — see shared/commandCodeHeaders.ts.
		headers: {
			"User-Agent": "cli",
			"x-command-code-version": "1.100.3",
			"x-cli-environment": "production",
			"x-cli-surface": "cli",
			"x-taste-learning": "false",
		},
	},
	models: [
		{ id: "deepseek/deepseek-v4-pro", name: "DeepSeek V4 Pro" },
		{ id: "deepseek/deepseek-v4-flash", name: "DeepSeek V4 Flash" },
		{ id: "moonshotai/Kimi-K3.1-Pro", name: "Kimi K3.1 Pro" },
		{ id: "moonshotai/Kimi-K2.7-Code", name: "Kimi K2.7 Code" },
		{ id: "moonshotai/Kimi-K2.7-Code-Highspeed", name: "Kimi K2.7 Code HighSpeed" },
		{ id: "moonshotai/Kimi-K2.6", name: "Kimi K2.6" },
		{ id: "moonshotai/Kimi-K2.5", name: "Kimi K2.5" },
		{ id: "zai-org/GLM-5.2", name: "GLM 5.2" },
		{ id: "zai-org/GLM-5.2-Fast", name: "GLM 5.2 Fast" },
		{ id: "zai-org/GLM-5.1", name: "GLM 5.1" },
		{ id: "zai-org/GLM-5", name: "GLM 5" },
		{ id: "MiniMaxAI/MiniMax-M3", name: "MiniMax M3" },
		{ id: "MiniMaxAI/MiniMax-M2.7", name: "MiniMax M2.7" },
		{ id: "MiniMaxAI/MiniMax-M2.5", name: "MiniMax M2.5" },
		{ id: "xiaomi/mimo-v2.5-pro", name: "MiMo V2.5 Pro" },
		{ id: "xiaomi/mimo-v2.5", name: "MiMo V2.5" },
		{ id: "Qwen/Qwen3.6-Max-Preview", name: "Qwen 3.6 Max Preview" },
		{ id: "Qwen/Qwen3.6-Plus", name: "Qwen 3.6 Plus" },
		{ id: "Qwen/Qwen3.7-Max", name: "Qwen 3.7 Max" },
		{ id: "Qwen/Qwen3.7-Plus", name: "Qwen 3.7 Plus" },
		{ id: "stepfun/Step-3.7-Flash", name: "Step 3.7 Flash" },
		{ id: "stepfun/Step-3.5-Flash", name: "Step 3.5 Flash" },
		{ id: "nvidia/nemotron-3-ultra-550b-a55b", name: "Nemotron 3 Ultra" },
		{ id: "google/gemini-4-carbon", name: "Gemini 4 Carbon" },
		{ id: "claude-fable-5-2", name: "Claude Fable 5.2" },
	],
	// The list above is the CLI's own default set, not the account's whole
	// catalogue: a subscriber can route any id the upstream accepts.
	passthroughModels: true,
	features: {
		usage: true,
		usageApikey: true,
	},
}

export default Commandcode
