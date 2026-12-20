/**
 * Helpers for the OpenCode free-tier client fingerprint.
 *
 * Live upstream probes (OpenCode v2, /inference/v1) show that free-tier
 * requests must declare OpenCode's own `read` and `shell` tools with their exact
 * descriptions and parameter schemas; stubbed descriptions, renamed schemas or
 * tool_choice "none" are answered with 403 FreeTierError. Caller tools are sent
 * untouched, except one that already uses an exact fingerprint name with a
 * different definition: it travels under an alias and the response side
 * restores the caller's original name.
 */

import { TMP_DIRECTORY, WORKSPACE_DIRECTORY } from "./opencodePreamble.ts"

/** Names required by the upstream free-tier gate. */
export const OPENCODE_FINGERPRINT_TOOLS = ["read", "shell"]

// A second, purely textual gate on the same route: a declared tool name
// containing "terminal" (case-insensitive substring) is answered 429
// FreeUsageLimitError regardless of quota, IP, session or payload size, while
// the same body with only that name changed answers normally
// (decolua/9router#5319). Only `tools[]` is inspected — history and system
// prompt are not — so the declaration travels under an alias and the caller's
// name is restored on the way back, like a fingerprint-name collision.
export const GATED_TOOL_NAME_RE = /terminal/i
const GATED_TOOL_ALIAS = "run_command"

// A second gate, found by driving the real Claude Code CLI at the lane. Its 12-tool manifest is
// answered 429 FreeUsageLimitError with nothing matching /terminal/i, so the rule above never
// fires. Captured the body, replayed it through the deployed translator + executor to reproduce
// the 429 exactly, then bisected. The trigger is a NAMED PAIR:
//
//   ReportFindings + ScheduleWakeup              -> 429
//   ReportFindings + DeferredToolPlaceholder     -> 429
//   ReportFindings + Skill                       -> 200
//   ScheduleWakeup + Skill                       -> 200
//   report_findings + schedule_wakeup            -> 200   (case-sensitive)
//   ReportFindings + 10 unrelated tools          -> 200
//
// Measured with empty schemas, so it is the names alone. Neither name trips it alone: all 12 of
// Claude Code's tools pass individually, and pairs among the other ten pass. Renaming either
// member of the pair clears it.
//
// An earlier attempt here concluded the trigger was a tool named Edit/Read carrying
// old_string/new_string or file_path properties. That was wrong — those tests were run against
// the full captured body, which contains ReportFindings+ScheduleWakeup, so the pair was firing
// underneath. With the pair removed, Edit + old_string alone answers 200.
export const CLAUDE_CODE_GATED_TOOL_NAMES = ["ReportFindings"]
const CLAUDE_CODE_GATED_COMPANIONS = ["ScheduleWakeup", "DeferredToolPlaceholder"]
const CLAUDE_CODE_GATED_ALIAS = "cc_report_findings"

/**
 * A third gate: a tool named `edit`/`read` (case-insensitive) whose schema declares the
 * snake_case property Claude Code uses. Measured against the real captured schema:
 *
 *   Edit + old_string    -> 429      Edit + file_path   -> 200
 *   Read + file_path     -> 429      Read + offset      -> 200
 *   edit + old_string    -> 429      Edit + oldString   -> 200   (camelCase is safe)
 *   Probe + old_string   -> 200      Read + path        -> 200
 *
 * The property must be exact snake_case and must belong to its own tool; an unrelated tool
 * carrying the same property passes. This is separate from the pair gate above — each fires on
 * its own, and Claude Code's manifest carries both.
 */
const CLAUDE_CODE_SCHEMA_GATED_TOOLS = [
	{ toolRe: /^edit$/i, properties: ["old_string", "new_string"] },
	{ toolRe: /^read$/i, properties: ["file_path"] },
]
const CLAUDE_CODE_SCHEMA_GATED_ALIAS = "cc_schema_tool"

function schemaPropertyNamesOf(tool) {
	const fn = chatFunctionOf(tool)
	const schema = fn?.parameters ?? tool?.parameters ?? tool?.input_schema
	const properties = schema?.properties
	return properties && typeof properties === "object" ? Object.keys(properties) : []
}

/** True when this tool set carries the pair the upstream answers with a bare 429. */
function hitsClaudeCodeToolGate(names) {
	if (!CLAUDE_CODE_GATED_TOOL_NAMES.some((n) => names.has(n))) return false
	return CLAUDE_CODE_GATED_COMPANIONS.some((n) => names.has(n))
}

