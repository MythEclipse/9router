import type { makeBulkEditApiKeys } from "./api-keys/bulk-edit-api-keys.ts"
import type { makeCreateApiKey } from "./api-keys/create-api-key.ts"
import type { makeListApiKeys, makeRevokeApiKey } from "./api-keys/manage-api-keys.ts"
import type { makeManageApiKeys } from "./api-keys/manage-api-keys-dashboard.ts"
import type { makeManageSingleKey } from "./api-keys/manage-single-key.ts"
import type { makeAuditLog } from "./audit/read-audit-log.ts"
import type { AuthStatusDeps, AuthStatusPort } from "./auth-status/read-status.ts"
import type { AdmissionGate } from "./batches/admission.ts"
import type { makeBatches } from "./batches/batches.ts"
import type { loadChangelog } from "./changelog.ts"
import type {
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
import type {
	makeClearErrorLogs,
	makeGetErrorLog,
	makeListErrorLogs,
} from "./error-logs/read-error-logs.ts"
import type { makeFiles } from "./files/files.ts"
import type { makeIdempotency } from "./idempotency/idempotency.ts"
import type { makeDispatchAlerts } from "./notifications/dispatch-alerts.ts"
import type { makeExplain } from "./requests/explain.ts"
import type { makeReplay } from "./requests/replay.ts"
import type { makeConfigExport } from "./settings/config-export.ts"
import type { readLoginGate } from "./settings/login-gate.ts"
import type { makeManageSettings } from "./settings/manage-settings.ts"
import type { makeSettingsHistory } from "./settings/settings-history.ts"
import type { makeBudgetPools } from "./usage/budget-pools.ts"
import type { makeCostCeiling } from "./usage/cost-ceiling.ts"
import type { makeLatencyReport } from "./usage/latency-report.ts"
import type { makeMetricsExposition } from "./usage/metrics-exposition.ts"
import type { makeModelCostComparison } from "./usage/model-cost-comparison.ts"
import type { makeUsageReports } from "./usage/report-usage.ts"
import type { makeSpendAnomalies } from "./usage/spend-anomaly.ts"
import type { makeSpendForecast } from "./usage/spend-forecast.ts"

/**
 * What the auth-status use-case needs from its caller.
 *
 * `port` supplies the two reads that touch host state (settings row, auth cookie); `catalog`
 * supplies the permission sets so the domain never imports the database layer.
 */
export interface AuthStatusRequest {
	readonly port: AuthStatusPort
	readonly probes: AuthStatusDeps["probes"]
	readonly catalog: AuthStatusDeps["catalog"]
	readonly homePathFor: AuthStatusDeps["homePathFor"]
	readonly firstAllowedPage: AuthStatusDeps["firstAllowedPage"]
	readonly onFailure?: AuthStatusDeps["onFailure"]
}

export interface UseCasesCoreA {
	readonly createApiKey: ReturnType<typeof makeCreateApiKey>
	readonly listApiKeys: ReturnType<typeof makeListApiKeys>
	readonly revokeApiKey: ReturnType<typeof makeRevokeApiKey>
	/** The dashboard's key table: list, create with scoping, bulk edit. */
	readonly dashboardKeys: ReturnType<typeof makeManageApiKeys>
	readonly bulkEditKeys: ReturnType<typeof makeBulkEditApiKeys>
	readonly singleKey: ReturnType<typeof makeManageSingleKey>
	/** The read-only usage endpoints: stats, chart, sparks, logs, history. */
	readonly usageReports: ReturnType<typeof makeUsageReports>
	/** The spend projection: what the current daily rate says the period will cost. */
	readonly spendForecast: ReturnType<typeof makeSpendForecast>
	/** Latency percentiles per provider and model, from the timed requests in the window. */
	readonly latencyReport: ReturnType<typeof makeLatencyReport>
	/** Hours whose spend is far above their own trailing baseline. */
	readonly spendAnomalies: ReturnType<typeof makeSpendAnomalies>
	/** The admin audit trail, newest first. */
	readonly auditLog: ReturnType<typeof makeAuditLog>
	/** Claim/complete for `Idempotency-Key` on the non-streaming endpoints. */
	readonly idempotency: ReturnType<typeof makeIdempotency>
	/** The Prometheus scrape, composed from the leaderboard and the projection. */
	readonly metrics: ReturnType<typeof makeMetricsExposition>
	/** Cost per request and per million tokens, per model. */
	readonly modelCost: ReturnType<typeof makeModelCostComparison>
	/** The redacted, sorted configuration document. */
	readonly configExport: ReturnType<typeof makeConfigExport>
	/** Shared caps across several API keys. */
	readonly budgetPools: ReturnType<typeof makeBudgetPools>
	/** Sends the feed's notifications to the configured channels. */
	readonly alertDispatch: ReturnType<typeof makeDispatchAlerts>
	/** Turns captured requests into a translator regression suite. */
	readonly replay: ReturnType<typeof makeReplay>
	/** Explains one captured request: the pipeline, the diff, the cost. */
	readonly explain: ReturnType<typeof makeExplain>
	/** Preflight: does this request fit under the key's spending ceiling? */
	readonly costCeiling: ReturnType<typeof makeCostCeiling>
	/** Uploaded files behind `/v1/files`. */
	readonly files: ReturnType<typeof makeFiles>
	/** `/v1/batches`: a JSONL job file in, a results file out. */
	readonly batches: ReturnType<typeof makeBatches>
	/** The concurrency bound the batch runner shares, and what it reports about itself. */
	readonly admission: AdmissionGate
	readonly getChangelog: () => ReturnType<typeof loadChangelog>
	readonly getLoginGate: () => ReturnType<typeof readLoginGate>
	readonly listCombos: ReturnType<typeof makeListCombos>
	readonly createCombo: ReturnType<typeof makeCreateCombo>
	readonly getCombo: ReturnType<typeof makeGetCombo>
	readonly updateCombo: ReturnType<typeof makeUpdateCombo>
	readonly deleteCombo: ReturnType<typeof makeDeleteCombo>
	readonly duplicateCombo: ReturnType<typeof makeDuplicateCombo>
	readonly checkComboCycle: ReturnType<typeof makeCheckComboCycle>
	readonly previewComboPresets: ReturnType<typeof makePreviewComboPresets>
	readonly createComboPresets: ReturnType<typeof makeCreateComboPresets>
	readonly listErrorLogs: ReturnType<typeof makeListErrorLogs>
	readonly getErrorLog: ReturnType<typeof makeGetErrorLog>
	readonly clearErrorLogs: ReturnType<typeof makeClearErrorLogs>
	readonly settings: ReturnType<typeof makeManageSettings>
	readonly settingsHistory: ReturnType<typeof makeSettingsHistory>
	/**
	 * Proxy pools.
	 *
	 * `remove` and `bulkRemove` answer a `PoolInUseError` when a connection still points at
	 * a pool; the boundary maps it to 409 and carries the count.
	 */
	readonly proxyPools: {
		readonly list: (query: URLSearchParams) => Promise<{ proxyPools: unknown[] }>
		readonly create: (body: Record<string, unknown>) => Promise<{
			proxyPool: import("./proxy-pools/manage-proxy-pools.ts").StoredPool
		}>
		readonly read: (id: string) => Promise<{
			proxyPool: import("./proxy-pools/manage-proxy-pools.ts").StoredPool
		}>
		readonly update: (
			id: string,
			body: Record<string, unknown>,
		) => Promise<{ proxyPool: import("./proxy-pools/manage-proxy-pools.ts").StoredPool }>
		readonly remove: (id: string) => Promise<{ success: true }>
		readonly bulkRemove: (body: Record<string, unknown>) => Promise<{
			deleted: string[]
			deletedCount: number
			missing: string[]
		}>
		readonly test: (id: string) => Promise<Record<string, unknown>>
		/** `POST /api/proxy-pools/<provider>-deploy` — one use-case, four providers. */
		readonly deploy: (
			provider: import("../domain/relay-deploy.ts").RelayProvider,
			body: Record<string, unknown>,
		) => Promise<{
			proxyPool: import("./proxy-pools/manage-proxy-pools.ts").StoredPool
			deployUrl: string
		}>
		/** Bulk import: start, poll, cancel. */
		readonly importJobs: {
			readonly start: (body: Record<string, unknown>) => {
				jobId: string
				status: string
				total: number
				pollMs: number
			}
			readonly read: (query: URLSearchParams) =>
				| { job: import("./proxy-pools/import-proxy-pools.ts").ImportJobView }
				| {
						jobs: readonly import("./proxy-pools/import-proxy-pools.ts").ImportJobView[]
				  }
			readonly cancel: (query: URLSearchParams) => { ok: true }
		}
	}
}
