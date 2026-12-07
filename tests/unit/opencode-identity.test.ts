import { describe, expect, it } from "vitest"
import {
	compareOpencodeVersion,
	hasValidOpencodeVersion,
	OPENCODE_CLIENT,
	OPENCODE_MIN_VERSION,
	OPENCODE_REQUIRED_TOOLS,
	OPENCODE_SESSION_RE,
	OPENCODE_UA,
	OPENCODE_VERSION,
	parseOpencodeVersion,
} from "../../apps/web/open-sse/config/opencodeIdentity.js"

// The free tier admits a request only when it looks like the shipping CLI. These
// assertions pin the identity to the binary: v2.4.5 (2026-12-04) builds its UA as
// `opencode/<channel>/<version>/<client>` and its session ids as ses_<12 hex><14 b62>.

describe("opencode identity", () => {
	it("builds the UA the CLI sends", () => {
		expect(OPENCODE_UA).toBe(`opencode/latest/${OPENCODE_VERSION}/${OPENCODE_CLIENT}`)
		expect(OPENCODE_UA).toMatch(/^opencode\/[a-z]+\/\d+\.\d+\.\d+\/cli$/)
	})

	it("derives the version floor from the advertised version", () => {
		expect(OPENCODE_MIN_VERSION).toBe(OPENCODE_VERSION)
	})

	it("requires the read tool and no other", () => {
		// Live probes 2026-12-07: read alone answers 200, a body with no tools 429.
		// `bash` is not a tool the CLI ships - it declares `shell`.
		expect(OPENCODE_REQUIRED_TOOLS).toEqual(["read"])
		expect(OPENCODE_REQUIRED_TOOLS).not.toContain("bash")
	})

	it("accepts a session id in the CLI's shape", () => {
		expect(OPENCODE_SESSION_RE.test("ses_0123456789ab" + "AbCdEfGhIjKlMn")).toBe(true)
		expect(OPENCODE_SESSION_RE.test("ses_short")).toBe(false)
		expect(OPENCODE_SESSION_RE.test("not-a-session")).toBe(false)
	})
})

describe("parseOpencodeVersion", () => {
	it("reads the 2.x channel form", () => {
		expect(parseOpencodeVersion("opencode/latest/2.4.5/cli")).toBe("2.4.5")
		expect(parseOpencodeVersion("opencode/beta/2.5.0/desktop")).toBe("2.5.0")
	})

	it("reads the legacy 1.17+ provider-utils form", () => {
		expect(
			parseOpencodeVersion("opencode/1.19.6 ai-sdk/provider-utils/3.0.1 runtime/bun/1.2.0"),
		).toBe("1.19.6")
	})

	it("returns null for anything else", () => {
		for (const ua of ["", "curl/8.5.0", "opencode/2.4.5", "opencode/latest/2.4/cli"]) {
			expect(parseOpencodeVersion(ua)).toBeNull()
		}
	})
})

describe("compareOpencodeVersion", () => {
	it("orders numerically, not lexically", () => {
		expect(compareOpencodeVersion("2.4.5", "2.4.5")).toBe(0)
		expect(compareOpencodeVersion("2.4.5", "2.4.10")).toBeLessThan(0)
		expect(compareOpencodeVersion("2.10.0", "2.9.9")).toBeGreaterThan(0)
	})
})

describe("hasValidOpencodeVersion", () => {
	it("forwards a UA at or above the floor", () => {
		expect(hasValidOpencodeVersion(OPENCODE_UA)).toBe(true)
		expect(hasValidOpencodeVersion("opencode/latest/99.0.0/cli")).toBe(true)
	})

	it("rejects an older client so the caller's UA is replaced", () => {
		expect(hasValidOpencodeVersion("opencode/latest/2.4.4/cli")).toBe(false)
		expect(hasValidOpencodeVersion("opencode/1.19.6 ai-sdk/provider-utils/3.0.1")).toBe(false)
	})

	it("rejects a UA that is not an OpenCode client at all", () => {
		expect(hasValidOpencodeVersion("curl/8.5.0")).toBe(false)
		expect(hasValidOpencodeVersion(null)).toBe(false)
		expect(hasValidOpencodeVersion(undefined)).toBe(false)
	})
})
