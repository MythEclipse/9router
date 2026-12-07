/**
 * The proxy-test endpoint answers one question — "does this proxy URL actually reach that URL?" —
 * and the interesting part is what it answers when the answer is no.
 *
 * - **The failure status belongs to the probe, not to us.** A proxy that answers `407 Proxy
 *   Authentication Required` is telling the operator something precise. Flattening that into a
 *   `500` ("our server broke") sends them to look at the wrong machine.
 * - **Only a probe that reported no status at all becomes a 500.** That is the one case where
 *   nothing upstream said anything, so the failure genuinely is ours.
 * - **A timeout is not a 500 either.** An aborted probe is a result: the proxy did not answer in
 *   time, which is exactly what the operator wanted to find out.
 *
 * This module holds those verdicts as named things so the route reads as prose. The probe itself
 * (`testProxyUrl`) stays where it is — it owns sockets and undici, and neither belongs here.
 */

import { egressChanged } from "./proxy-egress"

/** What a completed probe reports. Every field is optional because the probe is a network call. */
export interface ProxyProbeResult {
	readonly ok?: boolean
	readonly status?: number
	readonly statusText?: string
	readonly url?: string
	readonly elapsedMs?: number
	readonly error?: string
	/**
	 * The address the target saw, when the probe could obtain it.
	 *
	 * A status code says the hop completed; it does not say the request left from the
	 * proxy. A proxy that is silently not applied answers `200` from the host's own
	 * address, and the operator configured a proxy precisely to change that address — so
	 * this field, not the status, is the evidence the proxy is doing its job.
	 */
	readonly egressIp?: string | null
	/** Why the address could not be obtained, when it could not. */
	readonly egressIpError?: string | null
}

/** What the route answers: a body and the status to send it with. */
export interface ProxyProbeAnswer {
	readonly status: number
	readonly body: Record<string, unknown>
}

const PROBE_FAILURE_FALLBACK_STATUS = 500
const PROBE_FAILURE_FALLBACK_MESSAGE = "Proxy test failed"

/**
 * The status to report for a probe that did not succeed.
 *
 * A numeric `status` on the result is passed through untouched — including `407`, `403` and `502`,
 * because each of those names a different upstream problem and a probe that hides them is useless.
 */
export function proxyProbeFailureStatus(result: ProxyProbeResult | null | undefined): number {
	const status = result?.status
	return typeof status === "number" ? status : PROBE_FAILURE_FALLBACK_STATUS
}

/**
 * Turn a probe result into the response the route sends.
 *
 * The body is the probe's own fields plus one derived judgement: whether the reported
 * egress address differs from the host's. That comparison is why the probe reports the
 * address at all — a proxy whose traffic still leaves from the host's own IP has not done
 * the one thing it was configured for, and the operator should not have to compare two
 * addresses by eye to notice. `null` when either address is unknown, because "unchanged"
 * is a claim that needs both.
 */
export function proxyProbeAnswer(
	result: ProxyProbeResult | null | undefined,
	hostIp?: string | null,
): ProxyProbeAnswer {
	if (result?.ok) {
		return {
			status: 200,
			body: {
				...result,
				egressChanged: egressChanged(result.egressIp, hostIp),
			},
		}
	}
	return {
		status: proxyProbeFailureStatus(result),
		body: { ok: false, error: result?.error || PROBE_FAILURE_FALLBACK_MESSAGE },
	}
}

/**
 * The message for a probe that threw instead of returning.
 *
 * `AbortError` is the probe's own timeout firing, so it gets the sentence the operator expects
 * rather than the platform's "The operation was aborted".
 */
export function proxyProbeErrorMessage(error: unknown): string {
	if (error instanceof Error) {
		return error.name === "AbortError" ? "Proxy test timed out" : error.message
	}
	return String(error)
}
