#!/usr/bin/env node
/**
 * Capture the OpenCode free-tier harness from the installed CLI itself.
 *
 * The free-tier gate fingerprints the CLI's own request: it admits a request only
 * when the system instruction and the tool manifest match the shipping client.
 * A third-party mirror is not a valid source - a stale copy answers 429
 * FreeUsageLimitError even with correct headers, endpoint and User-Agent - so the
 * capture has to come from the real binary.
 *
 * How it works: point the CLI at a local mock server, run one turn, and read the
 * request it sends. The CLI assembles its preamble from context providers at
 * request time, so a capture (not the binary's string table) is the only way to
 * get the complete block.
 *
 * Usage:
 *   bun run sync:opencode-harness                 # capture from `opencode` on PATH
 *   OPENCODE_BIN=/path/to/opencode bun run sync:opencode-harness
 *
 * The model/date/environment blocks are per-request values; `composePreamble`
 * restates them at runtime, which is why REQUIRED_MARKERS is enforced below.
 */

import { execFileSync, spawn } from "node:child_process"
import { mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { createServer } from "node:http"
import { tmpdir } from "node:os"
import { join } from "node:path"

/** Blocks `composePreamble` rewrites; a capture without them would freeze them. */
const REQUIRED_MARKERS = ["# Your Model", "Today's date:", "<env>", "</env>"]

const ASSETS = {
	preamble: "apps/web/open-sse/assets/opencodeAgentPreamble.ts",
	tools: "apps/web/open-sse/assets/opencodeAgentTools.ts",
}

const BIN = process.env.OPENCODE_BIN || "opencode"
const CAPTURE_TIMEOUT_MS = 120000

/** The agent turn: a system instruction plus a non-empty tool manifest. */
function hasHarnessShape(body) {
	const system = body?.messages?.find?.((message) => message.role === "system")
	return typeof system?.content === "string" && Array.isArray(body?.tools) && body.tools.length > 0
}

/** Serve a minimal OpenAI-compatible turn and hand back the request the CLI sent. */
function captureOnce() {
	return new Promise((resolve, reject) => {
		let settled = false
		const finish = (fn, value) => {
			if (settled) return
			settled = true
			fn(value)
		}

		const captured = []
		const server = createServer((req, res) => {
			let body = ""
			req.on("data", (chunk) => (body += chunk))
			req.on("end", () => {
				if (req.url.includes("/models")) {
					res.writeHead(200, { "content-type": "application/json" })
					res.end(JSON.stringify({ object: "list", data: [{ id: "harness-probe", object: "model" }] }))
					return
				}
				res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" })
				res.write(
					`data: ${JSON.stringify({
						id: "probe",
						object: "chat.completion.chunk",
						choices: [{ index: 0, delta: { content: "ok" }, finish_reason: null }],
					})}\n\n`,
				)
				res.write(
					`data: ${JSON.stringify({
						id: "probe",
						object: "chat.completion.chunk",
						choices: [{ index: 0, delta: {}, finish_reason: "stop" }],
					})}\n\n`,
				)
				res.write("data: [DONE]\n\n")
				res.end()
				try {
					const parsed = JSON.parse(body)
					captured.push(parsed)
					// The CLI sends more than one request per turn (a title/summary
					// call has no harness). Only the agent turn carries the preamble
					// and the tool manifest, so resolve on that one.
					if (hasHarnessShape(parsed)) finish(resolve, parsed)
				} catch {
					// Not JSON, or not the turn we want; keep waiting.
				}
			})
		})

		server.on("error", reject)
		server.listen(0, "127.0.0.1", () => {
			const { port } = server.address()
			const home = mkdtempSync(join(tmpdir(), "oc-harness-"))
			const configDir = mkdtempSync(join(tmpdir(), "oc-config-"))
			// A fresh HOME matters: the CLI caches its channel version in
			// ~/.local/share/opencode and would otherwise report a stale one.
			writeFileSync(
				join(configDir, "opencode.json"),
				JSON.stringify({
					$schema: "https://opencode.ai/config.json",
					// The capture must describe a stock CLI, not this machine. Without
					// these the operator's own skills, plugins and project config are
					// spliced into the preamble and the manifest stops matching.
					autoupdate: false,
					plugin: [],
					instructions: [],
					provider: {
						probe: {
							npm: "@ai-sdk/openai-compatible",
							name: "probe",
							options: { baseURL: `http://127.0.0.1:${port}/v1`, apiKey: "probe" },
							models: { "harness-probe": { name: "harness-probe" } },
						},
					},
				}),
			)

			const cleanup = () => {
				rmSync(home, { recursive: true, force: true })
				rmSync(configDir, { recursive: true, force: true })
				rmSync(workDir, { recursive: true, force: true })
				server.close()
			}

			// spawn, not execFileSync: the mock server lives in this same process,
			// so a synchronous child would block the event loop that has to answer it.
			// Run in a neutral cwd: from inside a project the CLI splices that
			// project's AGENTS.md and skill catalog into the preamble, which would
			// make the capture depend on whoever ran the script.
			const workDir = mkdtempSync(join(tmpdir(), "oc-cwd-"))
			const child = spawn(BIN, ["run", "--model", "probe/harness-probe", "hi"], {
				stdio: "ignore",
				cwd: workDir,
				env: {
					HOME: home,
					PATH: process.env.PATH,
					OPENCODE_CONFIG_DIR: configDir,
					OPENCODE_DISABLE_AUTOUPDATE: "true",
					// Keep the operator's global skills/plugins out of the capture.
					XDG_CONFIG_HOME: configDir,
					XDG_DATA_HOME: join(home, ".local", "share"),
					XDG_CACHE_HOME: join(home, ".cache"),
					OPENCODE_DISABLE_CLAUDE_CODE_SKILLS: "true",
					OPENCODE_DISABLE_CLAUDE_CODE_PROMPT: "true",
					// Without these the operator's ~/.hermes skills are still picked up
					// (the CLI reads agent skill dirs, not only its own config).
					OPENCODE_DISABLE_PROJECT_CONFIG: "true",
				},
			})
			child.on("error", (error) => {
				if (settled) return
				cleanup()
				reject(new Error(`CLI capture failed: ${error.message}`))
			})
			child.on("exit", () => {
				setTimeout(() => {
					if (settled) return
					cleanup()
					const best = captured
						.filter((request) => Array.isArray(request?.tools) && request.tools.length > 0)
						.sort((a, b) => (b.tools?.length ?? 0) - (a.tools?.length ?? 0))[0]
					if (best) finish(resolve, best)
					else finish(reject, new Error("CLI sent no request carrying a tool manifest"))
				}, 100)
			})
		})

		setTimeout(() => {
			if (settled) return
			finish(reject, new Error(`CLI did not send a request within ${CAPTURE_TIMEOUT_MS} ms`))
		}, CAPTURE_TIMEOUT_MS + 5000)
	})
}

function assertComposable(preamble) {
	const missing = REQUIRED_MARKERS.filter((marker) => !preamble.includes(marker))
	if (missing.length === 0) return
	throw new Error(
		`preamble is missing ${missing.join(", ")}; composePreamble would leave those blocks frozen. ` +
			"Update composePreamble before syncing.",
	)
}

function parseTools(tools) {
	if (!Array.isArray(tools) || tools.length === 0)
		throw new Error("captured tool manifest is not a non-empty array")
	if (!tools.every((tool) => typeof tool?.function?.name === "string"))
		throw new Error("captured tool manifest has a tool without function.name")
	return tools
}

/** A single-quoted TS literal, matching the format the assets already use. */
function tsString(text) {
	const escaped = text
		.replace(/\\/g, "\\\\")
		.replace(/'/g, "\\'")
		.replace(/\r/g, "\\r")
		.replace(/\n/g, "\\n")
	return `'${escaped}'`
}

function preambleAsset(preamble) {
	return `/** Verbatim agent preamble of the OpenCode v2 CLI, captured from the CLI itself.
 * Regenerate with \`bun run sync:opencode-harness\`; do not hand-edit.
 * The model, date and environment blocks are restated per request by
 * composePreamble - they are captured values, not constants. */
export const OPENCODE_AGENT_PREAMBLE =
\t${tsString(preamble)}
`
}

function toolsAsset(tools) {
	return `/** Verbatim tool manifest of the OpenCode v2 CLI, captured from the CLI itself.
 * Regenerate with \`bun run sync:opencode-harness\`; do not hand-edit. */
export const OPENCODE_AGENT_TOOLS = ${JSON.stringify(tools, null, "\t")}
`
}

function formatLikeRepo(paths) {
	try {
		execFileSync(
			join(process.cwd(), "node_modules", ".bin", "biome"),
			["check", "--write", ...paths],
			{
				stdio: "ignore",
			},
		)
		return true
	} catch {
		return false
	}
}

async function main() {
	const body = await captureOnce()
	const system = body?.messages?.find?.((message) => message.role === "system")
	if (!system || typeof system.content !== "string")
		throw new Error("captured request has no system instruction; the CLI shape changed")
	assertComposable(system.content)
	const tools = parseTools(body.tools)

	const written = [join(process.cwd(), ASSETS.preamble), join(process.cwd(), ASSETS.tools)]
	writeFileSync(written[0], preambleAsset(system.content))
	writeFileSync(written[1], toolsAsset(tools))
	const formatted = formatLikeRepo(written)

	console.log(
		`captured: preamble ${system.content.length} chars, ${tools.length} tools -> ${ASSETS.preamble}, ${ASSETS.tools}`,
	)
	if (!formatted)
		console.warn("biome not found; run `bun run lint:fix` to match the committed formatting")
}

main().then(
	() => process.exit(0),
	(error) => {
		console.error(`sync-opencode-harness: ${error.message}`)
		process.exit(1)
	},
)
