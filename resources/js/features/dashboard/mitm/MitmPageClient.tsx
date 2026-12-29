import { useCallback, useEffect, useState } from "react"
import { MitmServerCard, MitmToolCard } from "@/features/dashboard/cli-tools/components"
import { Button, Card, CardSkeleton } from "@/shared/components"
import { MITM_TOOLS } from "@/shared/constants/cliTools"
import { getModelsByProviderId } from "@/shared/constants/models"
import {
	isAnthropicCompatibleProvider,
	isOpenAICompatibleProvider,
} from "@/shared/constants/providers"
import Icon from "@/shared/components/Icon"

export default function MitmPageClient() {
	const [connections, setConnections] = useState([])
	const [apiKeys, setApiKeys] = useState([])
	const [modelAliases, setModelAliases] = useState({})
	const [cloudEnabled, setCloudEnabled] = useState(false)
	const [expandedTool, setExpandedTool] = useState(null)
	const [loading, setLoading] = useState(true)
	const [error, setError] = useState<string | null>(null)
	const [mitmStatus, setMitmStatus] = useState<{
		running: boolean
		certExists: boolean
		dnsStatus: Record<string, boolean>
		hasCachedPassword: boolean
		needsSudoPassword?: boolean
		isWin?: boolean
	}>({ running: false, certExists: false, dnsStatus: {}, hasCachedPassword: false })

	const loadAll = useCallback(async () => {
		setLoading(true)
		setError(null)
		try {
			const [connRes, keyRes, aliasRes, settingsRes] = await Promise.all([
				fetch("/api/providers"),
				fetch("/api/keys"),
				fetch("/api/models/alias"),
				fetch("/api/settings"),
			])
			if (!connRes.ok && !keyRes.ok) {
				throw new Error("Failed to load MITM configuration")
			}
			if (connRes.ok) {
				const data = await connRes.json()
				setConnections(data.connections || [])
			}
			if (keyRes.ok) {
				const data = await keyRes.json()
				setApiKeys(data.keys || [])
			}
			if (aliasRes.ok) {
				const data = await aliasRes.json()
				setModelAliases(data.aliases || {})
			}
			if (settingsRes.ok) {
				const data = await settingsRes.json()
				setCloudEnabled(data.cloudEnabled || false)
			}
		} catch (err) {
			setError(err instanceof Error ? err.message : "Failed to load MITM page")
		} finally {
			setLoading(false)
		}
	}, [])

	useEffect(() => {
		void loadAll()
	}, [loadAll])

	const getActiveProviders = () => connections.filter((c) => c.isActive !== false)

	const hasActiveProviders = () => {
		const active = getActiveProviders()
		return active.some(
			(conn) =>
				getModelsByProviderId(conn.provider).length > 0 ||
				isOpenAICompatibleProvider(conn.provider) ||
				isAnthropicCompatibleProvider(conn.provider),
		)
	}

	const mitmTools = Object.entries(MITM_TOOLS)

	if (loading) {
		return (
			<div className="flex w-full flex-col gap-4">
				<CardSkeleton />
				<CardSkeleton />
			</div>
		)
	}

	return (
		<div className="flex w-full flex-col gap-6">
			{error && (
				<Card padding="sm" className="border-red-500/30 bg-red-500/5">
					<div className="flex items-center justify-between gap-3">
						<p className="text-xs text-red-500">{error}</p>
						<Button size="xs" variant="outline" loading={loading} onClick={() => void loadAll()}>
							Retry
						</Button>
					</div>
				</Card>
			)}
			<div className="flex items-start gap-2 px-3 py-2 rounded-lg bg-yellow-500/10 border border-yellow-500/30">
				<Icon name="warning" size={16} className="text-yellow-500 mt-0.5 shrink-0" />
				<p className="text-xs text-red-600 dark:text-yellow-400 leading-relaxed">
					⚠️ MITM redirects HTTPS traffic from IDE tools (Antigravity, GitHub Copilot, Kiro) through a
					local CA to your providers, which may violate ToS and get your account banned, so use it at
					your own risk.
				</p>
			</div>

			{/* MITM Server Card */}
			<MitmServerCard apiKeys={apiKeys} cloudEnabled={cloudEnabled} onStatusChange={setMitmStatus} />

			{/* Tool Cards */}
			<div className="grid gap-3 sm:gap-4">
				{mitmTools.map(([toolId, tool]) => (
					<MitmToolCard
						key={toolId}
						tool={tool}
						isExpanded={expandedTool === toolId}
						onToggle={() => setExpandedTool(expandedTool === toolId ? null : toolId)}
						serverRunning={mitmStatus.running}
						dnsActive={mitmStatus.dnsStatus?.[toolId] || false}
						hasCachedPassword={mitmStatus.hasCachedPassword || false}
						needsSudoPassword={mitmStatus.needsSudoPassword !== false}
						isWin={mitmStatus.isWin === true}
						apiKeys={apiKeys}
						activeProviders={getActiveProviders()}
						hasActiveProviders={hasActiveProviders()}
						modelAliases={modelAliases}
						cloudEnabled={cloudEnabled}
						onDnsChange={(data) =>
							setMitmStatus((prev) => ({ ...prev, dnsStatus: data.dnsStatus ?? prev.dnsStatus }))
						}
					/>
				))}
			</div>
		</div>
	)
}
