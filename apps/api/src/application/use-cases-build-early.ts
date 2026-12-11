import type { Dependencies } from "./dependencies.ts"
import { makeReadPlugins, makeWritePlugins } from "./plugins/manage-plugins.ts"
import { makeGetPricing, makeResetPricing, makeUpdatePricing } from "./pricing/manage-pricing.ts"
import { deployRelay } from "./proxy-pools/deploy-relay.ts"
import {
	cancelProxyImport,
	readProxyImportJobs,
	startProxyImport,
} from "./proxy-pools/import-proxy-pools.ts"
import {
	bulkDeleteProxyPools,
	createProxyPool,
	deleteProxyPool,
	listProxyPools,
	readProxyPool,
	testProxyPool,
	updateProxyPool,
} from "./proxy-pools/manage-proxy-pools.ts"
import { makePxpipe } from "./pxpipe/manage-pxpipe.ts"
import { assertSupportedLocale } from "./settings/locale.ts"
import {
	readAutoBackup,
	sendAutoBackupNow,
	writeAutoBackup,
} from "./settings/manage-auto-backup.ts"
import {
	readDatabase,
	readDatabaseJob,
	startDatabaseJob,
	writeDatabase,
} from "./settings/manage-database.ts"
import { makeSettingsHistory } from "./settings/settings-history.ts"
import { makeGetTheme, makeSetTheme } from "./settings/theme.ts"
import { makeCacheStats } from "./system/cache-stats.ts"
import { makeDashboardJobs } from "./system/dashboard-jobs.ts"
import { makeShutdownFromDashboard, makeShutdownFromHook } from "./system/shutdown.ts"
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

export function buildEarlyUseCases(deps: import("./dependencies.ts").Dependencies) {
	return {
		proxyPools: {
			list: (query) => listProxyPools(query, deps.proxyPools),
			create: (body) => createProxyPool(body, deps.proxyPools),
			read: (id) => readProxyPool(id, deps.proxyPools),
			update: (id, body) => updateProxyPool(id, body, deps.proxyPools),
			remove: (id) => deleteProxyPool(id, deps.proxyPools),
			bulkRemove: (body) => bulkDeleteProxyPools(body, deps.proxyPools),
			test: (id) => testProxyPool(id, deps.proxyPools),
			deploy: (provider, body) => deployRelay({ provider, body }, deps.relayDeploy),
			importJobs: {
				start: (body) => startProxyImport(body, deps.proxyImportJobs),
				read: (query) => readProxyImportJobs(query, deps.proxyImportJobs),
				cancel: (query) => cancelProxyImport(query, deps.proxyImportJobs),
			},
		},
		autoBackup: {
			read: () => readAutoBackup(deps.autoBackup),
			write: (body) => writeAutoBackup(body, deps.autoBackup),
			sendNow: (input) => sendAutoBackupNow(input, deps.autoBackup),
		},
		database: {
			read: (input) => readDatabase(input, deps.database),
			write: (input) => writeDatabase(input, deps.database),
			startJob: (input) => startDatabaseJob(input, deps.database),
			readJob: (input) => readDatabaseJob(input, deps.database),
		},
		settingsHistory: makeSettingsHistory({
			history: deps.settingsHistory.history,
			sanitize: deps.settingsHistory.sanitize,
			recordSecurityEvent: deps.settingsHistory.recordSecurityEvent,
			redact: deps.settingsHistory.redact,
			settings: deps.settingsStore,
			snapshot: async (before, actor, reason) => deps.settingsWriteBack.snapshot(before, reason),
		}),
		getTheme: makeGetTheme(deps.settings),
		setTheme: makeSetTheme(deps.settings),
		assertLocale: assertSupportedLocale,
		getPricing: makeGetPricing(deps.pricing),
		updatePricing: makeUpdatePricing(deps.pricing),
		resetPricing: makeResetPricing(deps.pricing),
		readPlugins: makeReadPlugins(deps.plugins, deps.pluginCatalogue),
		writePlugins: makeWritePlugins(deps.plugins, deps.pluginCatalogue, deps.pluginCache),
		cacheStats: makeCacheStats(deps.semanticCache),
		dashboardJobs: makeDashboardJobs(deps.dashboardJobRegistry, deps.dashboardJobEnv),
		shutdownFromDashboard: makeShutdownFromDashboard(deps.shutdown),
		shutdownFromHook: makeShutdownFromHook(deps.shutdown, deps.shutdownEnv),
		pxpipe: makePxpipe(deps.pxpipe, deps.pxpipeSettings),
	}
}
