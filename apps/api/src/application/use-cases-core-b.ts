import type { MimoRegion } from "../domain/mimo-login.ts"
import type { AuthStatusDeps, AuthStatusPort } from "./auth-status/read-status.ts"
import type { makeModelCatalogue } from "./models/list-models.ts"
import type { makeCustomModels, makeModelAliases } from "./models/manage-aliases.ts"
import type { makeModelAvailability } from "./models/manage-availability.ts"
import type { makeCatalogueSync, makeModelProbe } from "./models/manage-catalogue-sync.ts"
import type { makeBaseUrlValidation, makeDisabledModels } from "./models/manage-disabled-models.ts"
import type { makeProviderNodes } from "./models/manage-provider-nodes.ts"
import type { makeStudioModels } from "./models/manage-studio-models.ts"
import type { DispatchAnswer } from "./oauth/dispatch-actions.ts"
import type { GitlabPatAnswer } from "./oauth/gitlab-pat.ts"
import type { IflowCookieAnswer } from "./oauth/iflow-cookie.ts"
import type { ApiKeyAnswer } from "./oauth/import-api-key.ts"
import type { KiroSocialAnswer } from "./oauth/kiro-social.ts"
import type { MimoLoginStartDeps, MimoLoginStarted } from "./oauth/mimo-login.ts"
import type { makeReadPlugins, makeWritePlugins } from "./plugins/manage-plugins.ts"
import type {
	makeGetPricing,
	makeResetPricing,
	makeUpdatePricing,
} from "./pricing/manage-pricing.ts"
import type { makeCheckConnection } from "./providers/check-connection.ts"
import type { makeListClientConnections } from "./providers/list-client-connections.ts"
import type { makeFreeModels } from "./providers/list-free-models.ts"
import type { makeListProviderModels } from "./providers/list-provider-models.ts"
import type { makeConnections } from "./providers/manage-connections.ts"
import type { makeOverrides } from "./providers/manage-overrides.ts"
import type { makeProbeModels } from "./providers/probe-models.ts"
import type { makeSuggestModels } from "./providers/suggest-models.ts"
import type { makeTestConnections } from "./providers/test-connections.ts"
import type { makeValidateCredential } from "./providers/validate-credential.ts"
import type { makeWebLogin } from "./providers/web-login.ts"
import type { makePxpipe } from "./pxpipe/manage-pxpipe.ts"
import type { makeGetTheme, makeSetTheme } from "./settings/theme.ts"
import type { makeCacheStats } from "./system/cache-stats.ts"
import type { makeDashboardJobs } from "./system/dashboard-jobs.ts"
import type { makeShutdownFromDashboard, makeShutdownFromHook } from "./system/shutdown.ts"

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