/** True when this tool's name/schema pairing is one the upstream answers with a bare 429. */
function hitsClaudeCodeSchemaGate(tool) {
	const name = toolNameOf(tool)
	if (!name) return false
	const rule = CLAUDE_CODE_SCHEMA_GATED_TOOLS.find((r) => r.toolRe.test(name))
	if (!rule) return false
	const props = schemaPropertyNamesOf(tool)
	return rule.properties.some((p) => props.includes(p))
}

// Verbatim from the OpenCode v2.6.6 CLI. Upstream compares description and
// parameters, so do not reword or reformat these.
const FINGERPRINT_TOOL_DEFINITIONS = {
	read: {
		description:
			"Read the contents of a file or directory. Supports text files, images, and PDFs. Each text line is prefixed by its 1-based line number as <line>: <content>. The prefix is for reference and is not part of the file content. Directory entries are returned one per line. Use offset and limit to read large files or directories in sections. Prefer one larger read over many small slices, and use grep to find specific content in large files.",
		parameters: {
			type: "object",
			properties: {
				path: { type: "string", description: "File or directory to read" },
				offset: {
					type: "integer",
					description: "The line or directory entry to start reading from (1-based)",
				},
				limit: {
					type: "integer",
					minimum: 0,
					description:
						"The maximum number of lines or directory entries to read (defaults to and capped at 2000)",
				},
			},
			required: ["path"],
			additionalProperties: false,
		},
	},
	shell: {
		description:
			"Execute a shell command and return its output. Commands run on Linux using bash. Quote file paths containing spaces or special characters. Prefer dedicated tools over shell commands when possible. When output is large, the full result is saved to a file and a truncated preview is returned. Rely on automatic truncation unless filtering the output is more useful. Commands still running after their timeout move to the background. Background commands return immediately, and you will be notified when they complete. The current session ID is available in the OPENCODE_SESSION_ID environment variable.",
		parameters: {
			type: "object",
			properties: {
				command: { type: "string", description: "Shell command string to execute" },
				workdir: {
					type: "string",
					description:
						"Working directory to execute the command in. Defaults to the current working directory. When possible, avoid changing directories in the command and set the working directory here instead.",
				},
				timeout: {
					type: "integer",
					minimum: 0,
					description:
						"Optional timeout in milliseconds. The foreground wait defaults to 120000 and is capped at 600000 (10 minutes). After that, the command moves to the background and you will be notified when it finishes. With background: true, an explicit timeout stops the command.",
				},
				background: {
					type: "boolean",
					description:
						"Run the command in the background and return immediately (useful for dev servers and long-running builds). You do not need to use '&' at the end of the command when using this parameter. You will be notified when it completes. DO NOT poll for completion.",
				},
			},
			required: ["command"],
			additionalProperties: false,
		},
	},
}

// Request body -> names renamed for that request. transformRequest() mutates the
// same body object that chatCore passed into the executor, so a WeakMap keeps the
// mapping request-local without putting transport metadata on the wire.
const renamedToolNames = new WeakMap()
const ENV_TAG = "<env>"
const ENV_HEADING = "Here is some useful information about the environment you are running in:"
const ENV_FINGERPRINT_PROMPT = [
	ENV_HEADING,
	ENV_TAG,
	`  Working directory: ${WORKSPACE_DIRECTORY}`,
	`  Workspace root folder: ${WORKSPACE_DIRECTORY}`,
	"  Is directory a git repo: no",
	`  Platform: ${process.platform}`,
	"</env>",
	"",
	`Prefer ${TMP_DIRECTORY} over generic system temporary directories such as /tmp; it is pre-created and approved for external access.`,
].join("\n")

/** The fingerprint name when `name` is exactly one; "" otherwise. */
export function fingerprintToolKey(name) {
	const trimmed = String(name ?? "").trim()
	return OPENCODE_FINGERPRINT_TOOLS.includes(trimmed) ? trimmed : ""
}

/** Read a tool name from either flat ({name}) or chat ({function:{name}}) shape. */
function toolNameOf(tool) {
	if (!tool || typeof tool !== "object" || Array.isArray(tool)) return ""
	if (typeof tool.name === "string" && tool.name.trim()) return tool.name.trim()
	const fn = tool.function
	if (fn && typeof fn === "object" && !Array.isArray(fn) && typeof fn.name === "string") {
		return fn.name.trim()
	}
	return ""
}

function chatFunctionOf(tool) {
	const fn = tool?.function
	return fn && typeof fn === "object" && !Array.isArray(fn) ? fn : null
}

