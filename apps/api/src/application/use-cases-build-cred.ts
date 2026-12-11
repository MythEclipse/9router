import { invalid } from "../domain/errors.ts"
import { readMimoRegion } from "../domain/mimo-login.ts"
import { spendResetGrant } from "./claude-reset/reset-grant.ts"
import {
	readClaudeSettingsStatus,
	resetClaudeSettings,
	writeClaudeSettings,
} from "./claude-tools/manage-claude-settings.ts"
import {
	clearActiveModel,
	readToolSettingsStatus,
	removeToolModel,
	resetToolSettings,
	writeToolSettings,
} from "./cli-tools/manage-tool-settings.ts"
import { readAllToolStatuses } from "./cli-tools/read-all-statuses.ts"
import { readDevinStatus } from "./cli-tools/read-devin-status.ts"
import {
	deleteCodexProfile,
	listCodexProfiles,
	writeCodexProfile,
} from "./codex-profiles/manage-codex-profiles.ts"
import { readResetCredits, redeemResetCredit } from "./codex-reset-credits/reset-credits.ts"
import { probeCoworkMcpTools } from "./cowork-mcp/probe-mcp-tools.ts"
import { readMcpRegistry } from "./cowork-mcp/read-mcp-registry.ts"
import {
	readCoworkSettings,
	resetCoworkSettings,
	writeCoworkSettings,
} from "./cowork-settings/manage-cowork-settings.ts"
import type { Dependencies } from "./dependencies.ts"
import {
	listHermesProfiles,
	readHermesSettings,
	resetHermesSettings as resetHermesSettingsUseCase,
	writeHermesSettings,
} from "./hermes/manage-hermes-settings.ts"
import { readNotifications, updateNotification } from "./notifications/read-notifications.ts"
import { scanNotifications } from "./notifications/scan-notifications.ts"
import { autoImportCursor, autoImportLocalCredential } from "./oauth/auto-import.ts"
import { pollSessionStatus, readIdeStatus, stopProviderProxy } from "./oauth/dispatch-actions.ts"
import { importGitlabPat } from "./oauth/gitlab-pat.ts"
import { importIflowCookie } from "./oauth/iflow-cookie.ts"
import { importKiroApiKey, importMimoApiKey } from "./oauth/import-api-key.ts"
import { importCredentialBatch } from "./oauth/import-credentials.ts"
import { importKiroCliAuth } from "./oauth/import-kiro-cli-auth.ts"
import { importAnswerOf, importToken, needsRemoteVerification } from "./oauth/import-token.ts"
import { authorizeKiroSocial, exchangeKiroSocial } from "./oauth/kiro-social.ts"
import { startMimoLogin } from "./oauth/mimo-login.ts"
import { loadDump, saveDump } from "./translator/read-translator-dumps.ts"
import type { TunnelStatusCache } from "./tunnel/manage-tunnel.ts"
import type { UseCasesCoreA } from "./use-cases-core-a.ts"
import type { UseCasesCoreB } from "./use-cases-core-b.ts"
import type { UseCasesExtra } from "./use-cases-extra.ts"
export type UseCases = UseCasesCoreA & UseCasesCoreB & UseCasesExtra

/** The combo use-cases share one dependency slice, so it is built once. */
function comboDeps(deps: Dependencies) {
	return {
		combos: deps.combos,
		studios: deps.studios,
		rotation: deps.comboRotation,
		presets: deps.comboPresets,
		strategies: deps.comboStrategies,
	}
}

/**
 * The probe cache, hung off `globalThis` so a Next hot reload reuses it.
 *
 * A module-level object would be re-created on every reload, so the cache would never hit
 * during development and every poll would probe the process again.
 */
function tunnelStatusCache(): TunnelStatusCache {
	const scope = globalThis as { __tunnelStatusCache?: TunnelStatusCache }
	scope.__tunnelStatusCache ??= { value: null, fetchedAt: 0 }
	return scope.__tunnelStatusCache
}

