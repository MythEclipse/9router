import { describe, expect, it } from "vitest"
import {
	activeHosts,
	addEntries,
	detectEol,
	parseLine,
	removeEntries,
} from "../../scripts/mitm-hosts.ts"

const BASE = "127.0.0.1\tlocalhost\n::1\tlocalhost\n"
const AG = ["daily-cloudcode-pa.googleapis.com", "cloudcode-pa.googleapis.com"]
const AG_BLOCK =
	"127.0.0.1 daily-cloudcode-pa.googleapis.com\n127.0.0.1 cloudcode-pa.googleapis.com\n"

describe("mitm-hosts", () => {
	it("appends the entries and is idempotent", () => {
		const once = addEntries(BASE, AG)
		expect(once).toBe(BASE + AG_BLOCK)
		// Re-running must not duplicate: the dashboard and this script can both add.
		expect(addEntries(once, AG)).toBe(once)
	})

	it("round-trips back to the original file", () => {
		expect(removeEntries(addEntries(BASE, AG), AG)).toBe(BASE)
	})

	it("fills in only the missing host", () => {
		const partial = `${BASE}127.0.0.1 daily-cloudcode-pa.googleapis.com\n`
		expect(addEntries(partial, AG)).toBe(BASE + AG_BLOCK)
	})

	it("corrects a host pointing at a stale address instead of duplicating it", () => {
		const stale = `${BASE}10.9.9.9 daily-cloudcode-pa.googleapis.com\n`
		const fixed = addEntries(stale, AG)
		expect(fixed).toBe(BASE + AG_BLOCK)
		expect(fixed).not.toContain("10.9.9.9")
	})

	it("keeps sibling names on a shared line when removing", () => {
		const shared = `${BASE}127.0.0.1 daily-cloudcode-pa.googleapis.com keepme.example\n`
		expect(removeEntries(shared, AG)).toBe(`${BASE}127.0.0.1 keepme.example\n`)
	})

	it("preserves comments, including a commented-out entry", () => {
		const commented = `# my hosts\n${BASE}#127.0.0.1 daily-cloudcode-pa.googleapis.com\n`
		expect(addEntries(commented, AG).startsWith("# my hosts\n")).toBe(true)
		// A commented entry is a user note, not an active mapping: it stays and a
		// real line is added beside it.
		const out = addEntries(commented, AG)
		expect(out).toContain("#127.0.0.1 daily-cloudcode-pa.googleapis.com\n")
		expect(activeHosts(out, AG)).toEqual(AG)
	})

	it("does not count a commented-out entry as active", () => {
		expect(activeHosts(`${BASE}#127.0.0.1 daily-cloudcode-pa.googleapis.com\n`, AG)).toEqual([])
	})

	it("is a no-op when removing entries that are absent", () => {
		expect(removeEntries(BASE, AG)).toBe(BASE)
	})

	it("handles an empty file without emitting a leading blank line", () => {
		expect(addEntries("", AG)).toBe(AG_BLOCK)
		expect(removeEntries("", AG)).toBe("")
	})

	it("keeps the CRLF endings of a Windows hosts file", () => {
		const crlf = "127.0.0.1\tlocalhost\r\n"
		expect(detectEol(crlf)).toBe("\r\n")
		expect(addEntries(crlf, ["x.test"])).toBe(`${crlf}127.0.0.1 x.test\r\n`)
	})

	it("leaves untouched lines byte-identical, tabs included", () => {
		expect(addEntries(BASE, AG).startsWith(BASE)).toBe(true)
	})

	it("parses address and names, ignoring comments", () => {
		expect(parseLine("127.0.0.1 a.test b.test # note")).toEqual({
			address: "127.0.0.1",
			names: ["a.test", "b.test"],
		})
		expect(parseLine("# just a comment")).toBeNull()
		expect(parseLine("   ")).toBeNull()
	})
})
