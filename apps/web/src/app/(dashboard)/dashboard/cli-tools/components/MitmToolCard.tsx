"use client"

import Image from "next/image"
import { useCallback, useEffect, useRef, useState } from "react"
import { Badge, Button, Card, Input, ModelSelectModal } from "@/shared/components"
import { TOOL_HOSTS } from "@/shared/constants/mitmToolHosts"
import Icon from "../../../../../shared/components/Icon"

/**
 * Per-tool MITM card - shows DNS status + model mappings.
 * - Auto-saves model mapping on blur or modal select
 * - Skips sudo modal if password is already cached
 * - Model mappings can only be edited when DNS is active
 */
export default function MitmToolCard({
	tool,
	isExpanded,
	onToggle,
	serverRunning,
	dnsActive,
	hasCachedPassword,
	needsSudoPassword,
	isWin,
	apiKeys,
	activeProviders,
	hasActiveProviders,
	modelAliases = {},
	cloudEnabled,
	onDnsChange,
}) {
	const [loading, setLoading] = useState(false)
	const [warning, setWarning] = useState(null)
	const [showPasswordModal, setShowPasswordModal] = useState(false)
	const [sudoPassword, setSudoPassword] = useState("")
	const [pendingDnsAction, setPendingDnsAction] = useState(null)
	const [modalError, setModalError] = useState(null)
	const [modelMappings, setModelMappings] = useState({})
	const [modalOpen, setModalOpen] = useState(false)
	const [currentEditingAlias, setCurrentEditingAlias] = useState(null)
	/**
	 * The models this tool's own catalogue defines, keyed by the id the IDE sends.
	 *
	 * Starts as the entry's `defaultModels` so the card renders immediately, then is replaced
	 * by the provider registry's list. The registry is the same source the executors route
	 * against, so a model the provider added appears without a code change and one it dropped
	 * stops being offered. If the fetch fails the prop is kept — a stale list is worse than a
	 * current one but better than an empty card.
	 */
	const [catalogueModels, setCatalogueModels] = useState([
		...(tool.sentinelModels || []),
		...(tool.defaultModels || []),
	])

	const loadSavedMappings = useCallback(async () => {
		try {
			const res = await fetch(`/api/cli-tools/antigravity-mitm/alias?tool=${tool.id}`)
			if (res.ok) {
				const data = await res.json()
				if (Object.keys(data.aliases || {}).length > 0) setModelMappings(data.aliases)
			}
		} catch {
			/* ignore */
		}
	}, [tool.id])

	const mappingsLoadedForRef = useRef(null)

	const loadMappingsOnce = useCallback(async () => {
		if (mappingsLoadedForRef.current === tool.id) return
		mappingsLoadedForRef.current = tool.id
		await loadSavedMappings()
	}, [tool.id, loadSavedMappings])

	const mitmHosts = TOOL_HOSTS[tool.id] ?? []
	const canRunWithoutPassword = isWin || hasCachedPassword || needsSudoPassword === false

	// Fetching saved mappings is data synchronization; it is started in a timer
	// task so expanding the card does not setState synchronously in the effect.
	useEffect(() => {
		if (!isExpanded) return
		const timer = setTimeout(() => {
			void loadMappingsOnce()
		}, 0)
		return () => clearTimeout(timer)
	}, [isExpanded, tool.id, loadMappingsOnce])

	/**
	 * Replace the hard-coded list with the provider registry's, once the card is opened.
	 *
	 * Gated on `isExpanded` for the same reason the mappings are: the catalogue is only
	 * needed when the mapping rows render, and a collapsed card should not spend a request.
	 */
	useEffect(() => {
		if (!isExpanded) return
		let cancelled = false
		void (async () => {
			try {
				const res = await fetch(
					`/api/cli-tools/provider-catalogue?tool=${encodeURIComponent(tool.id)}`,
					{ cache: "no-store" },
				)
				if (!res.ok) return
				const data = await res.json()
				const models = Array.isArray(data?.models) ? data.models : []
				if (cancelled || models.length === 0) return
				setCatalogueModels([
					...(tool.sentinelModels || []),
					...models.map((model) => ({
						id: model.id,
						name: model.name,
						alias: model.id,
					})),
				])
			} catch {
				/* keep the prop's list */
			}
		})()
		return () => {
			cancelled = true
		}
	}, [isExpanded, tool.id])

	const saveMappings = useCallback(
		async (mappings) => {
			try {
				await fetch("/api/cli-tools/antigravity-mitm/alias", {
					method: "PUT",
					headers: { "Content-Type": "application/json" },
					body: JSON.stringify({ tool: tool.id, mappings }),
				})
			} catch {
				/* ignore */
			}
		},
		[tool.id],
	)

	const handleMappingBlur = (alias, value) => {
		saveMappings({ ...modelMappings, [alias]: value })
	}

	const handleModelMappingChange = (alias, value) => {
		setModelMappings((prev) => ({ ...prev, [alias]: value }))
	}

	const openModelSelector = (alias) => {
		setCurrentEditingAlias(alias)
		setModalOpen(true)
	}

	const handleModelSelect = (model) => {
		if (!currentEditingAlias || model.isPlaceholder) return
		const updated = { ...modelMappings, [currentEditingAlias]: model.value }
		setModelMappings(updated)
		saveMappings(updated)
	}

	const handleDnsToggle = () => {
		if (!serverRunning) return
		const action = dnsActive ? "disable" : "enable"
		if (canRunWithoutPassword) {
			doDnsAction(action, "")
		} else {
			setPendingDnsAction(action)
			setShowPasswordModal(true)
			setModalError(null)
		}
	}

	const doDnsAction = async (action, password) => {
		setLoading(true)
		setWarning(null)
		try {
			const res = await fetch("/api/cli-tools/antigravity-mitm", {
				method: "PATCH",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({ tool: tool.id, action, sudoPassword: password }),
			})
			const data = await res.json()
			if (!res.ok) throw new Error(data.error || "Failed to toggle DNS")

			if (action === "enable") {
				setWarning(`Restart ${tool.name} to apply changes`)
			}

			setShowPasswordModal(false)
			setSudoPassword("")
			onDnsChange?.(data)
		} catch {
			/* ignore */
		} finally {
			setLoading(false)
			setPendingDnsAction(null)
		}
	}

	const handleConfirmPassword = () => {
		if (!sudoPassword.trim()) {
			setModalError("Sudo password is required")
			return
		}
		doDnsAction(pendingDnsAction, sudoPassword)
	}

	return (
		<>
			<Card padding="xs" className="overflow-hidden">
				<div
					className="flex items-start justify-between gap-3 hover:cursor-pointer sm:items-center"
					onClick={onToggle}
				>
					<div className="flex min-w-0 items-center gap-3">
						<div className="size-8 flex items-center justify-center shrink-0">
							<Image
								src={tool.image}
								alt={tool.name}
								width={32}
								height={32}
								className="size-8 object-contain rounded-lg"
								sizes="32px"
								onError={(e) => {
									e.currentTarget.style.display = "none"
								}}
								loading="lazy"
								decoding="async"
							/>
						</div>
						<div className="min-w-0">
							<div className="flex flex-wrap items-center gap-2">
								<h3 className="font-medium text-sm">{tool.name}</h3>
								{!serverRunning ? (
									<Badge variant="default" size="sm">
										Server off
									</Badge>
								) : dnsActive ? (
									<Badge variant="success" size="sm">
										Active
									</Badge>
								) : (
									<Badge variant="warning" size="sm">
										DNS off
									</Badge>
								)}
							</div>
							<p className="text-xs text-text-muted sm:truncate">
								Intercept {tool.name} requests via MITM proxy
							</p>
						</div>
					</div>
					<Icon
						name="expand_more"
						size={20}
						className={`text-text-muted transition-transform ${isExpanded ? "rotate-180" : ""}`}
					/>
				</div>

				{isExpanded && (
					<div className="mt-4 pt-4 border-t border-border flex flex-col gap-4">
						{/* Hosts */}
						{mitmHosts.length > 0 && (
							<div className="mt-2 rounded-md border border-border bg-surface/50 px-2 py-1.5">
								<p className="text-[10px] font-medium tracking-wide text-text-main/80 mb-1">
									Edit hosts file manually to add the following entries:
								</p>
								<ul className="list-none space-y-0.5 font-mono text-[10px] text-text-muted break-all">
									{mitmHosts.map((h) => (
										<li key={h}>127.0.0.1 {h}</li>
									))}
								</ul>
							</div>
						)}
						{/* Info */}
						<div className="flex flex-col gap-0.5 text-[11px] text-text-muted px-1">
							<p>Toggle DNS to redirect {tool.name} traffic through 9Router via MITM.</p>
							{!dnsActive && (
								<p className="text-amber-600 text-[10px] mt-1">⚠️ Enable DNS to edit model mappings</p>
							)}
						</div>

						{/* Model Mappings */}
						{catalogueModels.length > 0 && (
							<div className="flex flex-col gap-2">
								{catalogueModels.map((model) => (
									<div
										key={model.alias}
										className="grid grid-cols-1 gap-1.5 sm:grid-cols-[9rem_auto_1fr_auto] sm:items-center sm:gap-2"
									>
										<span className="text-xs font-semibold text-text-main sm:text-right">{model.name}</span>
										<Icon name="arrow_forward" size={14} className="hidden text-text-muted sm:inline" />
										<div className="relative w-full min-w-0">
											<input
												type="text"
												value={modelMappings[model.alias] || ""}
												onChange={(e) => handleModelMappingChange(model.alias, e.target.value)}
												onBlur={(e) => handleMappingBlur(model.alias, e.target.value)}
												placeholder="provider/model-id"
												disabled={!dnsActive}
												className={`w-full min-w-0 pl-2 pr-7 py-2 bg-surface rounded border border-border text-xs focus:outline-none focus:ring-1 focus:ring-primary/50 sm:py-1.5 ${!dnsActive ? "opacity-50 cursor-not-allowed" : ""}`}
											/>
											{modelMappings[model.alias] && (
												<button
													onClick={() => {
														handleModelMappingChange(model.alias, "")
														saveMappings({ ...modelMappings, [model.alias]: "" })
													}}
													className="absolute right-1 top-1/2 -translate-y-1/2 p-0.5 text-text-muted hover:text-red-500 rounded transition-colors"
													title="Clear"
												>
													<Icon name="close" size={14} />
												</button>
											)}
										</div>
										<button
											onClick={() => openModelSelector(model.alias)}
											disabled={!hasActiveProviders || !dnsActive}
											className={`rounded border px-2 py-2 text-xs transition-colors sm:py-1.5 ${hasActiveProviders && dnsActive ? "bg-surface border-border hover:border-primary cursor-pointer" : "opacity-50 cursor-not-allowed border-border"}`}
										>
											Select
										</button>
									</div>
								))}
							</div>
						)}

						{catalogueModels.length === 0 && (
							<p className="text-xs text-text-muted px-1">Model mappings will be available soon.</p>
						)}

						{/* Start / Stop DNS button */}
						<div className="flex flex-col gap-2 sm:items-start">
							{dnsActive ? (
								<button
									onClick={handleDnsToggle}
									disabled={!serverRunning || loading}
									className="flex w-full items-center justify-center gap-1.5 rounded-lg border border-red-500/30 bg-red-500/10 px-4 py-2 text-xs font-medium text-red-500 transition-colors hover:bg-red-500/20 disabled:cursor-not-allowed disabled:opacity-50 sm:w-auto sm:py-1.5"
								>
									<Icon name="stop_circle" size={16} />
									Stop DNS
								</button>
							) : (
								<button
									onClick={handleDnsToggle}
									disabled={!serverRunning || loading}
									className="flex w-full items-center justify-center gap-1.5 rounded-lg border border-primary/30 bg-primary/10 px-4 py-2 text-xs font-medium text-primary transition-colors hover:bg-primary/20 disabled:cursor-not-allowed disabled:opacity-50 sm:w-auto sm:py-1.5"
								>
									<Icon name="play_circle" size={16} />
									Start DNS
								</button>
							)}

							{/* Warning below button */}
							{warning && (
								<div className="flex items-center gap-2 px-2 py-1.5 rounded text-xs text-amber-500">
									<Icon name="warning" size={14} />
									<span>{warning}</span>
								</div>
							)}
						</div>
					</div>
				)}
			</Card>

			{/* Password Modal */}
			{showPasswordModal && (
				<div className="fixed inset-0 z-50 flex items-center justify-center bg-scrim backdrop-blur-sm">
					<div className="mx-4 flex w-full max-w-sm flex-col gap-4 rounded-xl border border-border bg-surface p-5 shadow-xl sm:p-6">
						<h3 className="font-semibold text-text-main">Sudo Password Required</h3>
						<div className="flex items-start gap-3 p-3 bg-yellow-500/10 border border-yellow-500/30 rounded-lg">
							<Icon name="warning" size={20} className="text-yellow-500" />
							<p className="text-xs text-text-muted">Required to modify /etc/hosts and flush DNS cache</p>
						</div>
						<Input
							type="password"
							placeholder="Enter sudo password"
							value={sudoPassword}
							onChange={(e) => setSudoPassword(e.target.value)}
							onKeyDown={(e) => {
								if (e.key === "Enter" && !loading) handleConfirmPassword()
							}}
						/>
						{modalError && (
							<div className="flex items-center gap-2 px-2 py-1.5 rounded text-xs bg-red-500/10 text-red-600">
								<Icon name="error" size={14} />
								<span>{modalError}</span>
							</div>
						)}
						<div className="flex items-center justify-end gap-2">
							<Button
								variant="ghost"
								size="sm"
								onClick={() => {
									setShowPasswordModal(false)
									setSudoPassword("")
									setModalError(null)
								}}
								disabled={loading}
							>
								Cancel
							</Button>
							<Button variant="primary" size="sm" onClick={handleConfirmPassword} loading={loading}>
								Confirm
							</Button>
						</div>
					</div>
				</div>
			)}

			{/* Model Select Modal */}
			{modalOpen && (
				<ModelSelectModal
					isOpen={modalOpen}
					onClose={() => setModalOpen(false)}
					onSelect={handleModelSelect}
					selectedModel={currentEditingAlias ? modelMappings[currentEditingAlias] : null}
					activeProviders={activeProviders}
					modelAliases={modelAliases}
					title={`Select model for ${currentEditingAlias}`}
				/>
			)}
		</>
	)
}
