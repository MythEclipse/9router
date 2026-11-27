import { getClientIp } from "@9router/auth/loginLimiter"
import { HTTP_STATUS } from "open-sse/config/runtimeConfig"
import { handleSystemoneCore, validateSystemonePayload } from "open-sse/handlers/systemoneCore"
import REGISTRY from "open-sse/providers/registry/index"
import { handleComboChat } from "open-sse/services/combo"
import { errorResponse } from "open-sse/utils/error"
import { getCustomModels, getSettings } from "@/lib/localDb"
import { saveRequestUsage } from "@/lib/usageDb"
import { unavailableCredentialResponse } from "../services/accountFallbackLoop.ts"
import {
	clearAccountError,
	extractApiKey,
	getProviderCredentials,
	isValidApiKey,
	markAccountUnavailable,
	shouldLogAuthFailure,
	shouldTryNextAccount,
} from "../services/auth.ts"
import * as keyAccess from "../services/keyAccess.ts"
import * as modelService from "../services/model.ts"
import { checkAndRefreshToken } from "../services/tokenRefresh.ts"
import * as log from "../utils/logger.ts"

/**
 * Handle System One (Jev) decision requests for the Next.js server.
 * Follows the same auth + account-fallback pattern as handleEmbeddings.
 *
 * @param {Request} request
 */
export async function handleSystemone(request) {
	let body
	try {
		body = await request.json()
	} catch {
		log.warn("SYSTEMONE", "Invalid JSON body")
		return errorResponse(HTTP_STATUS.BAD_REQUEST, "Invalid JSON body")
	}

	const url = new URL(request.url)
	const modelStr = body.model

	log.request("POST", `${url.pathname} | ${modelStr}`)

	// Log API key (masked)
	const apiKey = extractApiKey(request)
	if (apiKey) {
		log.debug("AUTH", `API Key: ${log.maskKey(apiKey)}`)
	} else {
		log.debug("AUTH", "No API key provided (local mode)")
	}

	// Enforce API key if enabled in settings
	const settings = await getSettings()
	if (settings.requireApiKey) {
		if (!apiKey) {
			if (shouldLogAuthFailure("systemone", getClientIp(request), null)) {
				log.warn("AUTH", "Missing API key (requireApiKey=true)")
			}
			return errorResponse(HTTP_STATUS.UNAUTHORIZED, "Missing API key")
		}
		const valid = await isValidApiKey(apiKey)
		if (!valid) {
			if (shouldLogAuthFailure("systemone", getClientIp(request), apiKey.slice(0, 8))) {
				log.warn("AUTH", "Invalid API key (requireApiKey=true)")
			}
			return errorResponse(HTTP_STATUS.UNAUTHORIZED, "Invalid API key")
		}
	}

	if (!modelStr) {
		log.warn("SYSTEMONE", "Missing model")
		return errorResponse(HTTP_STATUS.BAD_REQUEST, "Missing model")
	}
	// `state` is canonical; `input` is the same field on lanes that renamed it (Google).
	// Presence only - the core handler does the real normalization.
	if (
		(body.state === undefined || body.state === null) &&
		(body.input === undefined || body.input === null)
	) {
		return errorResponse(HTTP_STATUS.BAD_REQUEST, "Missing required field: state")
	}
	// Per-key access control: requested target, before combo expansion.
	const keyCtx = await keyAccess.getKeyAccessContext(request)
	if (typeof keyAccess.enforceKeyAccess === "function") {
		const keyAccessDenied = await keyAccess.enforceKeyAccess(keyCtx, modelStr)
		if (keyAccessDenied) return keyAccessDenied
	}

	// Combo expansion: model may be a combo name → run fallback/round-robin across models
	const comboModels =
		typeof modelService.getComboModels === "function"
			? await modelService.getComboModels(modelStr)
			: null
	if (comboModels) {
		const comboStrategies = settings.comboStrategies || {}
		const comboStrategy =
			comboStrategies[modelStr]?.fallbackStrategy || settings.comboStrategy || "fallback"
		const comboStickyLimit = settings.comboStickyRoundRobinLimit
		log.info(
			"SYSTEMONE",
			`Combo "${modelStr}" with ${comboModels.length} models (strategy: ${comboStrategy}, sticky: ${comboStickyLimit})`,
		)
		return handleComboChat({
			body,
			models: comboModels,
			handleSingleModel: (b, m) => handleSingleModelSystemone(b, m, apiKey, url.pathname, keyCtx),
			log,
			comboName: modelStr,
			comboStrategy,
			comboStickyLimit,
			autoSwitch: false,
		})
	}

	return handleSingleModelSystemone(body, modelStr, apiKey, url.pathname, keyCtx)
}

/**
 * The upstreamModelId a custom System One model declared, when one exists.
 *
 * The provider may arrive as a registry id or as any of its aliases, so every accepted
 * spelling is checked. A store failure falls back to static registry metadata rather
 * than failing the request.
 */
