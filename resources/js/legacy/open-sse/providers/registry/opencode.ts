import { OPENCODE_CLIENT, OPENCODE_UA } from "../../config/opencodeIdentity.ts"

const Opencode = {
	id: "opencode",
	priority: 40,
	hasFree: true,
	alias: "oc",
	uiAlias: "oc",
	aliases: ["oc1"],
	display: {
		name: "OpenCode Free",
		icon: "terminal",
		color: "#E87040",
		textIcon: "OC",
	},
	category: "free",
	noAuth: true,
	transport: {
		baseUrl: "https://opencode.ai",
		timeoutMs: 45000,
		headers: {
			"x-opencode-client": OPENCODE_CLIENT,
		},
		forceStream: true,
		noAuth: true,
		retry: {
			429: { attempts: 0, delayMs: 0 },
			502: { attempts: 0, delayMs: 0 },
			503: { attempts: 0, delayMs: 0 },
			504: { attempts: 0, delayMs: 0 },
			// Transport failures (wreq-js "broken pipe" on a dropped keep-alive or
			// proxy tunnel) never reached the model, so replay them on a fresh
			// session even though HTTP 502/429 responses are not retried.
			network: { attempts: 2, delayMs: 1000 },
		},
		// Zen reasoning models reject multi-turn history whose assistant messages
		// carry no reasoning_content (400 missing_required_parameter), and the
		// response pipeline strips the field before it reaches the client, so the
		// echo can never come from the client. Inject a placeholder instead.
		reasoningInject: {
			scope: "all",
		},
		quirks: {
			forceAutoToolChoiceModels: [],
			// The free lane's MiMo route (OpenRouter-backed) streams thinking as
			// `reasoning` + `reasoning_details[]`, not reasoning_content. stream.js lifts
			// the alias into reasoning_content for OpenAI-shaped clients; every other
			// model on the lane already emits reasoning_content, so the lift is a no-op.
			reasoningAliasFields: true,
		},
	},
	models: [
		// The live catalogue is authoritative, not the id suffix: `big-pickle` is
		// free tier too (cost.text 0/0) without saying "-free", while ids like
		// `glm-5.3-flash-free`, `mimo-v2.5-free`, `deepseek-v4-flash-free` and
		// `union-alpha` are gone from GET /inference/openai/v1/models (109 ids,
		// 2026-12-01) with no `-disabled` sibling, so they are retired rather than
		// plan-gated. Free = `cost.text.input.price === 0 && output.price === 0`.
		{ id: "beam-free", name: "Beam Free", isFree: true },
		{ id: "big-pickle", name: "Big Pickle", isFree: true },
		{ id: "deepseek-v4.1-flash-free", name: "DeepSeek V4.1 Flash 1214 Free", isFree: true },
		{ id: "flint-40b-free", name: "Flint 40B Free", isFree: true },
		{ id: "hy4-flash-free", name: "Hy4 flash Free", isFree: true },
		{ id: "iceman-free", name: "Iceman Free", isFree: true },
		{ id: "mimo-v2.6-flash-free", name: "MiMo-V2.6-Flash Free", isFree: true },
		{ id: "nemotron-3.5-lightning-free", name: "Nemotron 3.5 Lightning Free", isFree: true },
		{ id: "nemotron-3.5-super-vl-free", name: "Nemotron 3.5 Super VL Free", isFree: true },
		{ id: "seaglass-alpha-free", name: "Seaglass Alpha Free", isFree: true },
		// jev-1.13-free intentionally has no chat route: the catalogue declares its
		// only api as `systemone` (/inference/systemone/v1), a decision payload lane
		// rather than chat. Listing it as a chat model only produces an unwinnable
		// 400 loop in the fallback. It is reachable through serviceKinds instead.
	],
	serviceKinds: ["llm", "systemone"],
	systemoneConfig: {
		// The catalogue puts this on /inference/systemone/v1, and the CLI sends its
		// own client id - `desktop` contradicts a UA that ends in "/cli".
		baseUrl: "https://opencode.ai/inference/systemone/v1",
		headers: {
			"x-opencode-client": OPENCODE_CLIENT,
			"User-Agent": OPENCODE_UA,
		},
	},
	modelsFetcher: { url: "https://opencode.ai/inference/v1/models", type: "opencode-free" },
	passthroughModels: true,
}

export default Opencode
