/**
 * Add or remove the MITM hosts entries by hand.
 *
 * The dashboard prints the same lines under "Edit hosts file manually"; this is
 * for when the DNS toggle cannot elevate (no sudo password, container, or a
 * locked-down host). The host list is imported from TOOL_HOSTS - the constant
 * the dashboard and the MITM server both read - so it cannot drift from what
 * the proxy actually intercepts.
 *
 *   bun scripts/mitm-hosts.ts status
 *   bun scripts/mitm-hosts.ts add antigravity
 *   bun scripts/mitm-hosts.ts add all
 *   bun scripts/mitm-hosts.ts remove all
 *
 * Elevates itself with sudo when it needs to write; `status` only reads.
 */

import { execFileSync } from "node:child_process"
import fs from "node:fs"
import path from "node:path"
import { TOOL_HOSTS } from "../apps/web/src/shared/constants/mitmToolHosts.ts"

type ToolName = keyof typeof TOOL_HOSTS
type Selector = ToolName | "all"

const LOOPBACK = "127.0.0.1"
const IS_WIN = process.platform === "win32"
const HOSTS_FILE = IS_WIN
	? path.join(process.env.SystemRoot || "C:\\Windows", "System32", "drivers", "etc", "hosts")
	: "/etc/hosts"
const BACKUP_FILE = `${HOSTS_FILE}.9router.bak`
const TOOLS = Object.keys(TOOL_HOSTS) as ToolName[]

interface HostsLine {
	address: string
	names: string[]
}

