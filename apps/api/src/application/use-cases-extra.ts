/** Use-cases: extra slice. */

import type { AuthStatus } from "../domain/auth-status.ts"
import type { ClaudeResetOutcome } from "../domain/claude-reset.ts"
import type { ClaudeResetPort } from "./claude-reset/reset-grant.ts"
import type {
	ClaudeSettingsAnswer,
	ClaudeSettingsPort,
} from "./claude-tools/manage-claude-settings.ts"
import type { ToolSettingsAnswer, ToolSettingsDeps } from "./cli-tools/manage-tool-settings.ts"
import type { AllStatusesAnswer } from "./cli-tools/read-all-statuses.ts"
import type {
	DevinInstallPort,
	DevinStatusAnswer,
	DevinVersionPort,
} from "./cli-tools/read-devin-status.ts"
import type {
	CodexProfilesAnswer,
	CodexProfilesPort,
} from "./codex-profiles/manage-codex-profiles.ts"
import type { CodexAnswer, CodexResetPort } from "./codex-reset-credits/reset-credits.ts"
import type { McpProbeAnswer, ProbeFetch } from "./cowork-mcp/probe-mcp-tools.ts"
import type { RegistryAnswer, RegistryCache } from "./cowork-mcp/read-mcp-registry.ts"
import type { CoworkAnswer, CoworkDependencies } from "./cowork-settings/manage-cowork-settings.ts"
import type {
	HermesAnswer,
	HermesFilesPort,
	HermesProfileSummary,
} from "./hermes/manage-hermes-settings.ts"
import type { NotificationAnswer, NotificationStore } from "./notifications/read-notifications.ts"
import type {
	NoticeWording,
	NotificationScanStore,
	ScanAnswer,
} from "./notifications/scan-notifications.ts"
import type {
	DumpAnswer,
	DumpNameRule,
	TranslatorDumpStore,
} from "./translator/read-translator-dumps.ts"
import type { TtsVoices } from "./tts/tts-voices.ts"
import type { KeyUsage } from "./usage/key-usage-report.ts"
import type { ConnectionUsage } from "./usage/read-connection-usage.ts"
import type { UsagePanels } from "./usage/usage-panels.ts"
import type { AuthStatusRequest } from "./use-cases-core-a.ts"

export interface UseCasesExtra {
	/**
	 * Wiring a CLI tool to this install.
	 *
	 * One flow for every tool: is it installed, does it point here, put it here or take it
	 * away. What differs per tool is its config file, which the host supplies.
	 */
	readonly cliTools: {
		readonly readToolSettingsStatus: (host: ToolSettingsDeps) => Promise<ToolSettingsAnswer>
		readonly writeToolSettings: (body: unknown, host: ToolSettingsDeps) => Promise<ToolSettingsAnswer>
		readonly resetToolSettings: (host: ToolSettingsDeps) => Promise<ToolSettingsAnswer>
		readonly clearActiveModel: (config: ToolSettingsDeps["config"]) => Promise<ToolSettingsAnswer>
		readonly removeToolModel: (modelId: string, host: ToolSettingsDeps) => Promise<ToolSettingsAnswer>
		readonly readAllStatuses: (
			readers: Readonly<Record<string, () => Promise<Record<string, unknown>>>>,
		) => Promise<AllStatusesAnswer>
		/** Devin keeps its own credentials, so there is only detection to read. */
		readonly readDevinStatus: (
			install: DevinInstallPort,
			version: DevinVersionPort,
		) => Promise<DevinStatusAnswer>
	}
	/**
	 * Claude Code's settings screen, which speaks an `env` block rather than a provider entry
	 * and so does not share the CLI-tool flow above.
	 */
	readonly claudeTools: {
		readonly readSettingsStatus: (
			port: ClaudeSettingsPort,
			isInstalled: () => Promise<boolean>,
		) => Promise<ClaudeSettingsAnswer>
		readonly writeSettings: (
			body: unknown,
			port: ClaudeSettingsPort,
			options?: { exaMcpEnabled?: boolean },
		) => Promise<ClaudeSettingsAnswer>
		readonly resetSettings: (port: ClaudeSettingsPort) => Promise<ClaudeSettingsAnswer>
	}
	/** The operator's `~/.codex/*.config.toml` profiles. */
	readonly codexProfiles: {
		readonly list: (port: CodexProfilesPort) => Promise<CodexProfilesAnswer>
		readonly write: (body: unknown, port: CodexProfilesPort) => Promise<CodexProfilesAnswer>
		readonly remove: (body: unknown, port: CodexProfilesPort) => Promise<CodexProfilesAnswer>
	}
	/** The notification bell. */
	readonly notifications: {
		readonly read: (
			session: unknown,
			limit: unknown,
			store: NotificationStore,
		) => Promise<NotificationAnswer>
		readonly update: (
			session: unknown,
			body: unknown,
			store: NotificationStore,
		) => Promise<NotificationAnswer>
		readonly scan: (
			session: unknown,
			store: NotificationScanStore,
			wording: NoticeWording,
		) => Promise<ScanAnswer>
	}

