/**
 * Declarative bridge between a client's tool vocabulary and OpenCode's.
 *
 * ## Why this exists
 *
 * The free lane answers 429 for two caller-specific tool shapes (see the gate rules in
 * `opencodeFingerprint.ts`). The current fix is to keep the caller's tool definitions and rename
 * only the offending names, restoring them on the way back. That works, and it is what runs in
 * production.
 *
 * It has one cost: the request carries the caller's vocabulary *plus* OpenCode's manifest, so a
 * Claude Code request ships 24 tools where 12 would do. This module explores the alternative —
 * send OpenCode's own vocabulary and translate back — and exists so the trade-off can be
 * measured instead of argued about.
 *
 * ## The measurement that shaped the design
 *
 * Sent OpenCode's own `read` schema and asked for a file: the model answered
 * `read({"path": "/tmp/ccprobe/target.txt"})`. Sent Claude Code's `Read` schema for the same
 * task: the model answered with `file_path`. So the model fills whichever property names it was
 * shown. Renaming a tool without remapping its arguments therefore produces a call that is
 * valid on the wire and dead on the client — `Read` would look for `file_path` and find `path`.
 *
 * That is why every mapping here carries an explicit argument table, and why the table is
 * conservative: a tool is only listed when its arguments map without losing information the
 * client needs to execute the call.
 *
 * ## Lossiness is recorded, not hidden
 *
 * Claude Code's `Bash` carries `description` and `dangerouslyDisableSandbox`; OpenCode's `shell`
 * has neither. Converting `Bash` would drop them, so a call could execute with different
 * semantics than the model intended. Such tools are marked `lossy` and are NOT converted by
 * default — `planVocabulary` skips them unless the caller explicitly opts in.
 */

/** One caller tool and how it maps onto OpenCode's vocabulary. */
export interface ToolMapping {
	/** The caller's spelling, e.g. "Read". Matched case-insensitively. */
	callerTool: string
	/** OpenCode's spelling, e.g. "read". */
	opencodeTool: string
	/**
	 * caller argument name -> OpenCode argument name. Arguments absent from this map have no
	 * OpenCode counterpart and are dropped, which is what makes a mapping lossy.
	 */
	args: Record<string, string>
	/**
	 * True when the caller tool carries arguments OpenCode's tool cannot express. Converting it
	 * changes what the model can ask for, so it is skipped unless explicitly enabled.
	 */
	lossy?: boolean
}

/**
 * The table. Deliberately small: only tools whose arguments survive the round trip intact.
 *
 * Sources, all captured rather than assumed — Claude Code v2.1.337 request body, Hermes'
 * 37-tool manifest, and the OpenCode harness loaded by `opencodeAgentHarness.ts`.
 */
export const TOOL_VOCABULARY: readonly ToolMapping[] = [
	// Claude Code -> OpenCode. `Read`/`Edit`/`Write` differ only in argument spelling.
	{
		callerTool: "Read",
		opencodeTool: "read",
		args: { file_path: "path", offset: "offset", limit: "limit" },
	},
	{
		callerTool: "Write",
		opencodeTool: "write",
		args: { file_path: "path", content: "content" },
	},
	{
		callerTool: "Edit",
		opencodeTool: "edit",
		args: {
			file_path: "path",
			old_string: "oldString",
			new_string: "newString",
			replace_all: "replaceAll",
		},
	},
	{
		// `description` and `dangerouslyDisableSandbox` have no OpenCode equivalent.
		callerTool: "Bash",
		opencodeTool: "shell",
		args: { command: "command", timeout: "timeout", run_in_background: "background" },
		lossy: true,
	},

	// Hermes -> OpenCode. `read_file`/`write_file` already use OpenCode's argument names.
	{
		callerTool: "read_file",
		opencodeTool: "read",
		args: { path: "path", offset: "offset", limit: "limit" },
	},
	{ callerTool: "write_file", opencodeTool: "write", args: { path: "path", content: "content" } },
	{
		callerTool: "patch",
		opencodeTool: "edit",
		args: {
			path: "path",
			old_string: "oldString",
			new_string: "newString",
			replace_all: "replaceAll",
		},
	},
	{
		// Hermes' terminal also carries pty/notify/heartbeat/persist_on_release.
		callerTool: "terminal",
		opencodeTool: "shell",
		args: { command: "command", workdir: "workdir", timeout: "timeout", background: "background" },
		lossy: true,
	},
	{
		// `file_glob`/`output_mode`/`context` have no OpenCode grep equivalent.
		callerTool: "search_files",
		opencodeTool: "grep",
		args: { pattern: "pattern", path: "path", limit: "limit" },
		lossy: true,
	},
	{ callerTool: "web_search", opencodeTool: "websearch", args: { query: "query" } },
	{ callerTool: "execute_code", opencodeTool: "execute", args: { code: "code" } },
	{ callerTool: "clarify", opencodeTool: "question", args: { questions: "questions" } },
]

