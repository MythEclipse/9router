import { Link } from "@inertiajs/react"
import { notFound, useParams, useRouter } from "@/lib/navigation"
import { useEffect, useState } from "react"
import { AddCustomEmbeddingModal, Badge, Button, Card, CardSkeleton, Toggle } from "@/shared/components"
import { useNotificationStore } from "@/store/notificationStore"
import ProviderIcon from "@/shared/components/ProviderIcon"
import {
	AI_PROVIDERS,
	getProvidersByKind,
	MEDIA_PROVIDER_KINDS,
} from "@/shared/constants/providers"
import { getCustomLogo } from "@/shared/utils/providerLogo"
import Icon from "@/shared/components/Icon"

// Kinds that support combos.
// webSearch/webFetch handled by /web page.
const COMBO_KINDS = new Set(["embedding", "systemone", "image", "tts", "stt", "video"])
const COMBO_BASE_NAMES = {
	embedding: "embedding-combo",
	systemone: "systemone-combo",
	image: "image-combo",
	tts: "tts-combo",
	stt: "stt-combo",
	video: "video-combo",
}

function getEffectiveStatus(conn: Record<string, unknown>): string | undefined {
	const isCooldown = Object.entries(conn).some(
		([k, v]) => k.startsWith("modelLock_") && v && new Date(String(v)).getTime() > Date.now(),
	)
	const status = conn.testStatus
	if (status === "unavailable" && !isCooldown) return "active"
	return typeof status === "string" ? status : undefined
}

function MediaProviderCard({ provider, kind, connections, isCustom, onToggle }) {
	const providerInfo = AI_PROVIDERS[provider.id]
	const isNoAuth = !!providerInfo?.noAuth

	const providerConns = connections.filter((c) => c.provider === provider.id)
	const connected = providerConns.filter((c) => {
		const s = getEffectiveStatus(c)
		return s === "active" || s === "success"
	}).length
	const error = providerConns.filter((c) => {
		const s = getEffectiveStatus(c)
		return s === "error" || s === "expired" || s === "unavailable"
	}).length
	const total = providerConns.length
	const allDisabled = total > 0 && providerConns.every((c) => c.isActive === false)

	const handleToggleClick = (e) => {
		e.preventDefault()
		e.stopPropagation()
		if (onToggle) onToggle(provider.id, allDisabled)
	}

	const renderStatus = () => {
		if (isNoAuth)
			return (
				<Badge variant="success" size="sm">
					Ready
				</Badge>
			)
		if (allDisabled)
			return (
				<Badge variant="default" size="sm">
					Disabled
				</Badge>
			)
		if (total === 0) return <span className="text-xs text-text-muted">No connections</span>
		return (
			<>
				{connected > 0 && (
					<Badge variant="success" size="sm" dot>
						{connected} Connected
					</Badge>
				)}
				{error > 0 && (
					<Badge variant="error" size="sm" dot>
						{error} Error
					</Badge>
				)}
				{connected === 0 && error === 0 && (
					<Badge variant="default" size="sm">
						{total} Added
					</Badge>
				)}
			</>
		)
	}

	return (
		<Link href={`/dashboard/media-providers/${kind}/${provider.id}`} className="group">
			<Card
				padding="xs"
				className={`h-full hover:bg-black/[0.01] dark:hover:bg-white/[0.01] transition-colors cursor-pointer ${allDisabled ? "opacity-50" : ""}`}
			>
				<div className="flex min-w-0 items-center justify-between gap-3">
					<div className="flex min-w-0 items-center gap-3">
						<div
							className="size-8 rounded-lg flex items-center justify-center shrink-0"
							style={{
								backgroundColor: `${provider.color?.length > 7 ? provider.color : (provider.color ?? "#888") + "15"}`,
							}}
						>
							<ProviderIcon
								src={getCustomLogo(provider) || `/providers/${provider.id}.png`}
								alt={provider.name}
								size={30}
								className="object-contain rounded-lg max-w-[30px] max-h-[30px]"
								fallbackText={provider.textIcon || provider.id.slice(0, 2).toUpperCase()}
								fallbackColor={provider.color}
							/>
						</div>
						<div className="min-w-0">
							<h3 className="font-semibold text-sm">{provider.name}</h3>
							<div className="flex items-center gap-2 mt-0.5 flex-wrap">
								{isCustom && (
									<Badge variant="default" size="sm">
										Custom
									</Badge>
								)}
								{renderStatus()}
							</div>
						</div>
					</div>
					{total > 0 && (
						<div
							className="shrink-0 opacity-100 transition-opacity sm:opacity-0 sm:group-hover:opacity-100"
							onClick={handleToggleClick}
						>
							<Toggle size="sm" checked={!allDisabled} onChange={() => {}} />
						</div>
					)}
				</div>
			</Card>
		</Link>
	)
}