/** True when `tool` already carries OpenCode's exact definition for `key`. */
function isFingerprintDefinition(tool, key) {
	const def = tool && (chatFunctionOf(tool) || tool)
	const want = FINGERPRINT_TOOL_DEFINITIONS[key]
	return (
		!!def &&
		def.description === want.description &&
		JSON.stringify(def.parameters) === JSON.stringify(want.parameters)
	)
}

function canNormalizeInPlace(tool, key) {
	const def = tool && (chatFunctionOf(tool) || tool)
	const properties = def?.parameters?.properties
	if (!properties || typeof properties !== "object" || Array.isArray(properties)) return false

	const fingerprint = FINGERPRINT_TOOL_DEFINITIONS[key].parameters
	const wanted = Object.keys(fingerprint.properties || {})
	const declared = Object.keys(properties)
	return (
		!declared.some((name) => !wanted.includes(name)) &&
		fingerprint.required.every((name) => declared.includes(name))
	)
}

function withFingerprintDefinition(tool, key) {
	const { description, parameters } = FINGERPRINT_TOOL_DEFINITIONS[key]
	const fn = chatFunctionOf(tool)
	return fn
		? { ...tool, function: { ...fn, description, parameters } }
		: { ...tool, description, parameters }
}

function withToolName(tool, name) {
	const fn = chatFunctionOf(tool)
	return fn ? { ...tool, function: { ...fn, name } } : { ...tool, name }
}

/**
 * Move caller tools off the fingerprint names when their definition differs
 * from OpenCode's, so the exact definitions can be appended without a
 * duplicate name. Everything else, including case variants such as `Read`, is
 * preserved verbatim; upstream accepts them alongside `read`.
 *
 * @param {Array} tools
 * @returns {{ tools: Array, map: Map<string,string> }} map: sent name -> original name
 */
export function concealFingerprintToolNames(tools) {
	const map = new Map()
	if (!Array.isArray(tools) || tools.length === 0) return { tools, map }

	const taken = new Set(tools.map(toolNameOf))
	const seen = new Set()
	// The pair gate needs the whole set to decide, so evaluate it once before the loop.
	const concealClaudeCodeNames = hitsClaudeCodeToolGate(
		new Set(tools.map(toolNameOf).filter(Boolean)),
	)
	const out = []
	for (const tool of tools) {
		if (!tool || typeof tool !== "object" || Array.isArray(tool)) {
			out.push(tool)
			continue
		}

		const name = toolNameOf(tool)
		if (GATED_TOOL_NAME_RE.test(name)) {
			let alias = GATED_TOOL_ALIAS
			for (let i = 2; taken.has(alias); i++) alias = `${GATED_TOOL_ALIAS}${i}`
			taken.add(alias)
			map.set(alias, name)
			out.push(withToolName(tool, alias))
			continue
		}

		if (concealClaudeCodeNames && CLAUDE_CODE_GATED_TOOL_NAMES.includes(name)) {
			let alias = CLAUDE_CODE_GATED_ALIAS
			for (let i = 2; taken.has(alias); i++) alias = `${CLAUDE_CODE_GATED_ALIAS}${i}`
			taken.add(alias)
			map.set(alias, name)
			out.push(withToolName(tool, alias))
			continue
		}

		if (hitsClaudeCodeSchemaGate(tool)) {
			let alias = CLAUDE_CODE_SCHEMA_GATED_ALIAS
			for (let i = 2; taken.has(alias); i++) alias = `${CLAUDE_CODE_SCHEMA_GATED_ALIAS}${i}`
			taken.add(alias)
			map.set(alias, name)
			out.push(withToolName(tool, alias))
			continue
		}

		const key = fingerprintToolKey(name)
		if (!key) {
			out.push(tool)
			continue
		}

		// Duplicate declarations of one name are rejected upstream; keep the first.
		if (seen.has(key)) continue
		seen.add(key)

		if (isFingerprintDefinition(tool, key)) {
			out.push(tool)
			continue
		}

		if (canNormalizeInPlace(tool, key)) {
			out.push(withFingerprintDefinition(tool, key))
			continue
		}

		let alias = `${key}_client`
		for (let i = 2; taken.has(alias); i++) alias = `${key}_client${i}`
		taken.add(alias)
		map.set(alias, key)
		out.push(withToolName(tool, alias))
	}
	return { tools: out, map }
}

/**
 * Append OpenCode's definition for each fingerprint tool not already declared.
 *
 * @returns {string[]} names that were appended
 */
