/**
 * What a proxy probe reports back, and which part of the answer is evidence.
 *
 * A proxy test has two questions, and they are different questions:
 *
 *   1. **Does the proxy dial?** A status code answers this. `200` means the hop
 *      completed and the target answered.
 *   2. **Which IP did the target see?** A status code says nothing about this.
 *      A proxy that is silently not applied — the config was ignored, the
 *      upstream went direct, a chained hop dropped the tunnel — answers `200`
 *      from the host's own address. The operator asked for a proxy precisely to
 *      change that address, so the egress IP is the only field that proves the
 *      proxy did its job.
 *
 * A healthy-looking test that never reported the egress IP is how a pool sits
 * `active` while every request spends the host's own address. So the IP is
 * captured whenever the probe can obtain it, and its absence is reported as
 * absent rather than silently omitted.
 */

/** Where the probe asks for the caller's own IP. Answers `{"origin": "1.2.3.4"}`. */
export const EGRESS_PROBE_URL = "https://httpbin.org/ip"

/**
 * Fallback probe, used when the first one fails.
 *
 * Two endpoints, not one: an operator debugging an egress path is often doing it
 * because something in the path is broken, and a single third-party host being
 * down would then be reported as a broken proxy.
 */
export const EGRESS_PROBE_FALLBACK_URL = "https://api.ipify.org?format=json"

/**
 * Whether the running engine is Bun.
 *
 * Bun's `fetch` ignores undici's `dispatcher`, so a `ProxyAgent` there is silently
 * dropped and the request leaves from the host's own address. That turns every proxy
 * probe into a probe of the direct connection — a dead proxy reports 200, and a pool
 * stays healthy while spending the host's IP. Bun has a native `proxy` init option
 * instead. `open-sse/utils/proxyFetch.ts` had to learn the same thing; a probe that
 * disagrees with the transport it is meant to verify is worse than no probe, because
 * it certifies a path nothing uses.
 */
export function isBunRuntime(scope: { Bun?: unknown } = globalThis as { Bun?: unknown }): boolean {
	return typeof scope.Bun !== "undefined"
}

/**
 * The fetch init that actually routes through a proxy on this engine.
 *
 * On Bun: the native `proxy` option, and **no** dispatcher — passing one would be
 * ignored while suggesting the proxy is honoured. On Node: the init unchanged, so the
 * caller's undici dispatcher carries the proxy.
 *
 * Kept as a pure function so the decision is testable on either runtime; the probe
 * itself only supplies the values.
 */
export function buildProxiedInit<T extends Record<string, unknown>>(
	init: T,
	proxyUrl: string,
	bun: boolean,
): T & { proxy?: string } {
	if (!bun) return init
	const { dispatcher: _ignored, ...rest } = init
	return { ...rest, proxy: proxyUrl } as T & { proxy?: string }
}

/**
 * Pull the address out of either probe's answer.
 *
 * Both endpoints answer JSON but with different shapes — httpbin nests it under
 * `origin`, ipify under `ip` — and httpbin returns a comma-separated list when
 * the request went through more than one hop (`"1.2.3.4, 5.6.7.8"`). The first
 * entry is the one the target saw first, which is the client's own egress.
 *
 * Returns null for anything that does not look like an address, so a captive
 * portal's HTML never becomes an "egress IP".
 */
export function egressIpFrom(body: string): string | null {
	if (!body) return null
	let parsed: unknown
	try {
		parsed = JSON.parse(body)
	} catch {
		return null
	}
	if (!parsed || typeof parsed !== "object") return null
	const raw =
		(parsed as { origin?: unknown; ip?: unknown }).origin ?? (parsed as { ip?: unknown }).ip
	if (typeof raw !== "string") return null
	const first = raw.split(",")[0].trim()
	if (!isIpAddress(first)) return null
	// Stored without brackets: the brackets are an IPv6 URL notation, not part of
	// the address, and callers compare these strings to decide whether the egress
	// address changed.
	return first.startsWith("[") && first.endsWith("]") ? first.slice(1, -1) : first
}