export interface UseCasesCoreB {
	/** The scheduled backup, as the settings screen reads and edits it. */
	readonly autoBackup: {
		readonly read: () => Promise<import("./settings/manage-auto-backup.ts").BackupView>
		readonly write: (
			body: Record<string, unknown>,
		) => Promise<import("./settings/manage-auto-backup.ts").BackupView>
		readonly sendNow: (input: {
			readonly action: unknown
			readonly password: string | null
		}) => Promise<{ ok: true; sizeBytes: number; channel: string } | { ok: false; error: string }>
	}
	/** Whole-install export and import, synchronous and as a polled job. */
	readonly database: {
		readonly read: (input: import("./settings/manage-database.ts").DatabaseInput) => Promise<unknown>
		readonly write: (input: {
			readonly body: Record<string, unknown>
			readonly credentials: import("./settings/manage-database.ts").DatabaseCredentials
		}) => Promise<{ success: true }>
		readonly startJob: (input: {
			readonly body: Record<string, unknown>
			readonly credentials: import("./settings/manage-database.ts").DatabaseCredentials
			readonly contentLength: string | null
		}) => Promise<import("./settings/manage-database.ts").StartedJob>
		readonly readJob: (input: {
			readonly jobId: string
			readonly credentials: import("./settings/manage-database.ts").DatabaseCredentials
		}) => Promise<import("../domain/database-access.ts").ImportJobProgress>
	}
	readonly getTheme: ReturnType<typeof makeGetTheme>
	readonly setTheme: ReturnType<typeof makeSetTheme>
	/**
	 * Rejects an unsupported locale with VALIDATION. The supported list comes
	 * from the caller because the dashboard owns the translations.
	 */
	readonly assertLocale: (requested: unknown, supported: readonly string[]) => string
	readonly getPricing: ReturnType<typeof makeGetPricing>
	readonly updatePricing: ReturnType<typeof makeUpdatePricing>
	readonly resetPricing: ReturnType<typeof makeResetPricing>
	/** The custom-plugin settings, as one shape for both read and write. */
	readonly readPlugins: ReturnType<typeof makeReadPlugins>
	readonly writePlugins: ReturnType<typeof makeWritePlugins>
	/** Response-cache counters; `reset` answers with the zeroed snapshot. */
	readonly cacheStats: ReturnType<typeof makeCacheStats>
	/** Server-side dashboard operations: start, poll, live, cancel. */
	readonly dashboardJobs: ReturnType<typeof makeDashboardJobs>
	/** Two identities, one shutdown sequence. */
	readonly shutdownFromDashboard: ReturnType<typeof makeShutdownFromDashboard>
	readonly shutdownFromHook: ReturnType<typeof makeShutdownFromHook>
	/** The pxpipe controls: status, start, stop, reload, install, health, stats, logs. */
	readonly pxpipe: ReturnType<typeof makePxpipe>
	/** Aliases and custom models, which share the key reconcile step. */
	readonly modelAliases: ReturnType<typeof makeModelAliases>
	readonly connections: ReturnType<typeof makeConnections>
	readonly overrides: ReturnType<typeof makeOverrides>
	readonly freeModels: ReturnType<typeof makeFreeModels>
	readonly probeModels: ReturnType<typeof makeProbeModels>
	readonly testConnections: ReturnType<typeof makeTestConnections>
	readonly checkConnection: ReturnType<typeof makeCheckConnection>
	readonly listProviderModels: ReturnType<typeof makeListProviderModels>
	readonly listClientConnections: ReturnType<typeof makeListClientConnections>
	readonly suggestModels: ReturnType<typeof makeSuggestModels>
	readonly validateCredential: ReturnType<typeof makeValidateCredential>
	readonly webLogin: ReturnType<typeof makeWebLogin>
	readonly customModels: ReturnType<typeof makeCustomModels>
	readonly disabledModels: ReturnType<typeof makeDisabledModels>
	readonly studioModels: ReturnType<typeof makeStudioModels>
	readonly providerNodes: ReturnType<typeof makeProviderNodes>
	readonly modelCatalogue: ReturnType<typeof makeModelCatalogue>
	readonly modelAvailability: ReturnType<typeof makeModelAvailability>
	readonly catalogueSync: ReturnType<typeof makeCatalogueSync>
	readonly modelProbe: ReturnType<typeof makeModelProbe>
	readonly baseUrlValidation: ReturnType<typeof makeBaseUrlValidation>
	/** Importing provider credentials the operator already holds. */
	readonly credentials: {
		readonly importBatch: (input: {
			readonly provider: string
			readonly body: unknown
		}) => Promise<import("../domain/oauth-import.ts").BulkImportAnswer>
		readonly autoImport: (
			provider: string,
		) => Promise<import("../domain/oauth-local-credential.ts").CredentialSearch<unknown>>
		readonly autoImportCursor: () => Promise<import("./oauth/auto-import.ts").CursorImport>
		readonly importToken: (
			provider: string,
			body: unknown,
		) => Promise<import("./oauth/import-token.ts").ImportAnswer>
		/** A long-lived key: kiro's bearer key, or MiMo's key-or-session. */
		readonly importApiKey: (provider: string, body: unknown) => Promise<ApiKeyAnswer>
	}
	/**
	 * The OAuth login dispatcher's session actions.
	 *
	 * Separate from `credentials` because these drive a login that is still in flight — a
	 * session the browser is polling, a proxy to stop — rather than a credential being stored.
	 */
	readonly oauth: {
		/**
		 * The caller's headers decide which fetch verifies the PAT: remote goes through the
		 * SSRF guard, local may reach a self-hosted instance. Passing the headers rather
		 * than a fetch keeps that rule in this layer, where it cannot be skipped by a new
		 * caller.
		 */
		readonly importGitlabPat: (body: unknown, headers: Headers) => Promise<GitlabPatAnswer>
		readonly importIflowCookie: (body: unknown, headers: Headers) => Promise<IflowCookieAnswer>
		readonly readMimoRegion: (body: unknown) => MimoRegion
		/**
		 * MiMo's login start stays a host concern: it walks two redirect hops while carrying
		 * a session cookie the host mints, and the answer sets that cookie. The cookie is a
		 * credential the browser must receive, not a value a procedure may return, so this
		 * one is not a procedure — see the note in `routers/oauth.ts`.
		 */
		readonly startMimoLogin: (body: unknown, host: MimoLoginStartDeps) => Promise<MimoLoginStarted>
		readonly authorizeKiroSocial: (provider: string | null) => KiroSocialAnswer
		readonly exchangeKiroSocial: (body: unknown) => Promise<KiroSocialAnswer>
		readonly importKiroCliAuth: (
			body: unknown,
		) => Promise<import("./oauth/import-kiro-cli-auth.ts").KiroImportOutcome>
		readonly pollSession: (provider: string, state: string | null) => Promise<DispatchAnswer>
		readonly stopProxy: (provider: string) => DispatchAnswer
		readonly ideStatus: (provider: string) => Promise<DispatchAnswer>
	}
}