function ComboList({ combos }) {
	if (combos.length === 0) return null
	return (
		<div className="flex flex-col gap-2">
			{combos.map((combo) => (
				<Link key={combo.id} href={`/dashboard/media-providers/combo/${combo.id}`}>
					<Card
						padding="xs"
						className="hover:bg-black/[0.02] dark:hover:bg-white/[0.02] transition-colors cursor-pointer"
					>
						<div className="flex min-w-0 items-center gap-3">
							<Icon name="layers" size={18} className="text-primary" />
							<code className="text-sm font-mono font-medium flex-1 truncate">{combo.name}</code>
							<div className="flex flex-wrap items-center gap-1 sm:shrink-0">
								{combo.models.slice(0, 6).map((entry, i) => {
									const pid = typeof entry === "string" ? entry.split("/")[0] : ""
									const p = AI_PROVIDERS[pid]
									return (
										<div
											key={`${entry}-${i}`}
											title={p?.name || entry}
											className="size-5 rounded flex items-center justify-center"
											style={{ backgroundColor: `${p?.color ?? "#888"}15` }}
										>
											<ProviderIcon
												src={`/providers/${pid}.png`}
												alt={p?.name || pid}
												size={18}
												className="object-contain rounded max-w-[18px] max-h-[18px]"
												fallbackText={p?.textIcon || pid.slice(0, 2).toUpperCase()}
												fallbackColor={p?.color}
											/>
										</div>
									)
								})}
								{combo.models.length > 6 && (
									<span className="text-[10px] text-text-muted ml-1">+{combo.models.length - 6}</span>
								)}
							</div>
							<span className="text-[11px] text-text-muted shrink-0">{combo.models.length}</span>
							<Icon name="chevron_right" size={16} className="text-text-muted" />
						</div>
					</Card>
				</Link>
			))}
		</div>
	)
}

