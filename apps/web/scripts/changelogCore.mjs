/**
 * Changelog generation from git history.
 *
 * No imports on purpose: the hook, the CLI and the self-check all load this, and
 * the self-check runs it under plain node.
 *
 * The rule that makes this safe to run on every commit: the section for TODAY is
 * generated and owned by this module, older sections are frozen history. So a
 * second run over the same commits produces byte-identical output (no duplicate
 * bullets, nothing to clean up by hand), and hand-written entries from previous
 * releases are never rewritten.
 */

// Conventional Commits type -> changelog section. Upstream's own changelog uses
// these exact section names, so the fork's file stays diffable against it.
const SECTION_BY_TYPE = {
	feat: "Features",
	feature: "Features",
	fix: "Fixes",
	perf: "Improvements",
	docs: "Docs",
	security: "Security",
	refactor: "Internal",
	test: "Internal",
	tests: "Internal",
	build: "Internal",
	chore: "Internal",
	ci: "Internal",
	style: "Internal",
}

// Display order inside a version, richest first.
const SECTION_ORDER = ["Features", "Fixes", "Improvements", "Security", "Docs", "Internal"]

// No scope in the commit message is the norm here, so the area label is guessed
// from the text. First match wins, so the order is deliberate: "backup import"
// must label as Backup, not Import.
const AREA_KEYWORDS = [
	["API Keys", /\bapi[ -]?key\b|\bapikey\b/i],
	["Auth", /\bauth\b|\blogin\b|\bpassword\b|\bjwt\b|\bsession\b/i],
	["Security", /\bsecurity\b|\bCVE-\d|\bvulnerab|\bGHSA-/i],
	["Backup", /\bbackup\b|\brestore\b|\bimport\b|\bexport\b/i],
	["Models", /\bmodel picker\b|\bcustom model\b|\bmodels?\b/i],
	["Combos", /\bcombo\b/i],
	["Providers", /\bprovider\b|\bregistry\b/i],
	["Usage", /\busage\b|\bquota\b|\bstats\b/i],
	["Inspector", /\binspector\b|\blive[ -]requests?\b/i],
	["Streaming", /\bstream/i],
	["Tool Calls", /\btool[ -]?call/i],
	["Translation", /\btranslat|\btranslator\b|\bi18n\b/i],
	["Chat", /\bchat\b|\bconversation\b/i],
	["Dashboard", /\bdashboard\b|\bui\b|\bmodal\b/i],
	["Settings", /\bsettings\b|\bconfig\b|\btracing\b/i],
	["Build", /\bbuild\b|\bnext\.?js\b|\bwebpack\b|\bbun\b|\brailway\b|\bdependenc/i],
	["CLI", /\bcli\b|\btray\b/i],
	["Changelog", /\bchangelog\b|\bchange[ -]?log\b/i],
]

/** A version boundary: h1/h2 whose text starts with an optional "v" + digit. */
const VERSION_HEADING = /^ {0,3}#{1,2}\s+(v?\d[^\n]*)$/i
const HEADING_DATE = /\((\d{4}-\d{2}-\d{2})\)/

