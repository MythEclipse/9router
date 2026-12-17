import {
	computeStreamCredentialHash,
	createSessionSubscriberResponse,
	getStreamResumeStore,
	parseStreamCursor,
} from "@/sse/services/resumableStream"

export const dynamic = "force-dynamic"

const STREAM_ID_RE = /^[a-f0-9]{16,128}$/i

function jsonError(status: number, message: string, type = "stream_resume_error") {
	return new Response(JSON.stringify({ error: { message, type } }), {
		status,
		headers: {
			"Content-Type": "application/json",
			"Access-Control-Allow-Origin": "*",
		},
	})
}

export async function OPTIONS() {
	return new Response(null, {
		headers: {
			"Access-Control-Allow-Origin": "*",
			"Access-Control-Allow-Methods": "GET, DELETE, OPTIONS",
			"Access-Control-Allow-Headers": "*",
			"Access-Control-Expose-Headers": "X-9Router-Stream-Id, X-9Router-Stream-Resume",
		},
	})
}

export async function GET(request: Request, { params }: { params: Promise<{ id: string }> }) {
	const { id } = await params
	if (!id || !STREAM_ID_RE.test(id)) {
		return jsonError(400, "Invalid stream id", "invalid_request_error")
	}

	const credentialHash = computeStreamCredentialHash(request)
	const store = getStreamResumeStore()
	const session = store.getSession(id, credentialHash)
	if (!session) {
		return jsonError(404, "Stream session not found or expired", "not_found")
	}

	const afterHeader = request.headers.get("last-event-id")
	const afterQuery = new URL(request.url).searchParams.get("after")
	const afterSeq = parseStreamCursor(afterHeader ?? afterQuery)

	if (afterSeq > 0 && afterSeq < session.evictedUpToSeq) {
		return jsonError(
			410,
			"Requested stream cursor was evicted from the replay buffer",
			"stream_buffer_evicted",
		)
	}

	return createSessionSubscriberResponse(session, afterSeq, request.signal)
}

export async function DELETE(request: Request, { params }: { params: Promise<{ id: string }> }) {
	const { id } = await params
	if (!id || !STREAM_ID_RE.test(id)) {
		return jsonError(400, "Invalid stream id", "invalid_request_error")
	}

	const credentialHash = computeStreamCredentialHash(request)
	const store = getStreamResumeStore()
	const aborted = store.abortSession(id, credentialHash)
	if (!aborted) {
		return jsonError(404, "Stream session not found or expired", "not_found")
	}

	return new Response(null, {
		status: 204,
		headers: {
			"Access-Control-Allow-Origin": "*",
		},
	})
}
