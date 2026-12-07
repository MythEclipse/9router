import {
	buildProxiedInit,
	EGRESS_PROBE_FALLBACK_URL,
	EGRESS_PROBE_URL,
	egressIpFrom,
	isBunRuntime,
	proxyProbeVerdict,
} from "9router-api/domain/proxy-egress"
import { ProxyAgent, fetch as undiciFetch } from "undici"
import { normalizeConfigString as normalizeString } from "@/lib/network/normalizeConfigString"

const DEFAULT_TEST_URL = "https://google.com/"
const DEFAULT_TIMEOUT_MS = 8000
/** The egress lookup is a second request through the same proxy; it gets its own budget. */
const EGRESS_TIMEOUT_MS = 6000

const isBun = isBunRuntime()

function getErrorMessage(err) {
	if (!err) return "Unknown error"
	const base = err?.message || String(err)
	const causeCode = err?.cause?.code || err?.code
	const causeMessage = err?.cause?.message

	if (causeMessage && causeMessage !== base) {
		return causeCode ? `${base}: ${causeMessage} (${causeCode})` : `${base}: ${causeMessage}`
	}

	if (causeCode && !base.includes(causeCode)) {
		return `${base} (${causeCode})`
	}

	return base
}

/** The fetch that honours a proxy on this runtime, and the init that carries it. */
function proxiedFetch(url, init, proxyUrl) {
	if (isBun) {
		return fetch(url, buildProxiedInit(init, proxyUrl, true) as RequestInit)
	}
	return undiciFetch(url, init)
}

/**
 * Ask an IP-echo endpoint what address it sees, through the given proxy.
 *
 * This is the half of a proxy test that a status code cannot answer. A proxy that is
 * silently not applied — config ignored, direct dial, a chained hop that dropped the
 * tunnel — answers `200` from the host's own address, and the operator configured a
 * proxy precisely to change that address.
 *
 * Two endpoints are tried because the operator is often testing a path *because*
 * something is broken; a single third-party host being down must not read as a broken
 * proxy. The first answer that yields a valid address wins, and every failure is
 * reported when none does.
 */
async function fetchEgressIp(dispatcher, proxyUrl, signal) {
	const attempts = []
	for (const url of [EGRESS_PROBE_URL, EGRESS_PROBE_FALLBACK_URL]) {
		try {
			const res = await proxiedFetch(
				url,
				{
					method: "GET",
					dispatcher,
					signal,
					headers: { Accept: "application/json", "User-Agent": "9Router" },
				},
				proxyUrl,
			)
			if (!res.ok) {
				attempts.push(`${new URL(url).host} answered ${res.status}`)
				continue
			}
			const ip = egressIpFrom(await res.text())
			if (ip) return { ip, error: null }
			attempts.push(`${new URL(url).host} answered without an address`)
		} catch (err) {
			const reason = err?.name === "AbortError" ? "timed out" : getErrorMessage(err)
			attempts.push(`${new URL(url).host}: ${reason}`)
		}
	}
	return { ip: null, error: attempts.join("; ") || "Egress IP lookup failed" }
}

/**
 * The address this host egresses from, asked directly — no proxy.
 *
 * The comparison a proxy test makes needs both sides: the address the target saw through
 * the proxy, and the address it sees without one. Without the second, "the egress changed"
 * cannot be decided, and a proxy that is configured but not applied looks identical to one
 * that works.
 *
 * Fail-open: any failure returns null. The proxy test already succeeded at this point, so a
 * failed direct lookup must not turn a working proxy into a failed test — it only leaves
 * the comparison undecided, which the caller reports as `null`.
 */
export async function fetchDirectEgressIp(): Promise<string | null> {
	const controller = new AbortController()
	const timer = setTimeout(() => controller.abort(), EGRESS_TIMEOUT_MS)
	try {
		for (const url of [EGRESS_PROBE_URL, EGRESS_PROBE_FALLBACK_URL]) {
			try {
				const res = await undiciFetch(url, {
					method: "GET",
					signal: controller.signal,
					headers: { Accept: "application/json", "User-Agent": "9Router" },
				})
				if (!res.ok) continue
				const ip = egressIpFrom(await res.text())
				if (ip) return ip
			} catch {
				// Try the fallback, then give up: this lookup is advisory.
			}
		}
		return null
	} finally {
		clearTimeout(timer)
	}
}

export async function testProxyUrl({
	proxyUrl,
	testUrl,
	timeoutMs,
}: {
	proxyUrl?: string
	testUrl?: string
	timeoutMs?: number
} = {}): Promise<{
	ok: boolean
	status?: number
	statusText?: string
	url?: string
	elapsedMs?: number
	error?: string
	egressIp?: string | null
	egressIpError?: string | null
}> {
	const normalizedProxyUrl = normalizeString(proxyUrl)
	if (!normalizedProxyUrl) {
		return { ok: false, status: 400, error: "proxyUrl is required" }
	}

	const normalizedTestUrl = normalizeString(testUrl) || DEFAULT_TEST_URL
	const timeoutMsRaw = Number(timeoutMs)
	const normalizedTimeoutMs =
		Number.isFinite(timeoutMsRaw) && timeoutMsRaw > 0
			? Math.min(timeoutMsRaw, 30000)
			: DEFAULT_TIMEOUT_MS

	let dispatcher

	try {
		// Only Node needs the dispatcher; constructing it under Bun would be dead
		// weight that also suggests the proxy is being honoured when it is not.
		if (!isBun) {
			try {
				dispatcher = new ProxyAgent({ uri: normalizedProxyUrl })
			} catch (err) {
				return {
					ok: false,
					status: 400,
					error: `Invalid proxy URL: ${err?.message || String(err)}`,
				}
			}
		}

		const controller = new AbortController()
		const startedAt = Date.now()
		const timer = setTimeout(() => controller.abort(), normalizedTimeoutMs)

		try {
			const res = await proxiedFetch(
				normalizedTestUrl,
				{
					method: "HEAD",
					dispatcher,
					signal: controller.signal,
					headers: {
						"User-Agent": "9Router",
					},
				},
				normalizedProxyUrl,
			)

			const elapsedMs = Date.now() - startedAt

			// The egress lookup runs on the same path, so it proves the same route: if
			// the proxy is carrying traffic, this address is the proxy's. Its own
			// controller keeps a slow IP endpoint from eating the reach timeout that
			// already succeeded.
			const egressController = new AbortController()
			const egressTimer = setTimeout(() => egressController.abort(), EGRESS_TIMEOUT_MS)
			let egress: { ip: string | null; error: string | null } = { ip: null, error: null }
			try {
				egress = await fetchEgressIp(dispatcher, normalizedProxyUrl, egressController.signal)
			} finally {
				clearTimeout(egressTimer)
			}

			return {
				...proxyProbeVerdict({
					ok: res.ok,
					status: res.status,
					statusText: res.statusText,
					url: normalizedTestUrl,
					elapsedMs,
					egressIp: egress.ip,
					egressIpError: egress.error,
				}),
				// Preserved for the existing callers that read the raw probe shape.
				statusText: res.statusText,
			}
		} catch (err) {
			const message = err?.name === "AbortError" ? "Proxy test timed out" : getErrorMessage(err)
			return { ok: false, status: 500, error: message }
		} finally {
			clearTimeout(timer)
		}
	} finally {
		try {
			await dispatcher?.close?.()
		} catch {
			// ignore
		}
	}
}