	/** Codex's rate-limit reset credits. */
	readonly codexResetCredits: {
		readonly read: (connectionId: unknown, port: CodexResetPort) => Promise<CodexAnswer>
		readonly redeem: (connectionId: unknown, port: CodexResetPort) => Promise<CodexAnswer>
	}
	/**
	 * The dashboard's view of the current session.
	 *
	 * The port and the permission catalog are injected because they come from the host: the
	 * cookie, the settings table, and the permission paths live outside this graph.
	 */
	readonly authStatus: {
		readonly read: (deps: AuthStatusRequest) => Promise<AuthStatus>
	}
	/** Claude's limit-reset grant. */
	readonly claudeReset: {
		readonly spend: (
			connectionId: unknown,
			grantId: unknown,
			port: ClaudeResetPort,
		) => Promise<ClaudeResetOutcome>
	}
	/** The translator inspector's dump files. */
	readonly translator: {
		readonly load: (
			rawFile: unknown,
			safeName: DumpNameRule,
			store: TranslatorDumpStore,
		) => Promise<DumpAnswer>
		readonly save: (
			body: unknown,
			safeName: DumpNameRule,
			store: TranslatorDumpStore,
		) => Promise<DumpAnswer>
	}
	/** Claude Desktop's Cowork config library. */
	readonly coworkSettings: {
		readonly read: (deps: CoworkDependencies) => Promise<CoworkAnswer>
		readonly write: (body: unknown, deps: CoworkDependencies) => Promise<CoworkAnswer>
		readonly reset: (deps: CoworkDependencies) => Promise<CoworkAnswer>
	}
	/** Hermes Agent's per-profile YAML, and the bulk endpoint refresh. */
	readonly hermes: {
		readonly readSettings: (profile: unknown, port: HermesFilesPort) => Promise<HermesAnswer>
		readonly writeSettings: (body: unknown, port: HermesFilesPort) => Promise<HermesAnswer>
		readonly resetSettings: (body: unknown, port: HermesFilesPort) => Promise<HermesAnswer>
		readonly listProfiles: (port: HermesFilesPort) => Promise<{ profiles: HermesProfileSummary[] }>
	}
	/** Probing a Cowork MCP server for the tools it exposes. */
	readonly coworkMcp: {
		readonly probeTools: (
			body: unknown,
			options: {
				readonly fetchFor: ProbeFetch
				readonly allowPrivateUrl: boolean
				readonly assertPublicUrl: (url: string) => void
			},
		) => Promise<McpProbeAnswer>
		readonly readRegistry: (
			options: {
				readonly cache: RegistryCache
				readonly fetchServers: typeof fetch
				readonly now?: () => number
			},
			refresh: boolean,
		) => Promise<RegistryAnswer>
	}
	/** Cloudflare tunnels and Tailscale funnels, as the network screen drives them. */
	readonly tunnel: {
		readonly status: () => Promise<{ tunnel: unknown; tailscale: unknown; download: unknown }>
		readonly enable: () => Promise<unknown>
		readonly disable: () => Promise<unknown>
		readonly tailscaleEnable: () => Promise<unknown>
		readonly tailscaleDisable: () => Promise<unknown>
		readonly tailscaleCheck: () => Promise<import("../domain/tunnel.ts").TailscaleCheckAnswer>
		readonly tailscaleInstall: {
			readonly prepare: (body: Record<string, unknown>) => Promise<{
				password: string
				shortId: string
			}>
			readonly run: (
				prepared: { password: string; shortId: string },
				reportProgress: (message: string) => void,
			) => Promise<import("./tunnel/manage-tunnel.ts").InstallEvent>
		}
	}
	/** The Headroom proxy this install may run: lifecycle, status, and its extras. */
	readonly headroom: import("./headroom/manage-headroom.ts").HeadroomLifecycle
	/** The five TTS voice catalogues the pickers read. */
	readonly ttsVoices: TtsVoices
	/** One row per API key: quota state plus aggregates. */
	readonly keyUsage: KeyUsage
	/** Error classes, leaderboard, provider filter, token savings, model catalogue, details. */
	readonly usagePanels: UsagePanels
	/** One provider connection's own quota answer. */
	readonly connectionUsage: ConnectionUsage
}