/** A hosts line reduced to its address and names; null for blank or comment-only. */
function parseLine(line: string): HostsLine | null {
	const body = line.replace(/#.*/, "").trim()
	if (!body) return null
	const [address, ...names] = body.split(/\s+/)
	return { address, names }
}

/** Drop `names` from every line, removing a line that carried only those names. */
function stripNames(lines: string[], names: string[]): string[] {
	const doomed = new Set(names)
	const kept: string[] = []
	for (const line of lines) {
		const parsed = parseLine(line)
		if (!parsed) {
			kept.push(line)
			continue
		}
		const rest = parsed.names.filter((n) => !doomed.has(n))
		if (rest.length === 0) continue
		kept.push(rest.length === parsed.names.length ? line : `${parsed.address} ${rest.join(" ")}`)
	}
	return kept
}

/** Split into lines, dropping the empty tail a trailing newline leaves behind. */
function splitLines(content: string): string[] {
	const lines = content.split(/\r?\n/)
	while (lines.length > 0 && lines[lines.length - 1] === "") lines.pop()
	return lines
}

/** The EOL the file already uses, so a CRLF hosts file is not silently rewritten to LF. */
function detectEol(content: string): string {
	if (IS_WIN) return "\r\n"
	return content.includes("\r\n") ? "\r\n" : "\n"
}

/** Join lines, collapsing trailing blank lines to exactly one final newline. */
function normalize(lines: string[], eol: string): string {
	while (lines.length > 0 && lines[lines.length - 1].trim() === "") lines.pop()
	return lines.length > 0 ? `${lines.join(eol)}${eol}` : ""
}

function addEntries(content: string, hosts: string[]): string {
	// Strip first so a host pointing at a stale address is corrected rather than
	// duplicated, and re-running an already-applied add produces identical bytes.
	const lines = stripNames(splitLines(content), hosts)
	const present = new Set<string>()
	for (const line of lines) {
		const parsed = parseLine(line)
		if (parsed?.address === LOOPBACK) for (const n of parsed.names) present.add(n)
	}
	for (const host of hosts) if (!present.has(host)) lines.push(`${LOOPBACK} ${host}`)
	return normalize(lines, detectEol(content))
}

function removeEntries(content: string, hosts: string[]): string {
	return normalize(stripNames(splitLines(content), hosts), detectEol(content))
}

function readHosts(): string {
	return fs.readFileSync(HOSTS_FILE, "utf8")
}

/** Which of `hosts` currently point at 127.0.0.1. */
function activeHosts(content: string, hosts: string[]): string[] {
	const active = new Set<string>()
	for (const line of content.split(/\r?\n/)) {
		const parsed = parseLine(line)
		if (parsed?.address === LOOPBACK) for (const n of parsed.names) active.add(n)
	}
	return hosts.filter((h) => active.has(h))
}

function flushDns(): void {
	const [command, args] = IS_WIN
		? ["ipconfig", ["/flushdns"]]
		: process.platform === "darwin"
			? ["dscacheutil", ["-flushcache"]]
			: ["resolvectl", ["flush-caches"]]
	try {
		execFileSync(command, args, { stdio: "ignore" })
	} catch {
		// Cosmetic: nss-files readers pick the change up on next lookup anyway.
	}
}

function resolveTools(selector: Selector): ToolName[] {
	if (selector === "all") return TOOLS
	if (!TOOLS.includes(selector)) {
		throw new Error(`unknown tool "${selector}" - expected one of: ${TOOLS.join(", ")}, all`)
	}
	return [selector]
}

function hostsFor(tools: ToolName[]): string[] {
	return [...new Set(tools.flatMap((t) => TOOL_HOSTS[t]))]
}

function printEntries(tools: ToolName[]): void {
	for (const tool of tools) {
		console.log(`\n${tool}:`)
		for (const host of TOOL_HOSTS[tool]) console.log(`  ${LOOPBACK} ${host}`)
	}
}

/** Re-exec under sudo so the password prompt works in a real terminal. */
function ensureWritable(): void {
	if (IS_WIN) {
		try {
			fs.accessSync(HOSTS_FILE, fs.constants.W_OK)
		} catch {
			throw new Error(`${HOSTS_FILE} is not writable - re-run from an Administrator terminal`)
		}
		return
	}
	if (process.getuid?.() === 0) return
	try {
		execFileSync("sh", ["-c", "command -v sudo"], { stdio: "ignore" })
	} catch {
		throw new Error(`need root to write ${HOSTS_FILE}, and sudo is not installed - re-run as root`)
	}
	const [script, ...args] = process.argv.slice(1)
	execFileSync("sudo", [process.execPath, script, ...args], { stdio: "inherit" })
	process.exit(0)
}

function writeHosts(next: string, previous: string): void {
	// Written in place so the 0644 root:root mode and owner survive; a rename
	// would need them restored explicitly.
	fs.writeFileSync(BACKUP_FILE, previous, "utf8")
	fs.writeFileSync(HOSTS_FILE, next, "utf8")
	if (readHosts() !== next) throw new Error(`write to ${HOSTS_FILE} did not stick`)
	flushDns()
}

function usage(): void {
	console.log(`usage: bun scripts/mitm-hosts.ts <status|add|remove> [tool|all]

tools: ${TOOLS.join(", ")}, all
file:  ${HOSTS_FILE}`)
}

function main(argv: string[]): number {
	const [action, selector = "all"] = argv as [string | undefined, Selector | undefined]

	if (!action || action === "-h" || action === "--help") {
		usage()
		return action ? 0 : 2
	}

	const tools = resolveTools(selector as Selector)
	const hosts = hostsFor(tools)

	if (action === "status") {
		const content = readHosts()
		for (const tool of tools) {
			const active = activeHosts(content, TOOL_HOSTS[tool])
			const state = active.length === TOOL_HOSTS[tool].length ? "active" : "inactive"
			console.log(`${tool}: ${state} (${active.length}/${TOOL_HOSTS[tool].length} hosts)`)
			for (const host of TOOL_HOSTS[tool]) {
				console.log(`  ${active.includes(host) ? "+" : "-"} ${LOOPBACK} ${host}`)
			}
		}
		return 0
	}

	if (action !== "add" && action !== "remove") {
		usage()
		return 2
	}

	const previous = readHosts()
	const next = action === "add" ? addEntries(previous, hosts) : removeEntries(previous, hosts)

	if (next === previous) {
		console.log(`${action}: already applied to ${HOSTS_FILE} - nothing to do`)
		printEntries(tools)
		return 0
	}

	ensureWritable()
	writeHosts(next, previous)

	console.log(`${action}: ${HOSTS_FILE} updated (backup: ${BACKUP_FILE})`)
	printEntries(tools)
	if (action === "add")
		console.log(`\nStart the MITM server in the dashboard, then retry the client.`)
	return 0
}

export {
	activeHosts,
	addEntries,
	detectEol,
	main,
	normalize,
	parseLine,
	removeEntries,
	splitLines,
	stripNames,
}

if (import.meta.main) {
	try {
		process.exit(main(process.argv.slice(2)))
	} catch (error) {
		console.error(`error: ${(error as Error).message}`)
		process.exit(1)
	}
}
