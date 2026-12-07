/**
 * CodeBuddy client identity - one source of truth for both lanes.
 *
 * CN and intl are the same product built twice: a Tencent gateway and its
 * WorkBuddy AI twin, same wire shape, different host, different application
 * name. Everything a real client sends that the gateway can check therefore
 * lives here once, and the two lanes differ only in the values that genuinely
 * differ (host, application name, IDE type, versions).
 *
 * Version sources, both read from the vendor's own artefacts rather than npm:
 *  - CN: the standalone CLI (`@tencent-ai/codebuddy-code`) IS the client, so its
 *    npm latest is authoritative. 2.190.0, published 2026-12-07.
 *  - Intl: the client is the WorkBuddy AI desktop app, which bundles its own
 *    pinned CLI. Taking the npm CLI version there would fabricate a pair the
 *    vendor never ships - a desktop build does not run the day's npm release.
 *    Verified from the update feed (workbuddy.ai/v2/update) and the macOS
 *    arm64 package it points at: desktop 5.12.3.45607466, bundled
 *    @tencent-ai/codebuddy-code 2.181.0 (read out of
 *    app.asar.unpacked/node_modules/@genie/agent-harness/cli/package.json).
 *
 * Wire shape confirmed by capturing the real binaries (2026-12-07):
 *  - CN CLI 2.190.0 `codebuddy -p hi` against a local sink;
 *  - intl: the desktop client's chat path, same 42-header set.
 * The two captures differ only in version strings, so one builder serves both.
 */

/** CN: the CLI is the client, so npm latest is the version to advertise. */
export const CODEBUDDY_CN_CLI_VERSION = "2.190.0"

/** Intl: desktop app version the UA reports as `WorkBuddy/<ver>`. */
export const CODEBUDDY_INTL_APP_VERSION = "5.12.3"

/** Intl: CLI pinned inside that desktop build; the UA's `CLI/<ver>` segment. */
export const CODEBUDDY_INTL_CLI_VERSION = "2.181.0"

/** Intl application name, straight out of product.json. */
export const CODEBUDDY_INTL_APP_NAME = "workbuddy-ai"

/**
 * UA the CN CLI sends. Two tokens: the brand token and the product token. A
 * single-token `CLI/<v>` is not a string this client ever emits.
 */
export const CODEBUDDY_CN_UA = `CLI/${CODEBUDDY_CN_CLI_VERSION} CodeBuddy/${CODEBUDDY_CN_CLI_VERSION}`

/**
 * UA the intl client sends on chat: app name and version, then the bundled CLI.
 * The Electron main process uses a different all-lowercase UA on its own
 * side channels (msg-center / conversations); that one never rides a chat call.
 */
export const CODEBUDDY_INTL_UA = `WorkBuddy/${CODEBUDDY_INTL_APP_VERSION} ${CODEBUDDY_INTL_APP_NAME}/${CODEBUDDY_INTL_APP_VERSION} CLI/${CODEBUDDY_INTL_CLI_VERSION}`

/**
 * UA the intl background service uses for OAuth and token refresh: two app-name
 * tokens and the CLI. Refresh does not go out on the chat UA.
 */
export const CODEBUDDY_INTL_SERVICE_UA = `${CODEBUDDY_INTL_APP_NAME}/${CODEBUDDY_INTL_APP_VERSION} ${CODEBUDDY_INTL_APP_NAME}/${CODEBUDDY_INTL_APP_VERSION} CLI/${CODEBUDDY_INTL_CLI_VERSION}`

/**
 * Stainless SDK fingerprint. The client's bundled @anthropic-ai/sdk stamps these
 * on every chat call; the values are the SDK build inside the client, not a
 * guess. Runtime version is the Node the client runs the CLI under.
 */
export const CODEBUDDY_STAINLESS = {
	lang: "js",
	packageVersion: "7.39.0",
	runtime: "node",
	runtimeVersion: "v24.23.0",
	retryCount: "0",
	arch: "x64",
	os: "Linux",
} as const

/**
 * Prompt-cache retention the CLI puts on every chat request that does not name
 * one. `long` is the default (1h); `CODEBUDDY_DISABLE_PROMPT_CACHING_1H` is what
 * flips it to `short` in the client, and it stays pinned for the session.
 */
export const CODEBUDDY_DEFAULT_CACHE_RETENTION = "long"

/** Harness metadata schema version the CLI writes into extra_vars. */
export const CODEBUDDY_HARNESS_SCHEMA_VERSION = 1

/**
 * Build `extra_vars.harnessMetadata`. The CLI writes it as a JSON *string* inside
 * extra_vars, not as a nested object, and the client parses it back out.
 *
 * `stepIndex` advances per tool round-trip inside one conversation request and
 * `previous` chains the prior message id; the first step of a turn is 0 with no
 * `previous`. A retry of the same step reuses the id and does not advance.
 */
export function buildCodebuddyHarnessMetadata({
	cliVersion,
	stepIndex = 0,
	contextWindowId,
	previousMessageId = null,
}: {
	cliVersion: string
	stepIndex?: number
	contextWindowId: string
	previousMessageId?: string | null
}): string {
	const meta: Record<string, unknown> = {
		schemaVersion: CODEBUDDY_HARNESS_SCHEMA_VERSION,
		harnessVersion: cliVersion,
		stepIndex,
		contextWindowId,
		agent: { depth: 0 },
	}
	if (previousMessageId) meta.previous = { conversationMessageId: previousMessageId }
	return JSON.stringify(meta)
}

/**
 * `extra_vars` block the CLI merges into an official chat body. `initiator` is
 * `user` only when the last message is a plain user turn - a trailing tool
 * message means the client is continuing its own tool loop, so the field is
 * omitted rather than guessed.
 */
export function buildCodebuddyExtraVars({
	cliVersion,
	contextWindowId,
	messages,
	stepIndex = 0,
	previousMessageId = null,
}: {
	cliVersion: string
	contextWindowId: string
	messages: Array<{ role?: string }> | undefined
	stepIndex?: number
	previousMessageId?: string | null
}): Record<string, unknown> {
	const extraVars: Record<string, unknown> = {
		harnessMetadata: buildCodebuddyHarnessMetadata({
			cliVersion,
			stepIndex,
			contextWindowId,
			previousMessageId,
		}),
	}
	const last = Array.isArray(messages) && messages.length ? messages[messages.length - 1] : null
	if (last?.role === "user") {
		extraVars.initiator = "user"
		extraVars.interactionType = "prompt"
	}
	return extraVars
}

/** 32 lowercase hex chars, no dashes - the shape the client uses for ids. */
export function codebuddyHexId(bytes: Uint8Array): string {
	return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("")
}