async function resolveCustomUpstreamModelId(provider, model) {
	try {
		const entry = REGISTRY.find((r) => r.id === provider || r.alias === provider)
		const accepted = new Set(
			[provider, entry?.id, entry?.alias, entry?.uiAlias, ...(entry?.aliases || [])].filter(Boolean),
		)
		const hit = (await getCustomModels()).find(
			(c) =>
				c &&
				c.type === "systemone" &&
				accepted.has(c.providerAlias) &&
				c.id === model &&
				typeof c.upstreamModelId === "string" &&
				c.upstreamModelId.trim(),
		)
		return hit ? String(hit.upstreamModelId).trim() : null
	} catch {
		return null
	}
}

async function handleSingleModelSystemone(body, modelStr, apiKey, endpoint, keyCtx) {
	const modelInfo = await modelService.getModelInfo(modelStr)
	if (!modelInfo.provider) {
		log.warn("SYSTEMONE", "Invalid model format", { model: modelStr })
		return errorResponse(HTTP_STATUS.BAD_REQUEST, "Invalid model format")
	}

	const { provider, model } = modelInfo

	// A custom System One model may carry its own upstreamModelId (the short selector
	// Cloudflare expects). Registry metadata cannot know it, so it is read from the store.
	const customUpstreamModelId = await resolveCustomUpstreamModelId(provider, model)
	const payloadError = validateSystemonePayload(body, provider, model)
	if (payloadError) return errorResponse(HTTP_STATUS.BAD_REQUEST, payloadError)

	// Per-key access control for direct models
	if (typeof keyAccess.enforceKeyAccessResolved === "function") {
		const keyAccessDenied = await keyAccess.enforceKeyAccessResolved(
			keyCtx,
			modelStr,
			provider,
			model,
		)
		if (keyAccessDenied) return keyAccessDenied
	}

	if (modelStr !== `${provider}/${model}`) {
		log.info("ROUTING", `${modelStr} → ${provider}/${model}`)
	} else {
		log.info("ROUTING", `Provider: ${provider}, Model: ${model}`)
	}

	// Credential + fallback loop (mirrors handleEmbeddings)
	const excludeConnectionIds = new Set<string>()
	// Proxy pools already tried in THIS request (no-auth rotation strategies).
	const excludePoolIds = new Set<string>()
	let lastError = null
	let lastStatus = null

	while (true) {
		const credentials = await getProviderCredentials(provider, excludeConnectionIds, model, {
			excludePoolIds,
		})

		// All accounts unavailable
		const unavailable = unavailableCredentialResponse({
			credentials,
			excludeConnectionIds,
			lastError,
			lastStatus,
			subject: provider,
			label: "SYSTEMONE",
			cooldownSubject: `${provider}/${model}`,
		})
		if (unavailable) return unavailable

		log.info("AUTH", `\x1b[32mUsing ${provider} account: ${credentials.connectionName}\x1b[0m`)

		const refreshedCredentials = await checkAndRefreshToken(provider, credentials)

		const result = await handleSystemoneCore({
			body,
			modelInfo: {
				provider,
				model,
				...(customUpstreamModelId ? { upstreamModelId: customUpstreamModelId } : {}),
			},
			credentials: refreshedCredentials,
			log,
			onRequestSuccess: async () => {
				await clearAccountError(credentials.connectionId, credentials, model)
			},
		})

		if (result.success === true) {
			if (result.usage) {
				saveRequestUsage({
					provider,
					model,
					connectionId: credentials.connectionId,
					apiKey,
					endpoint,
					tokens: {
						...result.usage,
						total_tokens: result.usage.prompt_tokens + result.usage.completion_tokens,
					},
					status: "success",
				}).catch(() => {})
			}
			return result.response
		}

		const proxyPoolId = credentials.providerSpecificData?.connectionProxyPoolId
		const { shouldFallback } = await markAccountUnavailable(
			credentials.connectionId,
			result.status,
			result.error,
			provider,
			model,
			null,
			{
				excludePoolIds,
				proxyPoolId: typeof proxyPoolId === "string" ? proxyPoolId : null,
			},
		)

		if (shouldTryNextAccount(credentials.connectionId, result.status, shouldFallback)) {
			log.warn(
				"AUTH",
				`Account ${credentials.connectionName} unavailable (${result.status}), trying fallback`,
			)
			excludeConnectionIds.add(credentials.connectionId)
			// Never hand this request the proxy that just failed again (no-auth rotation).
			const failedPoolId = credentials.providerSpecificData?.connectionProxyPoolId
			if (typeof failedPoolId === "string") excludePoolIds.add(failedPoolId)
			lastError = result.error
			lastStatus = result.status
			continue
		}

		return result.response
	}
}
