// Claude Code's tool manifest trips a combination gate on the opencode free lane.
//
// Captured from the real CLI (v2.1.337) through a logging proxy at the gateway, so these are
// the names it actually sends — not a reconstruction:
//
//   tools (12): Agent, Bash, Edit, ListAgents, Read, ReportFindings, ScheduleWakeup, Skill,
//               ToolSearch, Workflow, DeferredToolPlaceholder, Write
//   gated by /terminal/i: none
//   system prompt: 7204 bytes, no <env> block
//
// That request answers 429 FreeUsageLimitError. Bisecting the set against the live lane showed
// the trigger is a pair, not a name:
//
//   ReportFindings alone            -> 200
//   ScheduleWakeup + DeferredTool…  -> 200
//   ReportFindings + ScheduleWakeup -> 429
//   ReportFindings + 10 synthetic   -> 200
//
// So concealment must fire on the COMBINATION. These tests pin that decision, because getting
// it wrong in either direction costs a whole client: too narrow and Claude Code stays broken,
// too wide and a working manifest gets needlessly rewritten.
import { describe, expect, it } from "vitest"
import { concealFingerprintToolNames } from "../../apps/web/open-sse/utils/opencodeFingerprint.ts"

const tool = (name: string) => ({
	type: "function",
	function: { name, description: `${name} tool`, parameters: { type: "object", properties: {} } },
})

type ToolEntry = {
	type: string
	function: { name: string; description: string; parameters: unknown }
}
type ConcealResult = { tools: ToolEntry[]; map: Map<string, string> }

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

describe("Claude Code combination gate", () => {
	it("conceals ReportFindings in the manifest Claude Code actually sends", () => {
		const result = concealFingerprintToolNames(CLAUDE_CODE_TOOLS.map(tool))
		expect(names(result)).toContain("report_findings")
		expect(names(result)).not.toContain("ReportFindings")
		expect(result.map.get("report_findings")).toBe("ReportFindings")
	})

	it("leaves every other Claude Code tool name alone", () => {
		const result = concealFingerprintToolNames(CLAUDE_CODE_TOOLS.map(tool))
		const out = names(result)
		for (const name of CLAUDE_CODE_TOOLS.filter((n) => n !== "ReportFindings")) {
			expect(out).toContain(name)
		}
		expect(out).toHaveLength(CLAUDE_CODE_TOOLS.length)
	})

	// Each half of the trigger is harmless on its own, which is why a per-name rule would
	// either miss the case or mangle working manifests.
	it("does not conceal ReportFindings when no companion is present", () => {
		const result = concealFingerprintToolNames([tool("ReportFindings"), tool("Read"), tool("Bash")])
		expect(names(result)).toContain("ReportFindings")
		expect(result.map.size).toBe(0)
	})

	it("does not conceal a companion when ReportFindings is absent", () => {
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
			expect(names(result)).toContain("report_findings")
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

	it("keeps the alias unique when the caller already declares report_findings", () => {
		const result = concealFingerprintToolNames([
			tool("report_findings"),
			tool("ReportFindings"),
			tool("ScheduleWakeup"),
		])
		const out = names(result)
		expect(new Set(out).size).toBe(out.length)
		expect(result.map.get("report_findings2")).toBe("ReportFindings")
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
		expect(out).toContain("report_findings")
		expect(out).toContain("ScheduleWakeup")
		expect(result.map.get("run_command")).toBe("terminal")
		expect(result.map.get("report_findings")).toBe("ReportFindings")
	})
})