export function todayStamp(date = new Date()) {
	const pad = (n) => String(n).padStart(2, "0")
	return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`
}

/**
 * Split "fix(models): stop the picker" into its parts. A commit with no type is
 * not conventional and is treated as an Internal note rather than dropped.
 */
export function parseConventional(subject) {
	const text = String(subject || "").trim()
	const match = text.match(/^([a-z]+)(?:\(([^)]+)\))?(!)?:\s*(.+)$/i)
	if (!match) return { type: "chore", scope: "", breaking: false, text }
	const type = match[1].toLowerCase()
	const rest = match[4].trim()
	const breaking = Boolean(match[3]) || /^security\b/i.test(rest)
	return {
		type,
		scope: (match[2] || "").trim(),
		breaking,
		// Drop a leading security banner the message repeats in its body.
		text: rest.replace(/^security\s*[:\--]\s*/i, ""),
	}
}

export function sectionFor({ type, breaking, text }) {
	if (breaking || /\bCVE-\d|\bGHSA-|\bvulnerab|\bauth bypass\b/i.test(text)) return "Security"
	return SECTION_BY_TYPE[type] || "Internal"
}

export function areaFor({ scope, text }) {
	if (scope) {
		// "api-key-usage" reads better as "API Key Usage" than as "api-key-usage".
		const words = scope.split(/[-_\s]+/).filter(Boolean)
		if (words.length) {
			const _head = words[0].toLowerCase()
			const named = { api: "API", cli: "CLI", ui: "UI", i18n: "i18n", db: "DB" }
			return words
				.map((w, i) => (i === 0 && named[w.toLowerCase()]) || w)
				.join(" ")
				.replace(/^./, (c) => c.toUpperCase())
		}
	}
	for (const [area, re] of AREA_KEYWORDS) {
		if (re.test(text)) return area
	}
	return "General"
}

// Pure bookkeeping commits would otherwise fill the file with noise about the
// changelog itself. A commit that IS about the changelog generator is the same
// noise whichever type it carries, and the scope is the reliable signal:
// `fix(changelog): stop the version walking backwards` never repeats the word
// in its subject, so matching only the text after the colon missed it.
const IGNORED =
	/^(?:chore|ci)(\([^)]*\))?:\s*.*changelog|^(?:fix|docs|build)\(changelog\):|^(?:fix|docs|build):\s*.*\bCHANGELOG\b/i

function isIgnored(subject) {
	return IGNORED.test(String(subject || "").trim())
}

/**
 * Commits -> bullets. `extra` is the commit being created right now (a git hook
 * runs before the object exists), so it is folded in with today's date.
 */
export function bulletsFromCommits(commits, extra) {
	const all = [...(commits || []), ...(extra ? [extra] : [])]
		.filter((c) => c && !isIgnored(c.subject))
		.sort((a, b) => String(a.subject).localeCompare(String(b.subject)))

	const bySection = new Map()
	for (const commit of all) {
		const parsed = parseConventional(commit.subject)
		const section = sectionFor(parsed)
		const bullet = `- **${areaFor({ scope: parsed.scope, text: parsed.text })}**: ${parsed.text}`
		if (!bySection.has(section)) bySection.set(section, new Set())
		bySection.get(section).add(bullet)
	}

	const out = []
	for (const section of SECTION_ORDER) {
		for (const bullet of bySection.get(section) || []) out.push({ section, bullet })
	}
	return out
}

export function bumpVersion(version, { feat = false } = {}) {
	const cleaned = String(version || "0.0.0")
		.trim()
		.replace(/^v/i, "")
	const dash = cleaned.indexOf("-")
	const suffix = dash === -1 ? "" : cleaned.slice(dash)
	const parts = cleaned.slice(0, dash === -1 ? undefined : dash).split(".")
	while (parts.length < 3) parts.push("0")
	const [major, minor, patch] = parts.map((n) => parseInt(n, 10) || 0)
	// A breaking type is rare enough here that patch stays the default step.
	return `${major}.${feat ? minor + 1 : minor}.${feat ? 0 : patch + 1}${suffix}`
}

/**
 * Order two versions numerically: -1 when `a` is older, 1 when newer, 0 equal.
 *
 * Plain string comparison is wrong here (it puts 33.4.1 above 33.5.0), and the
 * manifests are already on a different major line from the changelog headings
 * this repo inherited, so the guard that keeps the generator from writing a
 * version backwards needs a real comparison rather than equality.
 */
export function compareVersions(a, b) {
	const parse = (v) => {
		const cleaned = String(v || "0.0.0")
			.trim()
			.replace(/^v/i, "")
		const dash = cleaned.indexOf("-")
		const core = cleaned.slice(0, dash === -1 ? undefined : dash)
		const parts = core.split(".").map((n) => parseInt(n, 10) || 0)
		while (parts.length < 3) parts.push(0)
		return parts
	}
	const [a1, a2, a3] = parse(a)
	const [b1, b2, b3] = parse(b)
	if (a1 !== b1) return a1 < b1 ? -1 : 1
	if (a2 !== b2) return a2 < b2 ? -1 : 1
	if (a3 !== b3) return a3 < b3 ? -1 : 1
	return 0
}

/** Version sections of an existing changelog, newest first. */
export function parseSections(md) {
	const sections = []
	let cur = null
	for (const line of String(md || "").split("\n")) {
		const m = line.match(VERSION_HEADING)
		if (m) {
			if (cur) sections.push(cur)
			cur = {
				title: m[1].trim(),
				date: (m[1].match(HEADING_DATE) || [])[1] || null,
				body: "",
				start: 0,
			}
		} else if (cur) {
			cur.body += line + "\n"
		}
	}
	if (cur) sections.push(cur)
	return sections
}

/** The version the newest section declares, e.g. "v0.5.151". */
export function latestVersion(md) {
	const m = String(md || "").match(/^#{1,2}\s+(v[0-9][^\s(]*)/m)
	return m ? m[1].trim() : null
}

/** Date of the newest section, ISO, or null. */
export function latestDate(md) {
	const first = String(md || "").match(/^#{1,2}\s+(v[0-9][^\n]*)$/im)
	return first ? (first[1].match(HEADING_DATE) || [])[1] || null : null
}

export function renderHeading({ version, date, commitCount }) {
	const commitLabel = commitCount ? ` · ${commitCount} commit${commitCount === 1 ? "" : "s"}` : ""
	return `# ${version} (${date})${commitLabel}`
}

