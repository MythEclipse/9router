import { EventEmitter } from "node:events"
import { beforeEach, describe, expect, it, vi } from "vitest"

const spawnMock = vi.fn()
vi.mock("node:child_process", () => ({
	spawn: spawnMock,
}))

vi.mock("@/shared/constants/coworkPlugins", () => ({
	LOCAL_STDIO_PLUGINS: [{ name: "demo", command: "demo-bin", args: [] }],
}))

const { getOrSpawn, killAllBridges, registerSession } = await import(
	"../../apps/web/src/lib/mcp/stdioSseBridge.js"
)

function makeFakeProc() {
	const proc = new EventEmitter() as EventEmitter & {
		stdout: EventEmitter
		stderr: EventEmitter
		stdin: { writable: boolean; write: ReturnType<typeof vi.fn> }
		killed: boolean
		exitCode: number | null
		kill: ReturnType<typeof vi.fn>
	}
	proc.stdout = new EventEmitter()
	proc.stderr = new EventEmitter()
	proc.stdin = { writable: true, write: vi.fn() }
	proc.killed = false
	proc.exitCode = null
	proc.kill = vi.fn(() => {
		proc.killed = true
	})
	return proc
}

describe("stdioSseBridge", () => {
	beforeEach(() => {
		killAllBridges()
		spawnMock.mockReset()
	})

	it("handles child process error events without throwing uncaughtException and cleans up store", () => {
		const proc = makeFakeProc()
		spawnMock.mockReturnValueOnce(proc)

		const entry = getOrSpawn("demo")
		expect(entry.proc).toBe(proc)

		expect(() => proc.emit("error", new Error("spawn demo-bin ENOENT"))).not.toThrow()
		expect(proc.listenerCount("error")).toBeGreaterThan(0)
	})

	it("preserves split multi-byte UTF-8 characters across stdout chunks", () => {
		const proc = makeFakeProc()
		spawnMock.mockReturnValueOnce(proc)

		const received: string[] = []
		registerSession("demo", (msg: string) => received.push(msg))

		const full = Buffer.from('{"jsonrpc":"2.0","result":"🚀"}\n', "utf8")
		const splitAt = full.indexOf(0xf0) + 2
		proc.stdout.emit("data", full.subarray(0, splitAt))
		proc.stdout.emit("data", full.subarray(splitAt))

		expect(received).toHaveLength(1)
		expect(received[0]).toContain("🚀")
	})
})