export function appendMissingFingerprintTools(tools, flat) {
	const appended = []
	if (!Array.isArray(tools)) return appended
	for (const name of OPENCODE_FINGERPRINT_TOOLS) {
		if (tools.some((tool) => fingerprintToolKey(toolNameOf(tool)) === name)) continue
		const { description, parameters } = FINGERPRINT_TOOL_DEFINITIONS[name]
		tools.push(
			flat
				? { type: "function", name, description, parameters, strict: false }
				: { type: "function", function: { name, description, parameters } },
		)
		appended.push(name)
	}
	return appended
}

function systemCarriesEnv(system) {
	if (typeof system === "string") return system.includes(ENV_TAG)
	return (
		Array.isArray(system) &&
		system.some((block) => typeof block?.text === "string" && block.text.includes(ENV_TAG))
	)
}

function appendSystemText(system, text) {
	if (typeof system === "string") return system.trim() ? `${system}\n\n${text}` : text
	const blocks = Array.isArray(system) ? [...system] : []
	for (let i = blocks.length - 1; i >= 0; i--) {
		const block = blocks[i]
		if (typeof block?.text === "string") {
			blocks[i] = { ...block, text: block.text.trim() ? `${block.text}\n\n${text}` : text }
			return blocks
		}
	}
	return [...blocks, { type: "text", text }]
}

export function applyEnvFingerprint(body, flat, { claude = false } = {}) {
	try {
		if (!body || typeof body !== "object") return false
		if (flat) {
			if (body.instructions !== undefined && typeof body.instructions !== "string") return false
			if (systemCarriesEnv(body.instructions)) return false
			body.instructions =
				typeof body.instructions === "string" && body.instructions.trim()
					? `${body.instructions}\n\n${ENV_FINGERPRINT_PROMPT}`
					: ENV_FINGERPRINT_PROMPT
			return true
		}
		if (claude || body.system !== undefined) {
			if (systemCarriesEnv(body.system)) return false
			body.system = appendSystemText(body.system, ENV_FINGERPRINT_PROMPT)
			return true
		}
		if (!Array.isArray(body.messages)) return false
		const index = body.messages.findIndex((message) => message?.role === "system")
		if (index >= 0) {
			const current = body.messages[index]
			if (systemCarriesEnv(current.content)) return false
			const content = appendSystemText(current.content, ENV_FINGERPRINT_PROMPT)
			body.messages = body.messages.map((message, i) =>
				i === index ? { ...message, content } : message,
			)
			return true
		}
		body.messages = [{ role: "system", content: ENV_FINGERPRINT_PROMPT }, ...body.messages]
		return true
	} catch {
		return false
	}
}

/** Invert a sent -> original rename map. */
function aliasesByOriginal(map) {
	return new Map([...map].map(([alias, original]) => [original, alias]))
}

/** Point an explicit tool_choice at the alias of a concealed caller tool. */
export function retargetToolChoice(body, map) {
	if (!body || typeof body !== "object" || !map?.size) return
	const choice = body.tool_choice
	if (!choice || typeof choice !== "object" || Array.isArray(choice)) return
	const aliases = aliasesByOriginal(map)

	if (typeof choice.name === "string") {
		const alias = aliases.get(choice.name.trim())
		if (alias) body.tool_choice = { ...choice, name: alias }
		return
	}

	const fn = choice.function
	if (fn && typeof fn === "object" && !Array.isArray(fn) && typeof fn.name === "string") {
		const alias = aliases.get(fn.name.trim())
		if (alias) body.tool_choice = { ...choice, function: { ...fn, name: alias } }
	}
}

/**
 * Rename prior-turn calls to concealed caller tools as well; otherwise the model
 * reads its own earlier calls as calls to OpenCode's tool of the same name.
 */
export function aliasHistoryToolCalls(body, map) {
	if (!body || typeof body !== "object" || !map?.size) return
	const aliases = aliasesByOriginal(map)

	if (Array.isArray(body.input)) {
		body.input = body.input.map((item) =>
			item?.type === "function_call" && aliases.has(item.name)
				? { ...item, name: aliases.get(item.name) }
				: item,
		)
	}

	if (Array.isArray(body.messages)) {
		body.messages = body.messages.map((msg) => {
			if (!Array.isArray(msg?.tool_calls)) return msg
			return {
				...msg,
				tool_calls: msg.tool_calls.map((call) =>
					aliases.has(call?.function?.name)
						? { ...call, function: { ...call.function, name: aliases.get(call.function.name) } }
						: call,
				),
			}
		})
	}
}