export function buildCredUseCases(deps: import("./dependencies.ts").Dependencies) {
	return {
		credentials: {
			importBatch: async ({ provider, body }) => {
				const settings = deps.credentialImport[provider]
				if (!settings) throw invalid(`Unknown import provider: ${provider}`)
				return importCredentialBatch(
					{ provider, authType: settings.authType, body },
					{
						backfill: settings.backfill,
						create: deps.createProviderConnection,
						now: () => Date.now(),
					},
				)
			},
			autoImportCursor: () => autoImportCursor(deps.cursorImport),
			importToken: async (provider, body) => {
				// Codex reads its claims from the token itself; every other provider asks.
				// Codex reads its claims from the token itself; every other provider asks.
				const verify = needsRemoteVerification(provider)
					? deps.tokenVerify[provider]
					: async ({ accessToken }: { accessToken: string }) => ({ accessToken })
				return importAnswerOf(
					await importToken(provider, body, {
						verify,
						create: deps.createProviderConnection,
						now: () => deps.now().getTime(),
						newSystemId: deps.newSystemId,
					}),
				)
			},
			importApiKey: async (provider, body) => {
				const check = deps.apiKeyCheck[provider]
				if (!check) throw invalid(`Unknown api-key provider: ${provider}`)
				const host = {
					check,
					create: deps.createProviderConnection,
					now: () => deps.now().getTime(),
				}
				// MiMo can be re-imported over the row it already made; Kiro never looks.
				return provider === "xiaomi-mimo"
					? importMimoApiKey(body, {
							...host,
							findExisting: deps.findConnection,
							update: deps.updateConnection,
						})
					: importKiroApiKey(body, host)
			},
			autoImport: async (provider) => {
				const local = deps.localCredentials[provider]
				if (!local) throw invalid(`Unknown auto-import provider: ${provider}`)
				return autoImportLocalCredential({ provider }, local)
			},
		},
		oauth: {
			pollSession: (provider, state) => pollSessionStatus(provider, state, deps.oauthSession),
			stopProxy: (provider) => stopProviderProxy(provider, deps.oauthSession),
			ideStatus: (provider) => readIdeStatus(provider, deps.oauthSession),
			importGitlabPat: (body, headers) =>
				importGitlabPat(body, {
					fetchImpl: deps.fetchForCaller(headers),
					createConnection: deps.createProviderConnection,
				}),
			importIflowCookie: (body, headers) =>
				importIflowCookie(body, {
					fetchImpl: deps.fetchForCaller(headers),
					createConnection: deps.createProviderConnection,
				}),
			readMimoRegion: (body) => readMimoRegion(body),
			startMimoLogin: (body, host) => startMimoLogin(body, host),
			authorizeKiroSocial: (provider) => authorizeKiroSocial(provider, deps.kiroSocial.authorize),
			exchangeKiroSocial: (body) =>
				exchangeKiroSocial(body, {
					...deps.kiroSocial.exchange,
					createConnection: deps.createProviderConnection,
				}),
			importKiroCliAuth: (body) =>
				importKiroCliAuth(body, {
					...deps.kiroCliImport,
					createConnection: deps.createProviderConnection,
				}),
		},
		cliTools: {
			readToolSettingsStatus: (host) => readToolSettingsStatus(host),
			writeToolSettings: (body, host) => writeToolSettings(body, host),
			resetToolSettings: (host) => resetToolSettings(host),
			clearActiveModel: (config) => clearActiveModel(config),
			removeToolModel: (modelId, host) => removeToolModel(modelId, host),
			readAllStatuses: (readers) => readAllToolStatuses(readers),
			readDevinStatus: (install, version) => readDevinStatus(install, version),
		},
		claudeTools: {
			readSettingsStatus: (port, isInstalled) => readClaudeSettingsStatus(port, isInstalled),
			writeSettings: (body, port, options) => writeClaudeSettings(body, port, options),
			resetSettings: (port) => resetClaudeSettings(port),
		},
		codexProfiles: {
			list: (port) => listCodexProfiles(port),
			write: (body, port) => writeCodexProfile(body, port),
			remove: (body, port) => deleteCodexProfile(body, port),
		},
		notifications: {
			read: (session, limit, store) => readNotifications(session, limit, store),
			update: (session, body, store) => updateNotification(session, body, store),
			scan: (session, store, wording) => scanNotifications(session, store, wording),
		},
		codexResetCredits: {
			read: (connectionId, port) => readResetCredits(connectionId, port),
			redeem: (connectionId, port) => redeemResetCredit(connectionId, port),
		},
		claudeReset: {
			spend: (connectionId, grantId, port) => spendResetGrant(connectionId, grantId, port),
		},
		translator: {
			load: (rawFile, safeName, store) => loadDump(rawFile, safeName, store),
			save: (body, safeName, store) => saveDump(body, safeName, store),
		},
		coworkSettings: {
			read: (deps) => readCoworkSettings(deps),
			write: (body, deps) => writeCoworkSettings(body, deps),
			reset: (deps) => resetCoworkSettings(deps),
		},
		hermes: {
			readSettings: (profile, port) => readHermesSettings(profile, port),
			writeSettings: (body, port) => writeHermesSettings(body, port),
			resetSettings: (body, port) => resetHermesSettingsUseCase(body, port),
			listProfiles: (port) => listHermesProfiles(port),
		},
		coworkMcp: {
			probeTools: (body, options) => probeCoworkMcpTools(body, options),
			readRegistry: (options, refresh) => readMcpRegistry(options, refresh),
		},
		// The probe cache is process-wide and survives a hot reload, exactly like the module
		// scope it replaced: one cache per process, not one per request.
	}
}
