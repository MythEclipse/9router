import { makeBulkEditApiKeys } from "./api-keys/bulk-edit-api-keys.ts"
import { makeCreateApiKey } from "./api-keys/create-api-key.ts"
import { makeListApiKeys, makeRevokeApiKey } from "./api-keys/manage-api-keys.ts"
import { makeManageApiKeys } from "./api-keys/manage-api-keys-dashboard.ts"
import { makeManageSingleKey } from "./api-keys/manage-single-key.ts"
import { loadChangelog } from "./changelog.ts"
import {
	makeCheckComboCycle,
	makeCreateCombo,
	makeCreateComboPresets,
	makeDeleteCombo,
	makeDuplicateCombo,
	makeGetCombo,
	makeListCombos,
	makePreviewComboPresets,
	makeUpdateCombo,
} from "./combos/manage-combos.ts"
import type { Dependencies } from "./dependencies.ts"
import {
	makeClearErrorLogs,
	makeGetErrorLog,
	makeListErrorLogs,
} from "./error-logs/read-error-logs.ts"
import { readLoginGate } from "./settings/login-gate.ts"
import { makeManageSettings } from "./settings/manage-settings.ts"
import type { TunnelStatusCache } from "./tunnel/manage-tunnel.ts"
import { makeLatencyReport } from "./usage/latency-report.ts"
import { makeUsageReports } from "./usage/report-usage.ts"
import { makeSpendForecast } from "./usage/spend-forecast.ts"
import { makeUsagePanels } from "./usage/usage-panels.ts"
import { buildCredUseCases } from "./use-cases-build-cred.ts"
import { buildEarlyUseCases } from "./use-cases-build-early.ts"
import { buildMidUseCases } from "./use-cases-build-mid.ts"
import type { UseCasesCoreA } from "./use-cases-core-a.ts"
import type { UseCasesCoreB } from "./use-cases-core-b.ts"
import type { UseCasesExtra } from "./use-cases-extra.ts"
export type UseCases = UseCasesCoreA & UseCasesCoreB & UseCasesExtra

import { buildTailUseCases } from "./use-cases-build-tail.ts"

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

export function buildUseCases(deps: Dependencies): UseCases {
	const combos = comboDeps(deps)
	// Built once and shared: the scrape reports the same leaderboard and the same projection
	// the dashboard reads, so a metric cannot disagree with the page beside it.
	const usagePanels = makeUsagePanels(deps.usagePanels)
	const spendForecast = makeSpendForecast({ usage: deps.usageReports })
	// Built once: the scrape and the latency panel must report the same percentiles, and two
	// instances would mean two windows computed from the same rows.
	const latencyReport = makeLatencyReport({ samples: deps.latencySamples })
	return {
		createApiKey: makeCreateApiKey(deps),
		listApiKeys: makeListApiKeys(deps),
		revokeApiKey: makeRevokeApiKey(deps),
		dashboardKeys: makeManageApiKeys({
			keys: deps.dashboardApiKeys,
			audit: deps.apiKeyAudit,
			matchesAllowedModels: deps.matchesAllowedModels,
			endpointKinds: deps.endpointKinds,
		}),
		bulkEditKeys: makeBulkEditApiKeys({
			keys: deps.bulkApiKeys,
			audit: deps.apiKeyAudit,
		}),
		usageReports: makeUsageReports({ usage: deps.usageReports }),
		// Same port as the sparkline card, so the projection and the chart above it are
		// reading one series rather than two queries that can disagree.
		spendForecast: makeSpendForecast({ usage: deps.usageReports }),
		singleKey: makeManageSingleKey({
			keys: deps.singleApiKeys,
			audit: deps.singleKeyAudit,
			endpointKinds: deps.endpointKinds,
			matchesAllowedModels: deps.matchesAllowedModels,
			defaultPermissions: { viewUsage: true, manageApiKeys: false },
		}),
		getChangelog: () => loadChangelog(deps.changelog),
		getLoginGate: () => readLoginGate(deps.settings),
		listCombos: makeListCombos(combos),
		createCombo: makeCreateCombo(combos),
		getCombo: makeGetCombo(combos),
		updateCombo: makeUpdateCombo(combos),
		deleteCombo: makeDeleteCombo(combos),
		duplicateCombo: makeDuplicateCombo(combos),
		checkComboCycle: makeCheckComboCycle(combos),
		previewComboPresets: makePreviewComboPresets(combos),
		createComboPresets: makeCreateComboPresets(combos),
		listErrorLogs: makeListErrorLogs(deps.errorLogs),
		getErrorLog: makeGetErrorLog(deps.errorLogs),
		clearErrorLogs: makeClearErrorLogs(deps.errorLogs),
		settings: makeManageSettings({
			store: deps.settingsStore,
			...deps.settingsPassword,
			...deps.settingsWriteBack,
		}),
		...buildEarlyUseCases(deps),
		...buildMidUseCases(deps),
		...buildCredUseCases(deps),
		...buildTailUseCases(deps, { usagePanels, spendForecast, latencyReport }),
	}
}
