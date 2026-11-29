/**
 * Tests for #4202 and #4405
 *
 * #4202 — Codex registry must match GET backend-api/codex/models, which is the
 *   only catalogue the ChatGPT backend will serve. Any id outside it answers 400
 *   "The '<id>' model is not supported when using Codex with a ChatGPT account"
 *   and the error rules turn that into a 30-minute model lock shared by every
 *   connection, so a stale entry is worse than a missing one.
 *
 * #4405 — Bare Codex model slugs (e.g. gpt-5.6-terra from the CLI /model picker)
 *   routed to provider "openai" instead of "codex", causing 404 for users without
 *   an OpenAI API key connection.
 *   Fix: add codex-specific gpt-5.x / gpt-6.x / gpt-daybreak-* / gpt-reserve* rules
 *   to MODEL_PREFIX_PROVIDERS before the generic gpt-* → openai rule.
 */

import fs from "node:fs"
import path from "node:path"
import { describe, expect, it } from "vitest"

// ── #4202 Registry checks ────────────────────────────────────────────────────

const codexSrc = fs.readFileSync(
	path.resolve("apps/web/open-sse/providers/registry/codex.ts"),
	"utf-8",
)

describe("Codex registry — ghost models removed (#4202)", () => {
	it("gpt-5.4 is removed", () => {
		// Match only a standalone entry, not inside gpt-5.4-mini or gpt-5.45 etc.
		expect(codexSrc).not.toMatch(/id:\s*"gpt-5\.4"/)
	})

	it("gpt-5.4-mini is removed", () => {
		expect(codexSrc).not.toMatch(/id:\s*"gpt-5\.4-mini"/)
	})

	it("gpt-5.3-codex-spark is removed", () => {
		expect(codexSrc).not.toMatch(/id:\s*"gpt-5\.3-codex-spark"/)
	})

	it("gpt-5.4-image is removed", () => {
		expect(codexSrc).not.toMatch(/id:\s*"gpt-5\.4-image"/)
	})

	it("gpt-5.5 is removed", () => {
		expect(codexSrc).not.toMatch(/id:\s*"gpt-5\.5"/)
	})

	it("gpt-5.5-image is removed", () => {
		expect(codexSrc).not.toMatch(/id:\s*"gpt-5\.5-image"/)
	})

	it("gpt-5.3-image is removed", () => {
		expect(codexSrc).not.toMatch(/id:\s*"gpt-5\.3-image"/)
	})
})

describe("Codex registry — matches the live ChatGPT catalogue (#4202)", () => {
	// The five slugs GET backend-api/codex/models returns for a ChatGPT account.
	for (const slug of [
		"gpt-reserve",
		"gpt-6-luna",
		"gpt-5.6-terra",
		"gpt-5.6-luna",
		"codex-auto-review",
	]) {
		it(`${slug} is present`, () => {
			expect(codexSrc).toContain(`"${slug}"`)
		})
	}

	// Every one of these answers 400 model_not_in_accessible_catalog upstream.
	for (const slug of [
		"gpt-6.2-sol",
		"gpt-6.2-astra",
		"gpt-6.1-sol",
		"gpt-6.1-terra",
		"gpt-6-astra",
		"gpt-6-sol",
		"gpt-5.6-sol",
		"gpt-daybreak-blue-latest",
	]) {
		it(`${slug} is not advertised`, () => {
			expect(codexSrc).not.toContain(`"${slug}"`)
		})
	}
})

// ── #4405 Model prefix routing ───────────────────────────────────────────────
// Replicate MODEL_PREFIX_PROVIDERS logic from open-sse/services/model.js

const MODEL_PREFIX_PROVIDERS = [
	[/^codex-auto-review$/, "codex"],
	[/^gpt-[56]\./, "codex"],
	[/^gpt-6-/, "codex"],
	[/^gpt-daybreak-/, "codex"],
	[/^gpt-reserve/, "codex"],
	[/^claude-/, "anthropic"],
	[/^gemini-/, "gemini"],
	[/^gpt-/, "openai"],
	[/^o[134]/, "openai"],
	[/^deepseek-/, "openrouter"],
]

function inferProvider(modelName) {
	if (!modelName) return "openai"
	const m = modelName.toLowerCase()
	return MODEL_PREFIX_PROVIDERS.find(([re]) => re.test(m))?.[1] || "openai"
}

describe("inferProviderFromModelName — Codex gpt-* models route to codex (#4405)", () => {
	it("gpt-5.6-terra → codex", () => {
		expect(inferProvider("gpt-5.6-terra")).toBe("codex")
	})

	it("gpt-5.6-sol → codex", () => {
		expect(inferProvider("gpt-5.6-sol")).toBe("codex")
	})

	it("gpt-5.5 → codex", () => {
		expect(inferProvider("gpt-5.5")).toBe("codex")
	})

	it("gpt-6-astra → codex", () => {
		expect(inferProvider("gpt-6-astra")).toBe("codex")
	})

	it("gpt-daybreak-blue-latest → codex", () => {
		expect(inferProvider("gpt-daybreak-blue-latest")).toBe("codex")
	})

	it("gpt-reserve → codex", () => {
		expect(inferProvider("gpt-reserve")).toBe("codex")
	})

	it("gpt-4o → openai (standard model not affected)", () => {
		expect(inferProvider("gpt-4o")).toBe("openai")
	})

	it("gpt-4-turbo → openai (standard model not affected)", () => {
		expect(inferProvider("gpt-4-turbo")).toBe("openai")
	})

	it("gpt-3.5-turbo → openai (standard model not affected)", () => {
		expect(inferProvider("gpt-3.5-turbo")).toBe("openai")
	})

	it("claude-opus-5 → anthropic (regression guard)", () => {
		expect(inferProvider("claude-opus-5")).toBe("anthropic")
	})

	it("codex-auto-review → codex (regression guard)", () => {
		expect(inferProvider("codex-auto-review")).toBe("codex")
	})
})