export default function MediaProviderKindPage() {
	const params = useParams<{ kind: string }>()
	const kind = typeof params.kind === "string" ? params.kind : (params.kind?.[0] ?? "")
	const router = useRouter()
	const [connections, setConnections] = useState([])
	const [customNodes, setCustomNodes] = useState([])
	const [combos, setCombos] = useState([])
	const [showAddCustomEmbedding, setShowAddCustomEmbedding] = useState(false)
	const [loading, setLoading] = useState(true)
	const [creatingCombo, setCreatingCombo] = useState(false)
	const notify = useNotificationStore()

	// webSearch/webFetch listing pages are merged into /web
	useEffect(() => {
		if (kind === "webSearch" || kind === "webFetch") {
			router.replace("/dashboard/media-providers/web")
		}
	}, [kind, router])

	const kindConfig = MEDIA_PROVIDER_KINDS.find((k) => k.id === kind)
	const isEmbedding = kind === "embedding"
	const supportsCombo = COMBO_KINDS.has(kind)

	useEffect(() => {
		if (!kindConfig) return
		let cancelled = false
		setLoading(true)
		const requests: Promise<void>[] = [
			fetch("/api/providers", { cache: "no-store" })
				.then((r) => (r.ok ? r.json() : { connections: [] }))
				.then((d) => {
					if (!cancelled) setConnections(d.connections || [])
				})
				.catch(() => {}),
		]
		if (isEmbedding) {
			requests.push(
				fetch("/api/provider-nodes", { cache: "no-store" })
					.then((r) => (r.ok ? r.json() : { nodes: [] }))
					.then((d) => {
						if (!cancelled)
							setCustomNodes((d.nodes || []).filter((n) => n.type === "custom-embedding"))
					})
					.catch(() => {}),
			)
		}
		if (supportsCombo) {
			requests.push(
				fetch("/api/combos", { cache: "no-store" })
					.then((r) => (r.ok ? r.json() : { combos: [] }))
					.then((d) => {
						if (!cancelled) setCombos(d.combos || [])
					})
					.catch(() => {}),
			)
		}
		Promise.all(requests).finally(() => {
			if (!cancelled) setLoading(false)
		})
		return () => {
			cancelled = true
		}
	}, [isEmbedding, supportsCombo, kindConfig])

	if (!kindConfig) return notFound()
	if (loading) {
		return (
			<div className="flex flex-col gap-4">
				<CardSkeleton />
				<CardSkeleton />
			</div>
		)
	}

	const providers = getProvidersByKind(kind)
	const kindCombos = combos.filter((c) => c.kind === kind)

	// Map custom nodes to MediaProviderCard shape
	const customProviders = customNodes.map((n) => ({
		id: n.id,
		name: n.name || "Custom Embedding",
		color: "#6366F1",
		textIcon: "CE",
		logo: n.logo,
	}))

	const allProviders = [...providers, ...customProviders]

	const handleToggleProvider = async (providerId, newActive) => {
		const providerConns = connections.filter((c) => c.provider === providerId)
		const previous = connections
		setConnections((prev) =>
			prev.map((c) => (c.provider === providerId ? { ...c, isActive: newActive } : c)),
		)
		const results = await Promise.allSettled(
			providerConns.map((c) =>
				fetch(`/api/providers/${c.id}`, {
					method: "PUT",
					headers: { "Content-Type": "application/json" },
					body: JSON.stringify({ isActive: newActive }),
				}),
			),
		)
		const failed = results.some(
			(r) => r.status === "rejected" || (r.status === "fulfilled" && !r.value.ok),
		)
		if (failed) {
			setConnections(previous)
			notify.error("Failed to update provider state")
		}
	}

	const handleCreateCombo = async () => {
		if (creatingCombo) return
		setCreatingCombo(true)
		try {
			const base = COMBO_BASE_NAMES[kind] || `${kind}-combo`
			let name = base
			let i = 1
			const existing = new Set(combos.map((c) => c.name))
			while (existing.has(name)) {
				name = `${base}-${i++}`
			}
			const res = await fetch("/api/combos", {
				method: "POST",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({ name, models: [], kind }),
			})
			if (res.ok) {
				const created = await res.json()
				router.push(`/dashboard/media-providers/combo/${created.id}`)
			} else {
				const err = await res.json().catch(() => ({}))
				notify.error(err.error || "Failed to create combo")
			}
		} catch (err) {
			notify.error(err?.message || "Failed to create combo")
		} finally {
			setCreatingCombo(false)
		}
	}

	return (
		<div className="flex flex-col gap-6">
			{(isEmbedding || supportsCombo) && (
				<div className="flex items-center justify-end gap-2">
					{supportsCombo && (
						<Button size="sm" icon="add" loading={creatingCombo} onClick={handleCreateCombo}>
							Create Combo
						</Button>
					)}
					{isEmbedding && (
						<Button size="sm" icon="add" onClick={() => setShowAddCustomEmbedding(true)}>
							Add Custom Embedding
						</Button>
					)}
				</div>
			)}

			{supportsCombo && kindCombos.length > 0 && <ComboList combos={kindCombos} />}

			{allProviders.length === 0 ? (
				<div className="text-center py-12 border border-dashed border-border rounded-xl text-text-muted text-sm">
					No providers support <strong>{kindConfig.label}</strong> yet.
				</div>
			) : (
				<div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4 gap-4">
					{providers.map((provider) => (
						<MediaProviderCard
							key={provider.id}
							provider={provider}
							kind={kind}
							connections={connections}
							isCustom={false}
							onToggle={handleToggleProvider}
						/>
					))}
					{customProviders.map((provider) => (
						<MediaProviderCard
							key={provider.id}
							provider={provider}
							kind={kind}
							connections={connections}
							isCustom
							onToggle={handleToggleProvider}
						/>
					))}
				</div>
			)}

			{isEmbedding && (
				<AddCustomEmbeddingModal
					isOpen={showAddCustomEmbedding}
					onClose={() => setShowAddCustomEmbedding(false)}
					onCreated={(node) => {
						setCustomNodes((prev) => [...prev, node])
						setShowAddCustomEmbedding(false)
					}}
				/>
			)}
		</div>
	)
}
