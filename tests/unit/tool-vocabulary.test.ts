// The vocabulary bridge, and the measurement that justifies its shape.
//
// Sent OpenCode's own `read` schema and asked the model to read a file: it answered
// `read({"path": "..."})`. Sent Claude Code's `Read` schema for the same task: `file_path`.
// The model fills whichever property names it was shown, so a name-only conversion produces a
// call that is valid on the wire and dead on the client. Hence the explicit argument tables.
import { describe, expect, it } from "vitest"
import {
	planVocabulary,
	remapArguments,
	reverseArgs,
	TOOL_VOCABULARY,
} from "../../apps/web/open-sse/utils/toolVocabulary.ts"

describe("planVocabulary", () => {
	it("converts Claude Code's Read/Write/Edit onto OpenCode's tools", () => {
		const plan = planVocabulary(["Read", "Write", "Edit"])
		expect([...plan.convert.keys()].sort()).toEqual(["Edit", "Read", "Write"])
		expect(plan.convert.get("Read")?.opencodeTool).toBe("read")
		expect(plan.convert.get("Write")?.opencodeTool).toBe("write")
		expect(plan.convert.get("Edit")?.opencodeTool).toBe("edit")
	})

	it("converts Hermes' read_file/write_file/patch", () => {
		const plan = planVocabulary(["read_file", "write_file", "patch"])
		expect([...plan.convert.keys()].sort()).toEqual(["patch", "read_file", "write_file"])
	})

	// Measured cost: Bash carries description + dangerouslyDisableSandbox, which OpenCode's
	// shell cannot express. Converting it would silently change what the model can ask for.
	it("skips lossy tools by default", () => {
		const plan = planVocabulary(["Bash", "terminal", "search_files"])
		expect(plan.convert.size).toBe(0)
		for (const tool of ["Bash", "terminal", "search_files"]) {
			expect(plan.skip.find((s) => s.tool === tool)?.reason).toBe("lossy")
		}
	})

	it("converts lossy tools when explicitly allowed", () => {
		const plan = planVocabulary(["Bash"], { allowLossy: true })
		expect(plan.convert.get("Bash")?.opencodeTool).toBe("shell")
	})

	it("leaves tools with no OpenCode counterpart alone", () => {
		const plan = planVocabulary(["computer_use", "cronjob_manage", "ReportFindings"])
		expect(plan.convert.size).toBe(0)
		for (const entry of plan.skip) expect(entry.reason).toBe("no-mapping")
	})

	// The harness manifest is appended on every request, so `read`/`write`/`edit` are always
	// present; that must NOT count as a collision or every conversion would be disabled.
	// The collision that matters is a name the caller itself declared.
	it("skips a conversion that would collide with a name the caller declared", () => {
		const plan = planVocabulary(["Read", "read"])
		expect(plan.convert.has("Read")).toBe(false)
		expect(plan.skip.find((s) => s.tool === "Read")?.reason).toBe("collision")
	})

	it("does not treat the harness manifest as a collision", () => {
		// No caller-declared `read`, so `Read` converts even though the harness has `read`.
		const plan = planVocabulary(["Read", "Write", "Edit"])
		expect(plan.convert.size).toBe(3)
	})

	it("matches the caller tool name case-insensitively", () => {
		// The table is keyed case-insensitively, so any casing of a mapped caller tool converts.
		for (const spelling of ["Read", "read", "READ"]) {
			expect(planVocabulary([spelling]).convert.size, spelling).toBe(1)
		}
		// But an unmapped name stays unmapped regardless of casing.
		expect(planVocabulary(["computer_use"]).convert.size).toBe(0)
	})
})

