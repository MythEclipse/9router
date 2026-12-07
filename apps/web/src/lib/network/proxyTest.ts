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
/**
 * Reached-in-order hosts for the reach probe.
 *
 * One host is not enough. A VPN exit can reach some sites promptly and stall on others — a
 * single exit was measured answering `example.com` in 2.7s and `api.ipify.org` in 3.8s while
 * `google.com` never answered inside the budget — and the probe reported that as a dead
 * proxy. The operator's proxy was carrying traffic the whole time.
 *
 * The first host that answers decides. `DEFAULT_TEST_URL` stays first so a healthy path
 * costs one request and behaves exactly as before.
 */
const REACH_PROBE_URLS = [DEFAULT_TEST_URL, "https://example.com/", "https://www.cloudflare.com/"]
/**
 * Per-candidate reach budget.
 *
 * Deliberately smaller than the caller's timeout: the point of the list is that a stalled
 * host does not consume the whole window. A healthy exit answers well inside this; a stalled
 * one is abandoned early enough for the next candidate to have a real chance.
 */
const REACH_CANDIDATE_TIMEOUT_MS = 4000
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

		const startedAt = Date.now()

		try {
			// Walk the candidates until one answers. A caller-supplied `testUrl` is a deliberate
			// choice, so it stands alone; the fallbacks only apply to the default.
			const candidates = normalizeString(testUrl) ? [normalizedTestUrl] : REACH_PROBE_URLS
			// Each candidate gets its own budget rather than a slice of one shared deadline.
			// Slicing meant a host that stalls still consumed its share and could leave the
			// next with too little: google.com stalled past a third of the budget and the
			// fallback then had ~2.6s, which this same exit needs ~2.7s to answer. A shared
			// outer deadline has the same flaw — the first stall spends it all — so the
			// per-candidate timer is the only limit, and the walk is bounded by the list.
			let res = null
			let reachedUrl = normalizedTestUrl
			let lastError = null
			for (const candidate of candidates) {
				const candidateController = new AbortController()
				const candidateTimer = setTimeout(() => candidateController.abort(), REACH_CANDIDATE_TIMEOUT_MS)
				try {
					res = await proxiedFetch(
						candidate,
						{
							method: "HEAD",
							dispatcher,
							signal: candidateController.signal,
							headers: {
								"User-Agent": "9Router",
							},
						},
						normalizedProxyUrl,
					)
					reachedUrl = candidate
					break
				} catch (err) {
					lastError = err
				} finally {
					clearTimeout(candidateTimer)
				}
			}
			if (!res) throw lastError ?? new Error("No probe host answered")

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
					url: reachedUrl,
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
		}
	} finally {
		try {
			await dispatcher?.close?.()
		} catch {
			// ignore
		}
	}
}
