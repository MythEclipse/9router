import { getSessionContext } from "@9router/auth/dashboardPermissions"
import { NextResponse } from "next/server"
import { createApiClient, sessionClaimsOf } from "@/lib/orpcClient"
import { failed } from "@/lib/routeErrors"
import { getUseCases } from "@/lib/useCases"

export const dynamic = "force-dynamic"

async function client() {
	return createApiClient({
		session: sessionClaimsOf(await getSessionContext()),
		useCases: getUseCases(),
		headers: new Headers(),
	})
}

/**
 * GET /api/media-providers/tts/elevenlabs/models
 *
 * Live TTS models for the connected account (24h cached per key). The use-case answers the
 * static catalogue with `source: "static"` when there is no connection or the upstream call
 * fails, so the picker is never empty.
 */
export async function GET() {
	try {
		return NextResponse.json(await (await client()).mediaProviders.elevenlabsModels({}))
	} catch (error) {
		return failed(error, "Failed to fetch ElevenLabs models", "media-providers/tts/elevenlabs/models")
	}
}
