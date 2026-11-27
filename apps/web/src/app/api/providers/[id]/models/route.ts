/**
 * Ask the provider what models it offers.
 *
 * Delegates: which endpoint answers, how the answer is framed, and what each refusal
 * means are rules and live in `9router-api`.
 *
 * The status is still carried, not invented — a 429 from the provider reaches the
 * dashboard as a 429 so it can say "try again later", and a missing connection is a 404
 * rather than a failed fetch. `ProviderRefusal` extends `AppError` and `toORPCError` lets
 * a carried status win, so `failed()` reproduces the mapping this route used to spell out
 * by hand. The 20-second ceiling stays here because it is about *this* request's patience,
 * not about what a model list is.
 */
import { getSessionContext } from "@9router/auth/dashboardPermissions"
import { NextResponse } from "next/server"
import { getCapabilitiesForModel } from "open-sse/providers/capabilities"
import { getThinkingLevels } from "open-sse/providers/thinkingLevels"
import { createApiClient, sessionClaimsOf } from "@/lib/orpcClient"
import { failed } from "@/lib/routeErrors"
import { getUseCases } from "@/lib/useCases"

export const dynamic = "force-dynamic"

/**
 * Fill in what the provider omitted, in the field names the pickers already read.
 *
 * Live catalogues are inconsistent: commandcode reports isVL / isReasoning /
 * contextLength, cursor and zed report almost nothing. Consumers that seed a model's
 * capabilities (CLI-tool cards) would otherwise fall back to a text-only, non-reasoning
 * default for every live model. The local registry already knows most of it, so only
 * gaps are filled and nothing the provider said is overwritten.
 */
function withModelCapabilities(provider: string, models: unknown[]): unknown[] {
	if (!Array.isArray(models)) return []
	return models.map((model) => {
		const row = model as Record<string, any> | null
		const id = row?.id || row?.slug || row?.model
		if (!id) return model
		const caps = getCapabilitiesForModel(provider, id)
		const levels = getThinkingLevels(provider, id)
		return {
			...row,
			contextLength: row.contextLength ?? caps.contextWindow,
			isVL: row.isVL ?? caps.vision,
			isReasoning: row.isReasoning ?? caps.reasoning,
			...(Array.isArray(levels) && levels.length > 0 ? { thinking_levels: levels } : {}),
		}
	})
}

export async function GET(_request: Request, { params }: { params: Promise<{ id: string }> }) {
	const { id } = await params
	try {
		const client = createApiClient({
			session: sessionClaimsOf(await getSessionContext()),
			useCases: getUseCases(),
			headers: _request.headers,
		})
		const result = await client.providers.models({ id })
		return NextResponse.json({
			...result,
			models: withModelCapabilities(result.provider, result.models),
		})
	} catch (error) {
		if (error instanceof Error && error.name === "TimeoutError") {
			return NextResponse.json(
				{ error: "The provider did not answer within 20 seconds" },
				{ status: 504 },
			)
		}
		return failed(error, "Failed to fetch models", "Error fetching provider models")
	}
}
