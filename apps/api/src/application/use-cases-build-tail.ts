import { makeAuditLog } from "./audit/read-audit-log.ts"
import { readAuthStatus } from "./auth-status/read-status.ts"
import { makeBatches } from "./batches/batches.ts"
import type { Dependencies } from "./dependencies.ts"
import { makeFiles } from "./files/files.ts"
import { makeHeadroom } from "./headroom/manage-headroom.ts"
import { makeIdempotency } from "./idempotency/idempotency.ts"
import { makeDispatchAlerts } from "./notifications/dispatch-alerts.ts"
import { makeExplain } from "./requests/explain.ts"
import { makeReplay } from "./requests/replay.ts"
import { makeConfigExport } from "./settings/config-export.ts"
import { makeTtsVoices } from "./tts/tts-voices.ts"
import {
	checkTailscale,
	prepareTailscaleInstall,
	readTunnelStatus,
	runTailscaleInstall,
	type TunnelStatusCache,
	toggleTunnel,
} from "./tunnel/manage-tunnel.ts"
import { makeBudgetPools } from "./usage/budget-pools.ts"
import { makeCostCeiling } from "./usage/cost-ceiling.ts"
import { makeKeyUsageReport } from "./usage/key-usage-report.ts"
import type { makeLatencyReport } from "./usage/latency-report.ts"
import { makeMetricsExposition } from "./usage/metrics-exposition.ts"
import { makeModelCostComparison } from "./usage/model-cost-comparison.ts"
import { makeConnectionUsage } from "./usage/read-connection-usage.ts"
import { makeSpendAnomalies } from "./usage/spend-anomaly.ts"
import type { makeSpendForecast } from "./usage/spend-forecast.ts"
import type { makeUsagePanels } from "./usage/usage-panels.ts"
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

export interface TailShared {
	readonly usagePanels: ReturnType<typeof makeUsagePanels>
	readonly spendForecast: ReturnType<typeof makeSpendForecast>
	readonly latencyReport: ReturnType<typeof makeLatencyReport>
}
export function buildTailUseCases(deps: Dependencies, shared: TailShared) {
	const { usagePanels, spendForecast, latencyReport } = shared
	return {
		tunnel: {
			status: () => readTunnelStatus(tunnelStatusCache(), deps.tunnelProbes),
			enable: () => toggleTunnel({ kind: "cloudflare", on: true }, deps.tunnelToggle),
			disable: () => toggleTunnel({ kind: "cloudflare", on: false }, deps.tunnelToggle),
			tailscaleEnable: () => toggleTunnel({ kind: "tailscale", on: true }, deps.tunnelToggle),
			tailscaleDisable: () => toggleTunnel({ kind: "tailscale", on: false }, deps.tunnelToggle),
			tailscaleCheck: () => checkTailscale(deps.tailscaleCheck),
			tailscaleInstall: {
				prepare: (body) => prepareTailscaleInstall(body, deps.tailscaleInstall),
				run: (prepared, reportProgress) =>
					runTailscaleInstall(prepared, deps.tailscaleInstall, reportProgress),
			},
		},
		headroom: makeHeadroom(deps.headroom),
		authStatus: {
			read: (request) =>
				readAuthStatus({
					port: request.port,
					probes: request.probes,
					catalog: request.catalog,
					homePathFor: request.homePathFor,
					firstAllowedPage: request.firstAllowedPage,
					onFailure: request.onFailure,
				}),
		},
		ttsVoices: makeTtsVoices(deps.ttsVoices),
		keyUsage: makeKeyUsageReport(deps.keyUsage),
		usagePanels,
		metrics: makeMetricsExposition({
			panels: usagePanels,
			forecast: spendForecast,
			latency: latencyReport,
		}),
		latencyReport,
		spendAnomalies: makeSpendAnomalies(deps.spendAnomalies),
		auditLog: makeAuditLog({ port: deps.activity }),
		idempotency: makeIdempotency({ store: deps.idempotencyStore }),
		modelCost: makeModelCostComparison({ panels: usagePanels }),
		configExport: makeConfigExport(deps.configExportSources),
		budgetPools: makeBudgetPools(deps.budgetPoolStore),
		alertDispatch: makeDispatchAlerts(deps.alertPorts),
		replay: makeReplay(deps.replayPorts),
		explain: makeExplain({ byId: deps.replayPorts.byId, ratesOf: deps.costCeiling.ratesOf }),
		costCeiling: makeCostCeiling(deps.costCeiling),
		files: makeFiles(deps.fileStore),
		// ONE gate instance, shared with the batch runner. It used to be constructed a second
		// time here, which made `GET /api/queue` report a gate nobody ever entered: `inFlight`
		// was always 0 and the retry-after was always null.
		admission: deps.admissionGate,
		batches: makeBatches(deps.batchStore, deps.batchFiles, { gate: deps.admissionGate }),
		connectionUsage: makeConnectionUsage(deps.connectionUsage),
	}
}