describe("remapArguments", () => {
	const readMapping = TOOL_VOCABULARY.find((m) => m.callerTool === "Read")
	if (!readMapping) throw new Error("Read mapping missing")
	const editMapping = TOOL_VOCABULARY.find((m) => m.callerTool === "Edit")
	if (!editMapping) throw new Error("Edit mapping missing")

	// The exact shape the model produced when shown OpenCode's read schema.
	it("turns the call the model actually made into one the client can execute", () => {
		const result = remapArguments('{"path":"/tmp/ccprobe/target.txt"}', readMapping)
		expect(result.ok).toBe(true)
		expect(JSON.parse(String(result.value))).toEqual({ file_path: "/tmp/ccprobe/target.txt" })
		expect(result.dropped).toEqual([])
	})

	it("remaps Edit's camelCase arguments to Claude Code's snake_case", () => {
		const raw = JSON.stringify({ path: "/a.txt", oldString: "x", newString: "y", replaceAll: true })
		const result = remapArguments(raw, editMapping)
		expect(result.ok).toBe(true)
		expect(JSON.parse(String(result.value))).toEqual({
			file_path: "/a.txt",
			old_string: "x",
			new_string: "y",
			replace_all: true,
		})
	})

	it("keeps arguments that are already in caller spelling", () => {
		const result = remapArguments('{"file_path":"/a.txt","offset":10}', readMapping)
		expect(JSON.parse(String(result.value))).toEqual({ file_path: "/a.txt", offset: 10 })
	})

	it("drops OpenCode-only arguments and reports them", () => {
		const result = remapArguments('{"path":"/a.txt","pages":"1-5"}', readMapping)
		expect(JSON.parse(String(result.value))).toEqual({ file_path: "/a.txt" })
		expect(result.dropped).toEqual(["pages"])
	})

	// Fail-open: a mangled call is worse than an untouched one.
	it("returns unparseable input unchanged", () => {
		for (const raw of ["", "not json", '{"path":', "[1,2,3]", '"just a string"']) {
			const result = remapArguments(raw, readMapping)
			expect(result.ok).toBe(false)
			expect(result.value).toBe(raw)
		}
	})

	it("returns non-string input unchanged", () => {
		const obj = { path: "/a.txt" }
		const result = remapArguments(obj, readMapping)
		expect(result.ok).toBe(false)
		expect(result.value).toBe(obj)
	})

	it("reverseArgs inverts the table exactly", () => {
		expect(reverseArgs(readMapping)).toEqual({ path: "file_path", offset: "offset", limit: "limit" })
	})
})

describe("the table itself", () => {
	it("never maps two caller tools onto the same OpenCode tool with different args", () => {
		// Several caller tools legitimately share one OpenCode tool (Read, read_file -> read), so
		// the invariant is that each caller name appears once.
		const seen = new Set<string>()
		for (const mapping of TOOL_VOCABULARY) {
			expect(seen.has(mapping.callerTool)).toBe(false)
			seen.add(mapping.callerTool)
		}
	})

	it("only names OpenCode tools that the harness actually declares", async () => {
		const { loadAgentHarness } = await import("../../apps/web/open-sse/utils/opencodeAgentHarness.ts")
		const harness = await loadAgentHarness()
		const tools = (harness?.tools ?? []) as Array<{ function?: { name?: string }; name?: string }>
		const declared = new Set(tools.map((t) => t.function?.name ?? t.name))
		for (const mapping of TOOL_VOCABULARY) {
			expect(declared.has(mapping.opencodeTool)).toBe(true)
		}
	})

	it("declares every argument target as a real OpenCode property", async () => {
		const { loadAgentHarness } = await import("../../apps/web/open-sse/utils/opencodeAgentHarness.ts")
		const harness = await loadAgentHarness()
		const tools = (harness?.tools ?? []) as Array<{
			function?: { name?: string; parameters?: { properties?: Record<string, unknown> } }
			name?: string
			parameters?: { properties?: Record<string, unknown> }
		}>
		const propsOf = (name: string): string[] => {
			const tool = tools.find((t) => (t.function?.name ?? t.name) === name)
			const schema = tool?.function?.parameters ?? tool?.parameters ?? {}
			return Object.keys(schema.properties ?? {})
		}
		for (const mapping of TOOL_VOCABULARY) {
			const props = propsOf(mapping.opencodeTool)
			for (const target of Object.values(mapping.args)) {
				expect(props, `${mapping.callerTool} -> ${mapping.opencodeTool}.${target}`).toContain(target)
			}
		}
	})
})
