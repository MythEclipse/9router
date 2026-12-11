/**
 * Biome gate that fails only on NEW violations.
 *
 * The tree carries ~415 pre-existing a11y violations (useButtonType,
 * noLabelWithoutControl, keyboard handlers). They need real markup work per
 * site — a label needs an actual htmlFor target, a click handler needs a
 * keyboard equivalent — so a blanket autofix would be a behaviour change
 * masquerading as a lint fix. Fixing them is tracked separately.
 *
 * Meanwhile the gate must still catch anything new. So: count violations for
 * the files being checked, compare to a committed baseline, and fail on growth.
 * Run with --update to re-baseline after fixing some.
 *
 * Usage:
 *   node .codebuddy-tools/biome-baseline.mjs [--update] [file...]
 */
import { execFileSync } from "node:child_process"
import fs from "node:fs"
import path from "node:path"

const ROOT = path.resolve(import.meta.dirname, "..")
const BASELINE = path.join(ROOT, ".biome-baseline.json")
const UPDATE = process.argv.includes("--update")
const targets = process.argv.slice(2).filter((a) => !a.startsWith("--"))

/**
 * Count violations, or fail loudly.
 *
 * `--reporter=json` writes a machine-readable summary to a file, so the count
 * does not depend on scraping prose out of a diagnostic dump. That matters:
 * the prose path used to overflow Node's 1MB `execFileSync` buffer, throw
 * ENOBUFS, fall into `catch`, read the empty stdout, find no `Found N error`
 * match, and report 0. Every gate run on a tree with 1872 real violations
 * printed "no regression". A tool that cannot tell "clean" from "I failed to
 * read the result" must not answer 0.
 */
function countViolations(paths) {
	const report = path.join(ROOT, "node_modules", ".cache", "biome-baseline.json")
	fs.mkdirSync(path.dirname(report), { recursive: true })
	try {
		execFileSync(
			"bunx",
			[
				"biome",
				"check",
				"--reporter=json",
				`--reporter-file=${report}`,
				"--max-diagnostics=none",
				...paths,
			],
			{ cwd: ROOT, stdio: ["ignore", "pipe", "pipe"], maxBuffer: 64 * 1024 * 1024 },
		)
	} catch (error) {
		// A non-zero exit is the normal case when violations exist; only an
		// unreadable report is a real failure.
		if (!fs.existsSync(report)) {
			throw new Error(
				`biome-baseline: biome produced no report (${error.status ?? error.code ?? "unknown"}): ${
					String(error.stderr ?? "")
						.trim()
						.slice(0, 500) || "no stderr"
				}`,
			)
		}
	}
	let parsed
	try {
		parsed = JSON.parse(fs.readFileSync(report, "utf8"))
	} catch (error) {
		throw new Error(`biome-baseline: unreadable report at ${report}: ${error.message}`)
	}
	if (typeof parsed?.summary?.errors !== "number") {
		throw new Error(`biome-baseline: report has no summary.errors (${report})`)
	}
	return parsed.summary.errors
}

const scope = targets.length > 0 ? targets : ["."]
const actual = countViolations(scope)

const baseline = fs.existsSync(BASELINE)
	? JSON.parse(fs.readFileSync(BASELINE, "utf8"))
	: { total: actual }

if (UPDATE) {
	fs.writeFileSync(BASELINE, `${JSON.stringify({ total: actual }, null, 2)}\n`)
	console.log(`biome-baseline: recorded ${actual} violations`)
	process.exit(0)
}

if (actual > baseline.total) {
	console.error(
		`biome-baseline: ${actual} violations, baseline is ${baseline.total} — ${actual - baseline.total} NEW.`,
	)
	console.error("Fix the new ones, or re-baseline deliberately with --update.")
	process.exit(1)
}

console.log(`biome-baseline: ${actual} violations (baseline ${baseline.total}) — no regression.`)
