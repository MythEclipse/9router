// Claude Code's tool manifest trips a gate on the opencode free lane.
//
// Captured from the real CLI (v2.1.337) through a logging proxy, replayed through the deployed
// translator + executor to reproduce the 429 exactly, then bisected against the live lane. The
// trigger is a NAMED PAIR, and the measurements are:
//
//   ReportFindings + ScheduleWakeup            -> 429
//   ReportFindings + DeferredToolPlaceholder   -> 429
//   ReportFindings + Skill                     -> 200
//   ScheduleWakeup + Skill                     -> 200
//   report_findings + schedule_wakeup          -> 200   (case-sensitive)
//   ReportFindings + 10 unrelated tools        -> 200
//
// Empty schemas throughout, so it is the names alone. All 12 of Claude Code's tools pass
// individually and every other pair passes, so neither name is enough on its own.
//
// These tests pin the decision in both directions: too narrow leaves Claude Code broken, too
// wide rewrites manifests that work.
import { describe, expect, it } from "vitest"
import { concealFingerprintToolNames } from "../../apps/web/open-sse/utils/opencodeFingerprint.ts"

type ToolEntry = {
	type: string
	function: { name: string; description: string; parameters: unknown }
}
type ConcealResult = { tools: ToolEntry[]; map: Map<string, string> }

const tool = (name: string) => ({
	type: "function",
	function: { name, description: `${name} tool`, parameters: { type: "object", properties: {} } },
})

const names = (result: ConcealResult): string[] => result.tools.map((t) => t.function.name)

// The 12 tools Claude Code actually sends.
const CLAUDE_CODE_TOOLS = [
	"Agent",
	"Bash",
	"Edit",
	"ListAgents",
	"Read",
	"ReportFindings",
	"ScheduleWakeup",
	"Skill",
	"ToolSearch",
	"Workflow",
	"DeferredToolPlaceholder",
	"Write",
]

describe("Claude Code pair gate", () => {
	it("conceals ReportFindings in the manifest Claude Code actually sends", () => {
		const result = concealFingerprintToolNames(CLAUDE_CODE_TOOLS.map(tool))
		const out = names(result)
		expect(out).not.toContain("ReportFindings")
		expect(out).toContain("cc_report_findings")
		expect(result.map.get("cc_report_findings")).toBe("ReportFindings")
	})

	it("leaves every other Claude Code tool name alone", () => {
		const result = concealFingerprintToolNames(CLAUDE_CODE_TOOLS.map(tool))
		const out = names(result)
		for (const name of CLAUDE_CODE_TOOLS.filter((n) => n !== "ReportFindings")) {
			expect(out).toContain(name)
		}
		expect(out).toHaveLength(CLAUDE_CODE_TOOLS.length)
		expect(result.map.size).toBe(1)
	})

	// Neither name is enough alone — measured, each of the 12 passes by itself.
	it("does not conceal ReportFindings without a companion", () => {
		const result = concealFingerprintToolNames([tool("ReportFindings"), tool("Skill"), tool("Bash")])
		expect(names(result)).toContain("ReportFindings")
		expect(result.map.size).toBe(0)
	})

	it("does not conceal a companion without ReportFindings", () => {
		const result = concealFingerprintToolNames([
			tool("ScheduleWakeup"),
			tool("DeferredToolPlaceholder"),
		])
		expect(names(result)).toEqual(["ScheduleWakeup", "DeferredToolPlaceholder"])
		expect(result.map.size).toBe(0)
	})

	it("conceals when ReportFindings pairs with either companion", () => {
		for (const companion of ["ScheduleWakeup", "DeferredToolPlaceholder"]) {
			const result = concealFingerprintToolNames([tool("ReportFindings"), tool(companion)])
			expect(names(result)).toContain("cc_report_findings")
			expect(names(result)).toContain(companion)
		}
	})

	// Ten unrelated tools are not a substitute for a companion — measured, that set passes.
	it("does not treat unrelated tools as companions", () => {
		const unrelated = Array.from({ length: 10 }, (_, i) => tool(`synth_${i}`))
		const result = concealFingerprintToolNames([tool("ReportFindings"), ...unrelated])
		expect(names(result)).toContain("ReportFindings")
		expect(result.map.size).toBe(0)
	})

	// The match is case-sensitive: the lowercased pair answers 200, so rewriting it would be a
	// needless change to a manifest that works.
	it("does not conceal a lowercased pair", () => {
		const result = concealFingerprintToolNames([tool("report_findings"), tool("schedule_wakeup")])
		expect(result.map.size).toBe(0)
	})

	it("keeps the alias unique when the caller already declares it", () => {
		const result = concealFingerprintToolNames([
			tool("cc_report_findings"),
			tool("ReportFindings"),
			tool("ScheduleWakeup"),
		])
		const out = names(result)
		expect(new Set(out).size).toBe(out.length)
		expect(result.map.get("cc_report_findings2")).toBe("ReportFindings")
	})

	// The regression that cost a deployment: an earlier rule also rewrote tools named Edit/Read
	// carrying old_string/file_path. Measured with the pair absent, those answer 200, so
	// rewriting them is wrong.
	it("does not conceal Edit or Read on their own", () => {
		const result = concealFingerprintToolNames([tool("Edit"), tool("Read")])
		expect(names(result)).toEqual(["Edit", "Read"])
		expect(result.map.size).toBe(0)
	})
})