/**
 * Whether a string is an IPv4 or IPv6 literal.
 *
 * Deliberately strict and small: this only decides whether to *show* a value as
 * an address. An IPv6 form is accepted with or without brackets, since some
 * endpoints wrap it.
 */
export function isIpAddress(value: string): boolean {
	if (!value) return false
	const unbracketed = value.startsWith("[") && value.endsWith("]") ? value.slice(1, -1) : value

	// IPv4: four dotted decimal octets, each 0-255, no leading-zero ambiguity.
	const v4 = unbracketed.split(".")
	if (v4.length === 4) {
		return v4.every((part) => /^\d{1,3}$/.test(part) && Number(part) <= 255)
	}

	// IPv6: at least two colons, hex digits and colons only, one optional "::".
	if (!unbracketed.includes(":")) return false
	if (!/^[0-9a-fA-F:]+$/.test(unbracketed)) return false
	const doubleColons = unbracketed.split("::").length - 1
	if (doubleColons > 1) return false
	const groups = unbracketed.split(":")
	// A full form has 8 groups; "::" collapses runs, so only bound the count.
	const nonEmpty = groups.filter(Boolean)
	if (nonEmpty.length > 8) return false
	return nonEmpty.every((group) => /^[0-9a-fA-F]{1,4}$/.test(group))
}

/**
 * Whether two addresses are the same host.
 *
 * Compared as strings after stripping IPv6 brackets, because the point of the
 * comparison is "did the address change?", and any normalisation beyond that
 * would be a claim this module cannot back.
 */
export function sameAddress(a: string | null | undefined, b: string | null | undefined): boolean {
	if (!a || !b) return false
	const strip = (value: string) =>
		(value.startsWith("[") && value.endsWith("]") ? value.slice(1, -1) : value).toLowerCase()
	return strip(a) === strip(b)
}

/**
 * The verdict a proxy test reports.
 *
 * `egressIp` is the address the target saw. When the probe could not obtain one,
 * the field is null and `egressIpError` says why — a test that silently omits it
 * looks identical to one that reported it, and the operator cannot tell whether
 * the proxy changed their address.
 */
export interface ProxyProbeVerdict {
	readonly ok: boolean
	readonly status: number | null
	readonly statusText: string | null
	readonly url: string
	readonly elapsedMs: number
	readonly egressIp: string | null
	readonly egressIpError: string | null
}

/**
 * Build the verdict from the pieces the probe collected.
 *
 * `ok` requires a reachable proxy AND an egress address: a proxy that answers
 * but whose address cannot be determined has not demonstrated that it carries
 * traffic. The distinction matters in the dashboard, where "reachable" is the
 * weaker claim.
 */
export function proxyProbeVerdict({
	ok,
	status,
	statusText,
	url,
	elapsedMs,
	egressIp,
	egressIpError,
}: {
	ok: boolean
	status?: number | null
	statusText?: string | null
	url: string
	elapsedMs: number
	egressIp?: string | null
	egressIpError?: string | null
}): ProxyProbeVerdict {
	return {
		ok: ok === true,
		status: typeof status === "number" ? status : null,
		statusText: statusText || null,
		url,
		elapsedMs: Math.max(0, Math.round(elapsedMs)),
		egressIp: egressIp || null,
		egressIpError: egressIp ? null : egressIpError || null,
	}
}

/**
 * Whether the probe's reported address differs from the host's own.
 *
 * `null` when either side is unknown, because "unchanged" is a claim that needs
 * both. This is what lets the dashboard say "proxy active, egress 1.2.3.4"
 * instead of leaving the operator to compare addresses by eye.
 */
export function egressChanged(
	egressIp: string | null | undefined,
	hostIp: string | null | undefined,
): boolean | null {
	if (!egressIp || !hostIp) return null
	return !sameAddress(egressIp, hostIp)
}