/** What a conversion would do, without doing it. */
export interface VocabularyPlan {
	/** caller tool name -> mapping that will be applied. */
	convert: Map<string, ToolMapping>
	/** Tools left untouched, with the reason. */
	skip: Array<{ tool: string; reason: "no-mapping" | "lossy" | "collision" }>
}

/**
 * Decide which tools can be converted for this manifest.
 *
 * A tool is skipped when it has no mapping, or when its mapping is lossy and `allowLossy` is not
 * set.
 *
 * A tool is NOT skipped merely because OpenCode's harness also declares the target name: the
 * harness manifest is appended by `applyFingerprintTools` on every request, so `read`/`write`/
 * `edit` are always present, and treating that as a collision would disable every conversion.
 * The collision that matters is against a name the CALLER declared — that is the case where two
 * distinct tools would end up sharing one name and the model could not tell them apart.
 */
export function planVocabulary(
	toolNames: readonly string[],
	{ allowLossy = false }: { allowLossy?: boolean } = {},
): VocabularyPlan {
	const plan: VocabularyPlan = { convert: new Map(), skip: [] }

	for (const name of toolNames) {
		const mapping = TOOL_VOCABULARY.find((m) => m.callerTool.toLowerCase() === name.toLowerCase())
		if (!mapping) {
			plan.skip.push({ tool: name, reason: "no-mapping" })
			continue
		}
		if (mapping.lossy && !allowLossy) {
			plan.skip.push({ tool: name, reason: "lossy" })
			continue
		}
		// The caller itself declares the OpenCode name under a DIFFERENT tool. The comparison is
		// case-sensitive on purpose: `Read` converting to `read` is the whole point, so a
		// lowercased set would make every tool collide with itself.
		if (toolNames.some((other) => other !== name && other === mapping.opencodeTool)) {
			plan.skip.push({ tool: name, reason: "collision" })
			continue
		}
		plan.convert.set(name, mapping)
	}
	return plan
}

/** Reverse of a mapping's argument table: OpenCode argument -> caller argument. */
export function reverseArgs(mapping: ToolMapping): Record<string, string> {
	const out: Record<string, string> = {}
	for (const [caller, opencode] of Object.entries(mapping.args)) out[opencode] = caller
	return out
}

/**
 * Rewrite one tool call's arguments from OpenCode spelling back to the caller's.
 *
 * Returns the input unchanged on any parse failure. A remap that cannot be performed exactly is
 * worse than no remap: the call would reach the client with argument names it does not read, and
 * the failure would look like the model's fault.
 *
 * Arguments the caller's schema does not declare are dropped, since the client would ignore them
 * anyway and keeping them makes the call look malformed.
 */
export function remapArguments(
	rawArgs: unknown,
	mapping: ToolMapping,
): { value: unknown; ok: boolean; dropped: string[] } {
	if (typeof rawArgs !== "string" || rawArgs.trim() === "") {
		return { value: rawArgs, ok: false, dropped: [] }
	}

	let parsed: unknown
	try {
		parsed = JSON.parse(rawArgs)
	} catch {
		return { value: rawArgs, ok: false, dropped: [] }
	}
	if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
		return { value: rawArgs, ok: false, dropped: [] }
	}

	const reverse = reverseArgs(mapping)
	const out: Record<string, unknown> = {}
	const dropped: string[] = []
	for (const [key, value] of Object.entries(parsed as Record<string, unknown>)) {
		const callerKey = reverse[key]
		if (callerKey) {
			out[callerKey] = value
			continue
		}
		// Keep arguments the mapping never touched only if they were already in caller spelling.
		// Anything else is OpenCode-only and meaningless to the client.
		if (Object.hasOwn(mapping.args, key)) {
			out[key] = value
			continue
		}
		dropped.push(key)
	}

	return { value: JSON.stringify(out), ok: true, dropped }
}
