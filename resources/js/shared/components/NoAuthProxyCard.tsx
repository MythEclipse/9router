import { useCallback, useEffect, useState } from "react"
import Badge from "./Badge.tsx"
import Card from "./Card.tsx"
import Icon from "./Icon"
import Select from "./Select.tsx"

const NONE_PROXY_POOL_VALUE = "__none__"
const STRATEGIES = [
	{ value: "none", label: "None (use selected pool or combo)" },
	{ value: "lowest-latency", label: "Lowest latency (nearest / fastest ping)" },
	{ value: "round-robin", label: "Round-robin" },
	{ value: "random", label: "Random" },
]

interface NoAuthProxyCardProps {
	providerId: string
}

export default function NoAuthProxyCard({ providerId }: NoAuthProxyCardProps) {
	const [proxyPools, setProxyPools] = useState([])
	const [proxyPoolId, setProxyPoolId] = useState(NONE_PROXY_POOL_VALUE)
	const [rotateStrategy, setRotateStrategy] = useState("none")
	const [saving, setSaving] = useState(false)
	const [savedFlash, setSavedFlash] = useState(false)

	useEffect(() => {
		let cancelled = false
		Promise.all([
			fetch("/api/proxy-pools?isActive=true", { cache: "no-store" }).then((r) =>
				r.ok ? r.json() : { proxyPools: [] },
			),
			fetch("/api/settings", { cache: "no-store" }).then((r) => (r.ok ? r.json() : {})),
		])
			.then(([poolData, settingsData]) => {
				if (cancelled) return
				setProxyPools(poolData.proxyPools || [])
				const settings = settingsData as {
					providerStrategies?: Record<string, { proxyPoolId?: string; rotateStrategy?: string }>
				}
				const override = (settings.providerStrategies || {})[providerId] || {}
				setProxyPoolId(override.proxyPoolId || NONE_PROXY_POOL_VALUE)
				const loadedStrategy = override.rotateStrategy || "none"
				setRotateStrategy(loadedStrategy === "smart" ? "none" : loadedStrategy)
			})
			.catch(() => {})
		return () => {
			cancelled = true
		}
	}, [providerId])

	const save = useCallback(
		async (poolId, strategy) => {
			setSaving(true)
			try {
				const res = await fetch("/api/settings", { cache: "no-store" })
				const data = res.ok ? await res.json() : {}
				const current = data.providerStrategies || {}
				const override = { ...(current[providerId] || {}) }
				if (poolId === NONE_PROXY_POOL_VALUE) delete override.proxyPoolId
				else override.proxyPoolId = poolId
				if (strategy === "none") delete override.rotateStrategy
				else override.rotateStrategy = strategy
				const updated = { ...current }
				if (Object.keys(override).length === 0) delete updated[providerId]
				else updated[providerId] = override
				await fetch("/api/settings", {
					method: "PATCH",
					headers: { "Content-Type": "application/json" },
					body: JSON.stringify({ providerStrategies: updated }),
				})
				setSavedFlash(true)
				setTimeout(() => setSavedFlash(false), 1500)
			} catch (e) {
				console.log("Save proxy config error:", e)
			} finally {
				setSaving(false)
			}
		},
		[providerId],
	)

	const handlePoolChange = (newPoolId) => {
		setProxyPoolId(newPoolId)
		save(newPoolId, rotateStrategy)
	}

	const handleStrategyChange = (newStrategy) => {
		setRotateStrategy(newStrategy)
		save(proxyPoolId, newStrategy)
	}

	const nonComboPools = proxyPools.filter((pool) => pool.type !== "combo")
	const canRotate = nonComboPools.length >= 2
	const isRotation = rotateStrategy !== "none"
	const defaultPool = nonComboPools.find((pool) => pool.isDefault === true)
	const noneOptionLabel = defaultPool ? `Default (${defaultPool.name})` : "None (direct)"

	const orderedPools = [
		...proxyPools.filter((pool) => pool.type === "combo"),
		...nonComboPools,
	]

	return (
		<Card>
			<div className="flex items-center gap-3 mb-4">
				<div className="inline-flex items-center justify-center w-10 h-10 rounded-full bg-green-500/10 text-green-500">
					<Icon name="lock_open" size={20} />
				</div>
				<div className="flex-1">
					<p className="text-sm font-medium">No authentication required</p>
					<p className="text-xs text-text-muted">
						Ready to use as-is, or route it through a proxy pool or proxy combo to bypass IP-based
						limits.
					</p>
				</div>
				{saving ? (
					<Badge variant="info" size="sm">
						Saving...
					</Badge>
				) : savedFlash ? (
					<Badge variant="success" size="sm">
						Saved
					</Badge>
				) : null}
			</div>

			<Select
				label="Proxy Pool / Combo"
				value={proxyPoolId}
				onChange={(e) => handlePoolChange(e.target.value)}
				disabled={saving || isRotation}
				options={[
					{ value: NONE_PROXY_POOL_VALUE, label: noneOptionLabel },
					...orderedPools.map((pool) => ({
						value: pool.id,
						label:
							pool.type === "combo"
								? `Combo: ${pool.name} (${(pool.poolIds || []).length} pools · ${pool.comboStrategy || "fallback"})`
								: pool.name,
					})),
				]}
				hint={
					isRotation
						? "Global rotation is on, so it uses every active non-combo pool. The selector above is ignored."
						: "Select a Proxy Combo for custom ordered failover or per-combo rotation configured in Proxy Pools."
				}
			/>

			<div className="flex flex-col gap-2 mt-4">
				<label className="text-sm font-medium text-text-main">Global Rotation Strategy</label>
				<select
					value={rotateStrategy}
					onChange={(e) => handleStrategyChange(e.target.value)}
					disabled={saving}
					className="py-2 px-3 text-sm text-text-main bg-white dark:bg-white/5 border border-black/10 dark:border-white/10 rounded-md focus:ring-1 focus:ring-primary/30 focus:border-primary/50 focus:outline-none transition-all disabled:opacity-50"
				>
					{STRATEGIES.map((s) => (
						<option key={s.value} value={s.value} disabled={s.value !== "none" && !canRotate}>
							{s.label}
						</option>
					))}
				</select>
				<p className="text-xs text-text-muted">
					{!canRotate
						? `Need at least 2 active proxy pools for global rotation.`
						: isRotation
							? rotateStrategy === "lowest-latency"
								? `Always picks the active pool with the lowest measured ping (falling back to the nearest region when unmeasured).`
								: rotateStrategy === "round-robin"
									? `Rotating through all ${nonComboPools.length} active pools in order. State is in-memory (resets on restart).`
									: `Picking a random pool from ${nonComboPools.length} active pools each request.`
							: `Uses the selected pool or Proxy Combo above. Create a Proxy Combo in Proxy Pools to configure custom ordered failover or rotation.`}
				</p>
			</div>
		</Card>
	)
}