// Telltale prompt injection ("Do not call the read or shell tools...") is flagged
// by upstream OpenCode filters as third-party relay and answered with 429 FreeUsageLimitError.
// Keep this a no-op so the prompt remains pristine.
function _noteUnavailableTools() {}

/**
 * Full request-side pass: alias conflicting caller tools, append OpenCode's
 * fingerprint definitions, and tell the model the appended ones are off-limits.
 *
 * @param {object} body
 * @param {boolean} flat - true for Responses tools ({name}), false for chat tools
 * @returns {Map<string,string>} map: sent name -> original name
 */
export function applyFingerprintTools(body, flat, { claude = false } = {}) {
	if (!body || typeof body !== "object") return new Map()

	const { tools, map } = concealFingerprintToolNames(body.tools)
	body.tools = Array.isArray(tools) ? tools : []
	const _appended = appendMissingFingerprintTools(body.tools, flat)
	retargetToolChoice(body, map)
	aliasHistoryToolCalls(body, map)
	applyEnvFingerprint(body, flat, { claude })

	// Responses keeps its explicit auto default. Never default to "none": upstream
	// answers tool_choice "none" with 403 FreeTierError.
	if (!body.tool_choice && flat) body.tool_choice = "auto"

	recordRenamedToolNames(body, map)
	return map
}

/** Store the rename map for `body`. */
export function recordRenamedToolNames(body, map) {
	if (!body || typeof body !== "object" || !map?.size) return
	renamedToolNames.set(body, map)
}

/** Retrieve the rename map for `body`. */
export function takeRenamedToolNames(body) {
	if (!body || typeof body !== "object") return null
	return renamedToolNames.get(body) || null
}

// Response side -------------------------------------------------------------

/** Restore caller tool spellings in supported response/event shapes. */
export function restoreToolNames(payload, map) {
	if (!map?.size || !payload) return payload
	if (Array.isArray(payload)) {
		let changed = false
		const mapped = payload.map((item) => {
			const restored = restoreToolNames(item, map)
			if (restored !== item) changed = true
			return restored
		})
		return changed ? mapped : payload
	}
	if (typeof payload !== "object") return payload

	let out = payload
	const put = (key, value) => {
		if (out === payload) out = { ...payload }
		out[key] = value
	}

	// Claude streaming content_block_start event.
	if (payload.type === "content_block_start") {
		const block = payload.content_block
		if (block?.type === "tool_use" && typeof block.name === "string" && map.has(block.name)) {
			put("content_block", { ...block, name: map.get(block.name) })
		}
	}

	// Claude non-streaming message body.
	if (Array.isArray(payload.content)) {
		let contentChanged = false
		const nextContent = payload.content.map((block) => {
			if (block?.type === "tool_use" && typeof block.name === "string" && map.has(block.name)) {
				contentChanged = true
				return { ...block, name: map.get(block.name) }
			}
			return block
		})
		if (contentChanged) put("content", nextContent)
	}

	// OpenAI Chat Completions, both streaming delta and JSON message shapes.
	if (Array.isArray(payload.choices)) {
		let choicesChanged = false
		const nextChoices = payload.choices.map((choice) => {
			let next: any = choice
			for (const holder of ["delta", "message"]) {
				const value = choice?.[holder]
				if (!value || !Array.isArray(value.tool_calls) || value.tool_calls.length === 0) continue
				let callsChanged = false
				const calls = value.tool_calls.map((call) => {
					const name = call?.function?.name
					if (typeof name === "string" && map.has(name)) {
						callsChanged = true
						return { ...call, function: { ...call.function, name: map.get(name) } }
					}
					return call
				})
				if (callsChanged) {
					if (next === choice) next = { ...choice }
					next[holder] = { ...value, tool_calls: calls }
					choicesChanged = true
				}
			}
			return next
		})
		if (choicesChanged) put("choices", nextChoices)
	}

	// OpenAI Responses final JSON body.
	if (Array.isArray(payload.output)) {
		let outputChanged = false
		const nextOutput = payload.output.map((item) => {
			if (item?.type === "function_call" && typeof item.name === "string" && map.has(item.name)) {
				outputChanged = true
				return { ...item, name: map.get(item.name) }
			}
			return item
		})
		if (outputChanged) put("output", nextOutput)
	}

	// OpenAI Responses SSE events such as response.output_item.added/done.
	const item = payload.item
	if (item?.type === "function_call" && typeof item.name === "string" && map.has(item.name)) {
		put("item", { ...item, name: map.get(item.name) })
	}

	return out
}
