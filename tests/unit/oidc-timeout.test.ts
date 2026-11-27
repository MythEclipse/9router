import { afterEach, describe, expect, it, vi } from "vitest"
import {
	exchangeOidcCode,
	fetchOidcDiscovery,
	probeOidcClientSecret,
} from "../../packages/auth/src/oidc.js"

const originalFetch = globalThis.fetch

afterEach(() => {
	globalThis.fetch = originalFetch
	vi.restoreAllMocks()
})

describe("OIDC fetch timeout signals", () => {
	it("passes an AbortSignal timeout to discovery, token exchange, and secret probe", async () => {
		const seenSignals: Array<AbortSignal | undefined> = []
		globalThis.fetch = vi.fn().mockImplementation((url: string, init?: RequestInit) => {
			seenSignals.push(init?.signal ?? undefined)
			if (url.includes("openid-configuration")) {
				return Promise.resolve(
					Response.json({
						authorization_endpoint: "https://idp.example.com/auth",
						token_endpoint: "https://idp.example.com/token",
					}),
				)
			}
			return Promise.resolve(Response.json({ access_token: "ok" }))
		}) as unknown as typeof fetch

		await fetchOidcDiscovery("https://idp.example.com")
		await exchangeOidcCode({
			tokenEndpoint: "https://idp.example.com/token",
			clientId: "cid",
			clientSecret: "csec",
			code: "code",
			redirectUri: "https://app.example.com/cb",
			codeVerifier: "ver",
		})
		await probeOidcClientSecret({
			tokenEndpoint: "https://idp.example.com/token",
			clientId: "cid",
			clientSecret: "csec",
			redirectUri: "https://app.example.com/cb",
		})

		expect(seenSignals).toHaveLength(3)
		for (const sig of seenSignals) {
			expect(sig).toBeInstanceOf(AbortSignal)
			expect(sig?.aborted).toBe(false)
		}
	})
})