describe("Claude Code schema gate", () => {
	const withProps = (name: string, props: string[]) => ({
		type: "function",
		function: {
			name,
			description: `${name} tool`,
			parameters: {
				type: "object",
				properties: Object.fromEntries(props.map((p) => [p, { type: "string" }])),
			},
		},
	})

	// Measured with the pair absent, so these fire on their own:
	//   Edit + old_string -> 429, Edit + file_path -> 200
	//   Read + file_path  -> 429, Read + offset    -> 200
	it("conceals Edit carrying old_string or new_string", () => {
		for (const prop of ["old_string", "new_string"]) {
			const result = concealFingerprintToolNames([withProps("Edit", [prop])])
			expect(names(result)).not.toContain("Edit")
			expect(result.map.size).toBe(1)
		}
	})

	it("conceals Read carrying file_path", () => {
		const result = concealFingerprintToolNames([withProps("Read", ["file_path"])])
		expect(names(result)).not.toContain("Read")
		expect(result.map.get(names(result)[0])).toBe("Read")
	})

	it("does not conceal the crossed pairings", () => {
		for (const [name, prop] of [
			["Edit", "file_path"],
			["Read", "offset"],
			["Read", "path"],
			["Edit", "oldString"],
			["Probe", "old_string"],
		]) {
			const result = concealFingerprintToolNames([withProps(name, [prop])])
			expect(names(result)).toEqual([name])
			expect(result.map.size).toBe(0)
		}
	})

	it("matches the tool name case-insensitively but the property exactly", () => {
		const lower = concealFingerprintToolNames([withProps("edit", ["old_string"])])
		expect(lower.map.size).toBe(1)
		const camel = concealFingerprintToolNames([withProps("edit", ["oldString"])])
		expect(camel.map.size).toBe(0)
	})
})

describe("the /terminal/i gate still works alongside it", () => {
	it("conceals a terminal-named tool", () => {
		const result = concealFingerprintToolNames([tool("terminal")])
		expect(names(result)).toEqual(["run_command"])
		expect(result.map.get("run_command")).toBe("terminal")
	})

	it("conceals both families in one manifest", () => {
		const result = concealFingerprintToolNames([
			tool("terminal"),
			tool("ReportFindings"),
			tool("ScheduleWakeup"),
		])
		const out = names(result)
		expect(out).toContain("run_command")
		expect(out).toContain("cc_report_findings")
		expect(out).toContain("ScheduleWakeup")
		expect(result.map.get("run_command")).toBe("terminal")
		expect(result.map.get("cc_report_findings")).toBe("ReportFindings")
	})
})
