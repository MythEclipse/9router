import { proxyProbeAnswer, proxyProbeErrorMessage } from "9router-api/domain/proxy-probe"
import { NextResponse } from "next/server"
import { fetchDirectEgressIp, testProxyUrl } from "@/lib/network/proxyTest"

export const dynamic = "force-dynamic"

/**
 * POST /api/settings/proxy-test — does this proxy URL reach that URL, and from where?
 *
 * Two answers, and the second is the one the operator actually needs. A status code says the
 * hop completed; the egress address says the request left from the proxy rather than from
 * this host. A proxy that is silently not applied answers 200 from our own address, so a
 * test that reports only the status can call a dead proxy healthy.
 *
 * The status mapping lives in `domain/proxy-probe`: the probe's own status is the answer, and only a
 * probe that reported nothing at all becomes a 500.
 */
export async function POST(request: Request) {
	try {
		const body = (await request.json().catch(() => ({}))) as {
			proxyUrl?: string
			testUrl?: string
			timeoutMs?: number
			/** The caller's own address, when it already knows it — used for the comparison. */
			hostIp?: string
		}
		const result = await testProxyUrl({
			proxyUrl: body?.proxyUrl,
			testUrl: body?.testUrl,
			timeoutMs: body?.timeoutMs,
		})

		// The caller may know its own address; otherwise ask, directly. Without the
		// host's own address the comparison is undecided, and a proxy that answers but
		// leaves from this host looks exactly like one that carries the traffic.
		const hostIp = body?.hostIp || (result.ok ? await fetchDirectEgressIp() : null)

		const answer = proxyProbeAnswer(result, hostIp)
		return NextResponse.json(answer.body, { status: answer.status })
	} catch (error) {
		return NextResponse.json({ ok: false, error: proxyProbeErrorMessage(error) }, { status: 500 })
	}
}