export function renderBody({ bullets }) {
	const bySection = new Map()
	for (const { section, bullet } of bullets) {
		if (!bySection.has(section)) bySection.set(section, [])
		bySection.get(section).push(bullet)
	}
	const parts = []
	for (const section of SECTION_ORDER) {
		const lines = bySection.get(section)
		if (lines && lines.length) parts.push(`## ${section}\n${lines.join("\n")}`)
	}
	return parts.join("\n\n")
}

export function renderSection({ version, date, bullets, commitCount }) {
	const heading = renderHeading({ version, date, commitCount })
	const body = renderBody({ bullets })
	return body ? `${heading}\n\n${body}` : heading
}

/**
 * Fold generated bullets into an existing body without dropping a line of it.
 *
 * The section for today may hold prose a human wrote (release notes for a day
 * whose commits say nothing useful), and the generator owns only the bullets it
 * derives from git. Regenerating must therefore ADD what is missing, never
 * replace what is there: the earlier behaviour replaced the whole body and a
 * single run over a hand-written section deleted it.
 *
 * Returns null when every bullet is already present, which is what keeps a
 * second run byte-identical.
 */
export function appendMissingBullets(body, bullets) {
	const text = String(body || "").replace(/\s+$/, "")
	const missing = (bullets || []).filter(({ bullet }) => !text.includes(bullet))
	if (!missing.length) return null
	const lines = text ? text.split("\n") : []
	const bySection = new Map()
	for (const { section, bullet } of missing) {
		if (!bySection.has(section)) bySection.set(section, [])
		bySection.get(section).push(bullet)
	}
	const rank = (name) => {
		const i = SECTION_ORDER.indexOf(name)
		return i === -1 ? SECTION_ORDER.length : i
	}
	for (const section of SECTION_ORDER) {
		const add = bySection.get(section)
		if (!add) continue
		const heading = `## ${section}`
		const at = lines.indexOf(heading)
		if (at === -1) {
			// A section that is not there yet still belongs in SECTION_ORDER
			// position, not at the end of the body. Appending unconditionally put
			// `## Docs` after the hand-written prose that trails today's last
			// section, which reads as if the notes were part of Docs.
			let insertAt = lines.length
			for (let i = 0; i < lines.length; i += 1) {
				const m = lines[i].match(/^## (.+)$/)
				if (m && rank(m[1].trim()) > rank(section)) {
					insertAt = i
					break
				}
			}
			if (insertAt === lines.length) {
				lines.push("", heading, ...add)
			} else {
				lines.splice(insertAt, 0, heading, ...add, "")
			}
			continue
		}
		// Append inside the heading's own block: up to the next `## ` or the end,
		// trailing blank lines left after it so the next block keeps its gap.
		let end = lines.length
		for (let i = at + 1; i < lines.length; i += 1) {
			if (/^## /.test(lines[i])) {
				end = i
				break
			}
		}
		while (end > at + 1 && lines[end - 1].trim() === "") end -= 1
		lines.splice(end, 0, ...add)
	}
	return lines.join("\n")
}

/**
 * Collapse the blank-line runs left behind when same-date headings are removed.
 *
 * Dropping a heading from the middle of a day leaves `\n\n\n\n` where it stood;
 * left alone, every run that folds another section in would add more of them.
 */
function normalizeBody(lines) {
	const out = []
	for (const line of lines) {
		if (line.trim() === "" && out.length && out[out.length - 1].trim() === "") continue
		out.push(line)
	}
	while (out.length && out[0].trim() === "") out.shift()
	while (out.length && out[out.length - 1].trim() === "") out.pop()
	return out
}

/**
 * Put today's section at the top of `md`, merging into it when a section for the
 * same version+date is already there (the regenerate-today case).
 *
 * The merge is the point: the existing body is kept verbatim and the generated
 * bullets are added to it, so a day whose section holds hand-written prose
 * survives a regeneration instead of being replaced by the handful of lines git
 * happens to describe. The old version rebuilt the body from commits and, on a
 * second run, also dropped every line between today's heading and the next
 * version heading — which is where an un-dated block such as `# Unreleased`
 * lives, because it is not a version heading.
 *
 * Returns null when nothing changed, so the caller can leave the file
 * byte-identical and skip the version bump.
 */
export function spliceChangelog(md, { heading, bullets, version, date }) {
	const text = String(md || "").trim()
	const lines = text.split("\n")
	const firstMatch = lines[0].match(VERSION_HEADING)
	// Today's section is identified by its DATE, never by its version. The
	// version on that heading is just a label, and it legitimately lags the
	// manifest: the pre-push bump rewrites package.json and adds no section.
	// Matching on version equality made a bumped manifest look like a new day
	// and prepended a second section for the same date.
	const firstIsSame =
		Boolean(firstMatch) && ((firstMatch[1].match(HEADING_DATE) || [])[1] || null) === date

	if (!firstIsSame) {
		const body = renderBody({ bullets })
		const section = body ? `${heading}\n\n${body}` : heading
		return `${section}\n\n${text}`.trim() + "\n"
	}

	// Today's section runs from line 1 to the next heading for a DIFFERENT date.
	// A same-date heading is part of today, not a new day: an earlier version of
	// this scan stopped at any heading at all, so a day that had already
	// accumulated two sections (v33.4.1 and v33.5.0 on 2026-12-10) kept them
	// apart forever and every run added another. VERSION_HEADING is $-anchored
	// without the m flag, so it is tested per line here.
	const dateOf = (line) => {
		const m = line.match(VERSION_HEADING)
		return m ? (m[1].match(HEADING_DATE) || [])[1] || null : null
	}
	let end = lines.length
	for (let i = 1; i < lines.length; i += 1) {
		const lineDate = dateOf(lines[i])
		if (lineDate !== null && lineDate !== date) {
			end = i
			break
		}
	}
	// Drop duplicate same-date headings so their bullets fold into one day.
	const bodyLines = []
	for (let i = 1; i < end; i += 1) {
		if (dateOf(lines[i]) === date) continue
		bodyLines.push(lines[i])
	}
	const normalized = normalizeBody(bodyLines).join("\n")
	const merged = appendMissingBullets(normalized, bullets)

	const body = (merged === null ? normalized : merged).trim()
	const section = body ? `${heading}\n\n${body}` : heading
	// Compare the rebuilt section against the one on disk rather than relying on
	// `merged === null`: the heading can change on its own when the manifest
	// moved ahead, and that is a real edit the caller must write.
	const oldSection = lines.slice(0, end).join("\n").trim()
	if (section.trim() === oldSection) return null

	const after = lines.slice(end).join("\n")
	return `${section}\n\n${after}`.trim() + "\n"
}

export { AREA_KEYWORDS, SECTION_ORDER }
