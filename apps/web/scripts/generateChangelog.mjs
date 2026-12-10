#!/usr/bin/env node
/**
 * Regenerate today's CHANGELOG.md section from git history.
 *
 * Runs from the git prepare-commit-msg hook (see installGitHook.mjs) and by
 * hand:
 *   node scripts/generateChangelog.mjs                    # regenerate today
 *   node scripts/generateChangelog.mjs --dry-run          # print, don't write
 *   node scripts/generateChangelog.mjs --check            # exit 1 if stale
 *   node scripts/generateChangelog.mjs --msg-file .git/COMMIT_EDITMSG
 *
 * Idempotence is the property that makes it safe to run on every commit: the
 * section for today is rebuilt from the same commits each time, so a second
 * run produces a byte-identical file instead of appending duplicates, and the
 * version is reused rather than bumped again. Older sections are frozen and
 * never touched.
 *
 * The hook case is special: prepare-commit-msg runs BEFORE the commit object
 * exists, so today's newest commit is not in `git log` yet. Its subject is
 * passed via --msg-file and folded in as one more bullet for today.
 */
import { execFileSync } from "node:child_process"
import { existsSync, readFileSync, writeFileSync } from "node:fs"
import process from "node:process"
import {
	bulletsFromCommits,
	bumpVersion,
	compareVersions,
	parseSections,
	renderHeading,
	renderSection,
	spliceChangelog,
	todayStamp,
} from "./changelogCore.mjs"

const CHANGELOG = "CHANGELOG.md"
const PKG = "package.json"

function git(args, { allowFailure = false } = {}) {
	try {
		return execFileSync("git", args, { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim()
	} catch (err) {
		if (allowFailure) return ""
		throw err
	}
}

/** Commits from the start of today, oldest first. */
function commitsToday(dateStamp) {
	const raw = git(["log", "--since", `${dateStamp} 00:00:00`, "--pretty=format:%s"], {
		allowFailure: true,
	})
	if (!raw) return []
	return raw
		.split("\n")
		.map((s) => s.trim())
		.filter(Boolean)
		.map((subject) => ({ subject }))
}

/** First line of a commit message file, or null. Merge commits are skipped. */
function subjectFromFile(file) {
	if (!file) return null
	try {
		const first = readFileSync(file, "utf8").split("\n")[0].trim()
		if (!first || first.startsWith("Merge ")) return null
		return { subject: first }
	} catch {
		return null
	}
}

function readVersion() {
	try {
		return JSON.parse(readFileSync(PKG, "utf8")).version || "0.0.0"
	} catch {
		return "0.0.0"
	}
}

function writeVersion(version) {
	try {
		const pkg = JSON.parse(readFileSync(PKG, "utf8"))
		if (pkg.version === version) return false
		// Never move the manifest backwards. `scripts/bump-version.mjs` owns the
		// version and runs on pre-push; this generator reuses an existing
		// section's heading, and that heading can lag the manifest (a bump
		// commit lands with no changelog section of its own). Writing the old
		// heading back turned a bump into a downgrade - observed as 33.5.0
		// rewritten to 33.4.1.
		if (compareVersions(version, pkg.version) < 0) return false
		pkg.version = version
		writeFileSync(PKG, `${JSON.stringify(pkg, null, 2)}\n`)
		return true
	} catch {
		return false
	}
}

function main() {
	const argv = process.argv.slice(2)
	const args = new Set(argv)
	const dryRun = args.has("--dry-run")
	const check = args.has("--check")
	const msgIdx = argv.indexOf("--msg-file")
	const extra = subjectFromFile(msgIdx !== -1 ? argv[msgIdx + 1] : null)

	if (!existsSync(CHANGELOG)) {
		console.error(`[changelog] ${CHANGELOG} not found; skipping`)
		return 0
	}

	const date = todayStamp()
	const existing = readFileSync(CHANGELOG, "utf8")
	const sections = parseSections(existing)
	const top = sections[0]
	const todayTop = top && top.date === date ? top : null

	const commits = commitsToday(date)
	const bullets = bulletsFromCommits(commits, extra)
	const commitCount = commits.length + (extra ? 1 : 0)

	// Nothing new to say: leave the file byte-identical so the commit does not
	// show up as a dirty changelog.
	if (!bullets.length) {
		return 0
	}

	// Today's section already exists: reuse its version and merge into its body
	// instead of rebuilding it, so hand-written prose there is never replaced.
	//
	// The version itself comes from the manifest, never from the changelog: the
	// manifest is what `scripts/bump-version.mjs` owns and rewrites on pre-push,
	// and this repo's changelog still carries the upstream 0.5.x lineage. A
	// heading can therefore lag the manifest (the bump commit adds no section of
	// its own), so reusing it verbatim walked the version backwards - observed
	// as v33.4.1 surviving a manifest bump to 33.5.0.
	const manifestVersion = `v${readVersion()}`
	const headingVersion = todayTop ? (todayTop.title.match(/^v[^\s(]*/) || [])[0] : null
	const version =
		headingVersion && compareVersions(headingVersion, manifestVersion) >= 0
			? headingVersion
			: todayTop
				? manifestVersion
				: `v${bumpVersion(manifestVersion, {
						feat: bullets.some((b) => b.section === "Features"),
					}).replace(/^v/i, "")}`

	const heading = renderHeading({ version, date, commitCount })
	const next = spliceChangelog(existing, { heading, bullets, version, date })

	// --check is a report, never a write. It used to fall through to
	// writeFileSync and report afterwards, so a check of an out-of-date file
	// rewrote it (and bumped package.json) on the way to saying it was stale.
	if (check) {
		if (next === null || next === existing) return 0
		console.error("[changelog] CHANGELOG.md is out of date; run: node scripts/generateChangelog.mjs")
		return 1
	}

	if (dryRun) {
		console.log(renderSection({ version, date, bullets, commitCount }))
		return 0
	}
	if (next === null || next === existing) {
		return 0
	}

	writeFileSync(CHANGELOG, next)
	const bumped = version.replace(/^v/i, "")
	const versionWritten = writeVersion(bumped)
	console.log(
		`[changelog] ${version} (${date}) - ${commitCount} commit${commitCount === 1 ? "" : "s"}${versionWritten ? `, version ${bumped}` : ""}`,
	)
	return 0
}

try {
	process.exit(main())
} catch (err) {
	// Never block a commit because the changelog could not be regenerated.
	console.error(`[changelog] skipped: ${err?.message || err}`)
	process.exit(0)
}
