import { Link } from "@inertiajs/react"
import { useRouter, useSearchParams } from "@/lib/navigation"
import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import { AI_PROVIDERS, FREE_PROVIDERS } from "@/shared/constants/providers"
import type { UsageCounters } from "@/shared/types/domain"
import { createResilientEventSource } from "@/shared/utils/resilientEventSource"

/** One group produced by `groupDataByKey`: a key plus its rows. */
interface UsageGroup {
	groupKey: string
	items: {
		requests?: number
		promptTokens?: number
		completionTokens?: number
		cachedTokens?: number
		totalTokens?: number
		cost?: number
		inputCost?: number
		cachedCost?: number
		outputCost?: number
		pending?: number
		lastUsed?: string
		resolvedModel?: string
		provider?: string
		rawModel?: string
		accountName?: string
		apiKeyMasked?: string
		endpoint?: string
		keyName?: string
	}[]
	summary: {
		requests: number
		promptTokens: number
		completionTokens: number
		cachedTokens: number
		totalTokens: number
		cost: number
		inputCost: number
		cachedCost: number
		outputCost: number
		pending: number
		lastUsed: string | null
		resolvedModel?: string
		provider?: string
		rawModel?: string
		accountName?: string
		apiKeyMasked?: string
		endpoint?: string
		keyName?: string
	}
}

// Keep providers without serviceKinds (default LLM) or with "llm" in serviceKinds
function isLLMProvider(id) {
	const p = AI_PROVIDERS[id]
	if (!p?.serviceKinds) return true
	return p.serviceKinds.includes("llm")
}

import dynamic from "@/lib/lazyComponent"
import AvailableModelsCard from "@/features/dashboard/usage/components/AvailableModelsCard"
import KeyQuotaCard from "@/features/dashboard/usage/components/KeyQuotaCard"
import OverviewCards from "@/features/dashboard/usage/components/OverviewCards"
import {
	ActivityHeatmap,
	bucketTimestampsByDowHour,
} from "@/features/dashboard/usage/components/UsageChartsBits"
import UsageTable, { fmt, fmtTime } from "@/features/dashboard/usage/components/UsageTable"
import Badge from "./Badge.tsx"
import Card from "./Card.tsx"
import Icon from "./Icon"

// Lazy-load: keeps @xyflow/react and recharts out of the initial bundle
const ProviderTopology = dynamic(
	() => import("@/features/dashboard/usage/components/ProviderTopology"),
	{ ssr: false },
)
const UsageChart = dynamic(
	() => import("@/features/dashboard/usage/components/UsageChart"),
	{ ssr: false },
)
const ProviderBarChart = dynamic(
	() => import("@/features/dashboard/usage/components/ProviderBarChart"),
	{ ssr: false },
)
const TopModelsChart = dynamic(
	() => import("@/features/dashboard/usage/components/TopModelsChart"),
	{ ssr: false },
)

function timeAgo(timestamp: string | number | Date) {
	const diff = Math.floor((Date.now() - new Date(timestamp).getTime()) / 1000)
	if (diff < 60) return `${diff}s ago`
	if (diff < 3600) return `${Math.floor(diff / 60)}m ago`
	if (diff < 86400) return `${Math.floor(diff / 3600)}h ago`
	return `${Math.floor(diff / 86400)}d ago`
}

// Auto-update time display every second without re-rendering parent
function TimeAgo({ timestamp }) {
	const [, setTick] = useState(0)

	useEffect(() => {
		const timer = setInterval(() => setTick((t) => t + 1), 1000)
		return () => clearInterval(timer)
	}, [])

	return <>{timeAgo(timestamp)}</>
}

interface UsageStatsProps {
	period?: string
	setPeriod?: (period: string) => void
	hidePeriodSelector?: boolean
}

function TopologyUnavailableNote() {
	return (
		<div className="rounded-lg border border-border-subtle bg-surface/40 px-3 py-2.5">
			<span className="text-[11px] text-text-muted/70">
				The provider map is not available for this key. The usage numbers and the request list are.
			</span>
		</div>
	)
}

/**
 * One lane of the live stream.
 *
 * Ids match `serviceKindOf` in the db layer (packages/db/src/helpers/serviceKind.ts):
 * the row says which lane served it and this table only decides how that lane is
 * drawn, so a new lane on the gateway side does not need a second taxonomy here.
 * Anything unrecognised falls back to the LLM box rather than disappearing.
 */
const LIVE_LANES: Record<string, { label: string; icon: string; accent: string }> = {
	llm: { label: "LLM", icon: "stream", accent: "text-primary" },
	embedding: { label: "Embedding", icon: "data_array", accent: "text-info" },
	systemone: { label: "System One", icon: "psychology", accent: "text-warning" },
	image: { label: "Image", icon: "brush", accent: "text-success" },
	imageToText: { label: "Image to Text", icon: "image_search", accent: "text-success" },
	tts: { label: "Text to Speech", icon: "record_voice_over", accent: "text-danger" },
	stt: { label: "Speech to Text", icon: "mic", accent: "text-danger" },
	music: { label: "Music", icon: "music_note", accent: "text-danger" },
	video: { label: "Video", icon: "movie", accent: "text-warning" },
	webSearch: { label: "Web Search", icon: "travel_explore", accent: "text-info" },
	webFetch: { label: "Web Fetch", icon: "language", accent: "text-info" },
	other: { label: "Other", icon: "bolt", accent: "text-text-muted" },
}

/**
 * Box order. Chat first because it is the bulk of the traffic, then the lanes
 * added later. Ordering by first arrival would make the boxes jump around while
 * the stream is live.
 */
const LIVE_LANE_ORDER = Object.keys(LIVE_LANES)

/** Height of one lane box. Fixed so a lane that goes quiet does not shrink the row. */
const LIVE_LANE_HEIGHT = 288

function laneOf(request) {
	const kind = request?.kind
	return typeof kind === "string" && LIVE_LANES[kind] ? kind : "llm"
}

/** Split the flat stream into one bucket per lane, in box order. */
function groupByLane(requests = []) {
	const buckets = {}
	for (const request of requests) {
		const kind = laneOf(request)
		if (!buckets[kind]) buckets[kind] = []
		buckets[kind].push(request)
	}
	return LIVE_LANE_ORDER.filter((kind) => buckets[kind]?.length).map((kind) => ({
		kind,
		requests: buckets[kind],
	}))
}

function LiveRequestRow({ request: r }) {
	const ok = !r.status || r.status === "ok" || r.status === "success"
	const cleanModel = (r.model || "unknown").replace(/^\/+/, "")
	// An image or a synthesised voice bills per unit and reports no tokens. A dash
	// says "this lane has no token count" instead of claiming a real 0↑ 0↓.
	const spentTokens = r.promptTokens > 0 || r.completionTokens > 0 || r.cachedTokens > 0
	return (
		<tr className="hover:bg-bg-hover transition-colors group">
			<td className="py-2 pl-3 pr-1 text-center align-middle">
				<span className={`inline-block size-2 rounded-full ${ok ? "bg-success" : "bg-danger"}`} />
			</td>
			<td
				className="py-2 px-2 font-mono text-xs text-text-main align-middle min-w-0"
				title={cleanModel}
			>
				<div className="flex flex-col sm:flex-row sm:items-center gap-1 sm:gap-1.5">
					<span className="truncate max-w-[120px] sm:max-w-[150px] font-medium text-text-main group-hover:text-primary transition-colors">
						{cleanModel}
					</span>
					{!r.isCombo && r.requestedModel && r.requestedModel !== cleanModel && (
						<span
							className="text-[9px] font-mono text-text-muted/70 truncate max-w-[90px] self-start sm:self-auto"
							title={`requested as ${r.requestedModel}`}
						>
							← {r.requestedModel}
						</span>
					)}
					{r.isCombo && (
						<span
							className="text-[9px] font-mono px-1 py-0.2 rounded bg-primary/10 text-primary border border-primary/20"
							title={`Combo called: ${r.requestedModel || "unknown"}`}
						>
							combo: {r.requestedModel || "unknown"}
						</span>
					)}
					{r.provider && (
						<span
							className="text-[9px] uppercase font-mono px-1 py-0.2 rounded bg-surface-2 text-text-muted/90 self-start sm:self-auto border border-border-subtle truncate max-w-[90px]"
							title={r.provider}
						>
							{r.provider}
						</span>
					)}
				</div>
			</td>
			<td className="py-2 px-2 text-right whitespace-nowrap align-middle">
				{spentTokens ? (
					<div className="inline-flex items-center gap-1 font-mono text-[11px] sm:text-xs">
						<span className="text-text-main font-medium">{fmt(r.promptTokens)}↑</span>
						<span className="text-success font-medium">{fmt(r.completionTokens)}↓</span>
						{r.cachedTokens > 0 && (
							<span
								className="text-[9px] sm:text-[10px] text-info bg-info/10 px-1 py-0.5 rounded leading-none border border-info/20"
								title={`${fmt(r.cachedTokens)} cache-hit tokens`}
								aria-label={`${fmt(r.cachedTokens)} cache-hit tokens`}
							>
								⚡{fmt(r.cachedTokens)}
							</span>
						)}
					</div>
				) : (
					<span className="text-text-muted/50" title="This lane reports no tokens">
						—
					</span>
				)}
			</td>
			<td className="py-2 pl-2 pr-3 text-right text-text-muted whitespace-nowrap align-middle text-[11px] font-mono">
				<TimeAgo timestamp={r.timestamp} />
			</td>
		</tr>
	)
}

/** One box: everything one lane served, newest first. */
function LiveRequestCard({ kind, requests, height = LIVE_LANE_HEIGHT }) {
	const lane = LIVE_LANES[kind] ?? LIVE_LANES.other
	return (
		<Card
			className="flex min-w-0 flex-col overflow-hidden bg-surface border border-border-subtle"
			padding="none"
			style={{ height }}
		>
			<div className="px-3.5 sm:px-4 py-2.5 border-b border-border-subtle shrink-0 flex items-center justify-between gap-2 bg-surface-2/40">
				<div className="flex min-w-0 items-center gap-2">
					<Icon name={lane.icon} size={15} className={lane.accent} />
					<span className="truncate text-xs font-semibold text-text-muted uppercase tracking-wider">
						{lane.label}
					</span>
				</div>
				<div className="flex items-center gap-2 shrink-0">
					<span className="inline-block size-1.5 rounded-full bg-success animate-pulse" />
					<span className="text-[11px] text-text-muted font-mono">{requests.length} logged</span>
				</div>
			</div>
			<div className="flex-1 overflow-y-auto custom-scrollbar">
				<table className="w-full border-collapse text-xs">
					<thead className="sticky top-0 bg-surface/95 backdrop-blur-xs border-b border-border-subtle z-10">
						<tr>
							<th className="py-2 pl-3 pr-1 text-center font-semibold text-text-muted w-6" title="Status">
								<Icon
									name="radio_button_checked"
									size={11}
									className="leading-none select-none text-text-muted/60"
								/>
							</th>
							<th className="py-2 px-2 text-left font-semibold text-text-muted">
								<span className="hidden xl:inline">Model &amp; Channel</span>
								<span className="xl:hidden">Model</span>
							</th>
							<th className="py-2 px-2 text-right font-semibold text-text-muted whitespace-nowrap">
								Tokens (In / Out)
							</th>
							<th className="py-2 pl-2 pr-3 text-right font-semibold text-text-muted whitespace-nowrap">
								Time
							</th>
						</tr>
					</thead>
					<tbody className="divide-y divide-border-subtle/50">
						{requests.map((r, i) => (
							<LiveRequestRow key={`${r.timestamp}-${i}`} request={r} />
						))}
					</tbody>
				</table>
			</div>
		</Card>
	)
}

/**
 * The live request stream, one box per lane.
 *
 * Every lane the gateway serves is recorded through the same usage write path, so
 * this list used to read as if the install only ever chatted: an embedding or a
 * System One decision was either filtered out upstream or buried in a chat-shaped
 * table. The rows now carry their lane, and each lane gets its own box — one
 * column when a single lane has traffic (the common case), packed side by side
 * once there are more.
 */
function LiveRequestStream({ requests = [] }) {
	const lanes = useMemo(() => groupByLane(requests), [requests])
	// Two columns at most, and only from `lg`: a box holds the same four-column
	// table the old single card did, and that table needs ~470px to keep Tokens
	// and Time from clipping.
	const columns = lanes.length > 1 ? "grid-cols-1 lg:grid-cols-2" : "grid-cols-1"

	return (
		<div className="flex min-w-0 flex-col gap-3">
			<div className="flex items-center justify-between gap-2">
				<div className="flex min-w-0 items-center gap-2">
					<Icon name="stream" size={15} className="text-text-muted" />
					<span className="truncate text-xs font-semibold text-text-muted uppercase tracking-wider">
						Live Requests Stream
					</span>
				</div>
				<div className="flex items-center gap-2 shrink-0">
					<span className="inline-block size-1.5 rounded-full bg-success animate-pulse" />
					<span className="text-[11px] text-text-muted font-mono">{requests.length} logged</span>
				</div>
			</div>

			{!requests.length ? (
				<Card
					className="flex min-w-0 flex-col items-center justify-center gap-2 border border-border-subtle bg-surface px-4 text-center"
					padding="none"
					style={{ height: 200 }}
				>
					<span className="text-text-muted text-sm">No requests logged for this timeframe.</span>
					<Link href="/dashboard/endpoint" className="text-xs text-primary hover:underline font-medium">
						Send an API request to see real-time streaming metrics →
					</Link>
				</Card>
			) : (
				<div className={`grid min-w-0 gap-3 ${columns}`}>
					{lanes.map((lane) => (
						<LiveRequestCard key={lane.kind} kind={lane.kind} requests={lane.requests} />
					))}
				</div>
			)}
		</div>
	)
}

function sortData(dataMap, pendingMap: Record<string, number> = {}, sortBy, sortOrder) {
	return Object.entries(dataMap || {})
		.map(([key, data]) => {
			const row = data as UsageCounters
			const totalTokens = (row.promptTokens || 0) + (row.completionTokens || 0)
			const totalCost = row.cost || 0
			// ponytail: cost split is a token-share allocation of the (rate-accurate)
			// server total, not a per-rate recompute. cached is a subset of prompt, so
			// peel it out of the input share. Upgrade to a stored per-component cost
			// breakdown if exact cached-rate cost display is needed.
			const cachedTokens = row.cachedTokens || 0
			const nonCachedInput = Math.max(0, (row.promptTokens || 0) - cachedTokens)
			const inputCost = totalTokens > 0 ? nonCachedInput * (totalCost / totalTokens) : 0
			const cachedCost = totalTokens > 0 ? cachedTokens * (totalCost / totalTokens) : 0
			const outputCost = totalTokens > 0 ? (row.completionTokens || 0) * (totalCost / totalTokens) : 0
			return {
				...row,
				key,
				totalTokens,
				totalCost,
				inputCost,
				cachedCost,
				outputCost,
				pending: pendingMap[key] || 0,
			}
		})
		.sort((a, b) => {
			let valA = a[sortBy]
			let valB = b[sortBy]
			if (typeof valA === "string") valA = valA.toLowerCase()
			if (typeof valB === "string") valB = valB.toLowerCase()
			if (valA < valB) return sortOrder === "asc" ? -1 : 1
			if (valA > valB) return sortOrder === "asc" ? 1 : -1
			return 0
		})
}

function getGroupKey(item, keyField) {
	switch (keyField) {
		case "rawModel":
			return item.rawModel || "Unknown Model"
		case "accountName":
			return item.accountName || `Account ${item.connectionId?.slice(0, 8)}...` || "Unknown Account"
		case "keyName":
			return item.apiKeyMasked
				? `${item.keyName} (${item.apiKeyMasked})`
				: item.keyName || "Unknown Key"
		case "endpoint":
			return item.endpoint || "Unknown Endpoint"
		default:
			return item[keyField] || "Unknown"
	}
}

function groupDataByKey<T extends Record<string, unknown>>(
	data: T[],
	keyField: keyof T | string,
): UsageGroup[] {
	if (!Array.isArray(data)) return []
	const groups = {}
	data.forEach((item) => {
		const gk = getGroupKey(item, keyField)
		if (!groups[gk]) {
			groups[gk] = {
				groupKey: gk,
				summary: {
					requests: 0,
					promptTokens: 0,
					completionTokens: 0,
					cachedTokens: 0,
					totalTokens: 0,
					cost: 0,
					inputCost: 0,
					cachedCost: 0,
					outputCost: 0,
					lastUsed: null,
					pending: 0,
				},
				items: [],
			}
		}
		const s = groups[gk].summary
		s.requests += item.requests || 0
		s.promptTokens += item.promptTokens || 0
		s.completionTokens += item.completionTokens || 0
		s.cachedTokens += item.cachedTokens || 0
		s.totalTokens += item.totalTokens || 0
		s.cost += item.cost || 0
		s.inputCost += item.inputCost || 0
		s.cachedCost += item.cachedCost || 0
		s.outputCost += item.outputCost || 0
		s.pending += item.pending || 0
		if (item.resolvedModel && !s.resolvedModel) s.resolvedModel = item.resolvedModel
		if (item.provider && !s.provider) s.provider = item.provider
		if (item.rawModel && !s.rawModel) s.rawModel = item.rawModel
		if (
			item.lastUsed &&
			(!s.lastUsed ||
				(typeof s.lastUsed === "string" &&
					typeof item.lastUsed === "string" &&
					new Date(item.lastUsed) > new Date(s.lastUsed)))
		) {
			s.lastUsed = item.lastUsed
		}
		groups[gk].items.push(item)
	})
	return Object.values(groups)
}

const MODEL_COLUMNS = [
	{ field: "rawModel", label: "Model" },
	{ field: "provider", label: "Provider" },
	{ field: "requests", label: "Requests", align: "right" },
	{ field: "lastUsed", label: "Last Used", align: "right" },
]

const ACCOUNT_COLUMNS = [
	{ field: "rawModel", label: "Model" },
	{ field: "provider", label: "Provider" },
	{ field: "accountName", label: "Account" },
	{ field: "requests", label: "Requests", align: "right" },
	{ field: "lastUsed", label: "Last Used", align: "right" },
]

const API_KEY_COLUMNS = [
	{ field: "keyName", label: "API Key Name" },
	{ field: "rawModel", label: "Model" },
	{ field: "provider", label: "Provider" },
	{ field: "requests", label: "Requests", align: "right" },
	{ field: "lastUsed", label: "Last Used", align: "right" },
]

const ENDPOINT_COLUMNS = [
	{ field: "endpoint", label: "Endpoint" },
	{ field: "rawModel", label: "Model" },
	{ field: "provider", label: "Provider" },
	{ field: "requests", label: "Requests", align: "right" },
	{ field: "lastUsed", label: "Last Used", align: "right" },
]

const TABLE_OPTIONS = [
	{ value: "model", label: "Usage by Model" },
	{ value: "account", label: "Usage by Account" },
	{ value: "apiKey", label: "Usage by API Key" },
	{ value: "endpoint", label: "Usage by Endpoint" },
]

const PERIODS = [
	{ value: "today", label: "Today" },
	{ value: "24h", label: "24h" },
	{ value: "7d", label: "7D" },
	{ value: "30d", label: "30D" },
	{ value: "60d", label: "60D" },
	{ value: "all", label: "All" },
]

export default function UsageStats({
	period: periodProp,
	setPeriod: setPeriodProp,
	hidePeriodSelector = false,
}: UsageStatsProps = {}) {
	const router = useRouter()
	const searchParams = useSearchParams()

	// The usage table opens on the most recently used row: a busy install is
	// sorted by "what just moved", not alphabetically. Clicking a header still
	// overrides this via the URL params.
	const sortBy = searchParams.get("sortBy") || "lastUsed"
	const sortOrder = searchParams.get("sortOrder") || "desc"

	const [stats, setStats] = useState(null)
	// Overview sparklines + activity heatmap. Trending on its own fetch so a
	// failure here degrades to plain cards instead of blocking the page.
	const [sparks, setSparks] = useState(null)
	const [loading, setLoading] = useState(true)
	const [fetching, setFetching] = useState(false)
	// null until /api/auth/status answers, then true for an API-key session. Both
	// this and the stats fetch are in flight together, and the charts only render
	// once `loading` is false, so waiting for it costs no visible flash.
	const [isApiKeyUser, setIsApiKeyUser] = useState(null)
	// The signing-in key's own token allowance, for the same session.
	const [keyQuota, setKeyQuota] = useState(null)
	const [tableView, setTableView] = useState("model")
	const [viewMode, setViewMode] = useState("costs")
	const [providers, setProviders] = useState([])
	const [periodLocal, setPeriodLocal] = useState("today")
	const isInitialLoad = useRef(true)
	const hasLoadedStats = useRef(false)
	const period = periodProp ?? periodLocal
	const setPeriod = setPeriodProp ?? setPeriodLocal

	// Which kind of session is looking at this. A key-authenticated session gets the
	// provider map swapped for a note and its own quota shown; a failed lookup falls
	// back to the password view so an admin is never left without the page they expect.
	useEffect(() => {
		let cancelled = false
		fetch("/api/auth/status")
			.then((r) => (r.ok ? r.json() : null))
			.then((d) => {
				if (!cancelled) setIsApiKeyUser(d?.role === "apikey")
			})
			.catch(() => {
				if (!cancelled) setIsApiKeyUser(false)
			})
		return () => {
			cancelled = true
		}
	}, [])

	// Fetch the provider list for the topology once: active connections,
	// deduplicated by provider type, plus free noAuth providers only when they
	// have recorded traffic of their own.
	useEffect(() => {
		// Providers feed the topology and nothing else. An API-key session never
		// renders it, so the two requests are not worth making.
		if (isApiKeyUser !== false) return
		Promise.all([
			fetch("/api/providers").then((r) => (r.ok ? r.json() : null)),
			fetch("/api/provider-nodes").then((r) => (r.ok ? r.json() : null)),
			// period=all so the set of "providers in use" is lifetime-stable and
			// does not change with the period selector.
			fetch("/api/usage/stats?period=all").then((r) => (r.ok ? r.json() : null)),
		])
			.then(([d, nodesData, allStats]) => {
				const usedProviders = new Set(Object.keys(allStats?.byProvider || {}))
				// Build node name lookup for custom providers
				const nodeNameMap = {}
				const nodeLogoMap = {}
				for (const node of nodesData?.nodes || []) {
					nodeNameMap[node.id] = node.name
					nodeLogoMap[node.id] = node.logo
				}
				const seen = new Set()
				const unique = (d?.connections || [])
					.filter((c) => {
						if (c.isActive === false) return false
						if (!isLLMProvider(c.provider)) return false
						if (seen.has(c.provider)) return false
						seen.add(c.provider)
						return true
					})
					.map((c) => ({
						...c,
						nodeName: nodeNameMap[c.provider] || null,
						nodeLogo: nodeLogoMap[c.provider] || null,
					}))
				// Only show providers that are connected or have real recorded
				// traffic. Listing every free noAuth provider by default made unused
				// ones (Devin CLI, …) read as live nodes in the map.
				const noAuthProviders = Object.values(FREE_PROVIDERS)
					.filter((p) => p.noAuth && !seen.has(p.id) && isLLMProvider(p.id) && usedProviders.has(p.id))
					.map((p) => ({ provider: p.id, name: p.name }))
				setProviders([...unique, ...noAuthProviders])
			})
			.catch(() => {})
	}, [isApiKeyUser])

	// The key's own quota. /api/usage/api-keys narrows to the session's key, so
	// this returns at most that one row and nothing about any other key.
	useEffect(() => {
		if (isApiKeyUser !== true) return undefined
		let cancelled = false
		const load = () => {
			fetch("/api/usage/api-keys", { cache: "no-store" })
				.then((r) => (r.ok ? r.json() : null))
				.then((d) => {
					if (!cancelled) setKeyQuota(d?.keys?.[0] || null)
				})
				.catch(() => {
					if (!cancelled) setKeyQuota(null)
				})
		}
		load()
		// This page does not poll its own numbers either, and 30s is often enough
		// for someone watching a limit while they work.
		const timer = setInterval(load, 30000)
		return () => {
			cancelled = true
			clearInterval(timer)
		}
	}, [isApiKeyUser])

	// Fetch filtered stats via REST when period changes
	useEffect(() => {
		let cancelled = false
		// First load: show full spinner; subsequent: show subtle fetching indicator
		if (isInitialLoad.current) {
			isInitialLoad.current = false
			setLoading(true)
		} else {
			setFetching(true)
		}

		fetch(`/api/usage/stats?period=${period}`)
			.then((r) => (r.ok ? r.json() : null))
			.then((data) => {
				if (cancelled) return
				if (data) {
					hasLoadedStats.current = true
					setStats((prev) => ({ ...prev, ...data }))
				}
			})
			.catch(() => {})
			.finally(() => {
				if (cancelled) return
				setLoading(false)
				setFetching(false)
			})
		return () => {
			cancelled = true
		}
	}, [period])

	// Sparkline series + heatmap source. Separate fetch on purpose: when it
	// fails the overview still renders, just without the trend lines.
	useEffect(() => {
		let cancelled = false
		fetch(`/api/usage/sparks?period=${period}`)
			.then((r) => (r.ok ? r.json() : null))
			.then((data) => {
				if (!cancelled && data) setSparks(data)
			})
			.catch(() => {})
		return () => {
			cancelled = true
		}
	}, [period])

	const heat = useMemo(
		() => (sparks?.heatTimestamps?.length ? bucketTimestampsByDowHour(sparks.heatTimestamps) : null),
		[sparks],
	)

	// SSE connection - real-time updates synced to selected period
	const esRef = useRef(null)
	const [chartUpdateKey, setChartUpdateKey] = useState(0)

	useEffect(() => {
		if (esRef.current) esRef.current.close()

		const handle = createResilientEventSource(`/api/usage/stream?period=${period}`, {
			onMessage: (e) => {
				try {
					const data = JSON.parse(e.data)
					setStats((prev) => {
						if (!prev) return data
						if (data._type === "full") {
							return { ...data }
						}
						return {
							...prev,
							activeRequests: data.activeRequests,
							recentRequests: data.recentRequests,
							errorProvider: data.errorProvider,
							pending: data.pending,
						}
					})
					if (data._type === "full") {
						setChartUpdateKey((k) => k + 1)
					}
					if (hasLoadedStats.current) setLoading(false)
				} catch (err) {
					console.error("[SSE CLIENT] parse error:", err)
				}
			},
			onError: () => setLoading(false),
		})
		esRef.current = handle

		return () => handle.close()
	}, [period])

	const toggleSort = useCallback(
		(_tableType, field) => {
			const params = new URLSearchParams(searchParams.toString())
			if (params.get("sortBy") === field) {
				params.set("sortOrder", params.get("sortOrder") === "asc" ? "desc" : "asc")
			} else {
				params.set("sortBy", field)
				params.set("sortOrder", "asc")
			}
			router.replace(`?${params.toString()}`, { scroll: false })
		},
		[searchParams, router],
	)

	// Compute active table data
	const activeTableConfig = useMemo(() => {
		if (!stats) return null
		switch (tableView) {
			case "model": {
				const pendingMap = stats.pending?.byModel || {}
				return {
					columns: MODEL_COLUMNS,
					groupedData: groupDataByKey(
						sortData(stats.byModel, pendingMap, sortBy, sortOrder),
						"rawModel",
					),
					storageKey: "usage-stats:expanded-models",
					emptyMessage: "No usage recorded yet.",
					renderSummaryCells: (group) => (
						<>
							<td className="px-6 py-3 text-text-muted">-</td>
							<td className="px-6 py-3 text-right">{fmt(group.summary.requests)}</td>
							<td className="px-6 py-3 text-right text-text-muted whitespace-nowrap">
								{fmtTime(group.summary.lastUsed)}
							</td>
						</>
					),
					renderDetailCells: (item) => (
						<>
							<td
								className={`px-6 py-3 font-medium transition-colors ${item.pending > 0 ? "text-primary" : ""}`}
							>
								{item.rawModel}
								{item.resolvedModel && item.resolvedModel !== item.rawModel && (
									<div className="truncate text-xs text-text-muted" title={item.resolvedModel}>
										→ {item.resolvedModel}
									</div>
								)}
							</td>
							<td className="px-6 py-3">
								<Badge variant={item.pending > 0 ? "primary" : "default"} size="sm">
									{item.provider}
								</Badge>
							</td>
							<td className="px-6 py-3 text-right">{fmt(item.requests)}</td>
							<td className="px-6 py-3 text-right text-text-muted whitespace-nowrap">
								{fmtTime(item.lastUsed)}
							</td>
						</>
					),
				}
			}
			case "account": {
				const pendingMap: Record<string, number> = {}
				if (stats?.pending?.byAccount) {
					Object.entries<UsageCounters>(stats.byAccount || {}).forEach(([accountKey, data]) => {
						const connPending = stats.pending.byAccount[String(data.connectionId || "")]
						if (connPending) {
							const modelKey = data.provider ? `${data.rawModel} (${data.provider})` : data.rawModel
							pendingMap[accountKey] = connPending[modelKey] || 0
						}
					})
				}
				return {
					columns: ACCOUNT_COLUMNS,
					groupedData: groupDataByKey(
						sortData(stats.byAccount, pendingMap, sortBy, sortOrder),
						"accountName",
					),
					storageKey: "usage-stats:expanded-accounts",
					emptyMessage: "No account-specific usage recorded yet.",
					renderSummaryCells: (group) => (
						<>
							<td className="px-6 py-3 text-text-muted">-</td>
							<td className="px-6 py-3 text-text-muted">-</td>
							<td className="px-6 py-3 text-right">{fmt(group.summary.requests)}</td>
							<td className="px-6 py-3 text-right text-text-muted whitespace-nowrap">
								{fmtTime(group.summary.lastUsed)}
							</td>
						</>
					),
					renderDetailCells: (item) => (
						<>
							<td
								className={`px-6 py-3 font-medium transition-colors ${item.pending > 0 ? "text-primary" : ""}`}
							>
								{item.accountName || `Account ${item.connectionId?.slice(0, 8)}...`}
							</td>
							<td
								className={`px-6 py-3 font-medium transition-colors ${item.pending > 0 ? "text-primary" : ""}`}
							>
								{item.rawModel}
								{item.resolvedModel && item.resolvedModel !== item.rawModel && (
									<div className="truncate text-xs text-text-muted" title={item.resolvedModel}>
										→ {item.resolvedModel}
									</div>
								)}
							</td>
							<td className="px-6 py-3">
								<Badge variant={item.pending > 0 ? "primary" : "default"} size="sm">
									{item.provider}
								</Badge>
							</td>
							<td className="px-6 py-3 text-right">{fmt(item.requests)}</td>
							<td className="px-6 py-3 text-right text-text-muted whitespace-nowrap">
								{fmtTime(item.lastUsed)}
							</td>
						</>
					),
				}
			}
			case "apiKey": {
				return {
					columns: API_KEY_COLUMNS,
					groupedData: groupDataByKey(sortData(stats.byApiKey, {}, sortBy, sortOrder), "keyName"),
					storageKey: "usage-stats:expanded-apikeys",
					emptyMessage: "No API key usage recorded yet.",
					renderSummaryCells: (group) => (
						<>
							<td className="px-6 py-3 text-text-muted">-</td>
							<td className="px-6 py-3 text-text-muted">-</td>
							<td className="px-6 py-3 text-right">{fmt(group.summary.requests)}</td>
							<td className="px-6 py-3 text-right text-text-muted whitespace-nowrap">
								{fmtTime(group.summary.lastUsed)}
							</td>
						</>
					),
					renderDetailCells: (item) => (
						<>
							<td className="px-6 py-3 font-medium font-mono text-xs">
								{item.apiKeyMasked || item.keyName}
							</td>
							<td className="px-6 py-3">
								{item.rawModel}
								{item.resolvedModel && item.resolvedModel !== item.rawModel && (
									<div className="truncate text-xs text-text-muted" title={item.resolvedModel}>
										→ {item.resolvedModel}
									</div>
								)}
							</td>
							<td className="px-6 py-3">
								<Badge variant="default" size="sm">
									{item.provider}
								</Badge>
							</td>
							<td className="px-6 py-3 text-right">{fmt(item.requests)}</td>
							<td className="px-6 py-3 text-right text-text-muted whitespace-nowrap">
								{fmtTime(item.lastUsed)}
							</td>
						</>
					),
				}
			}
			default: {
				return {
					columns: ENDPOINT_COLUMNS,
					groupedData: groupDataByKey(sortData(stats.byEndpoint, {}, sortBy, sortOrder), "endpoint"),
					storageKey: "usage-stats:expanded-endpoints",
					emptyMessage: "No endpoint usage recorded yet.",
					renderSummaryCells: (group) => (
						<>
							<td className="px-6 py-3 text-text-muted">-</td>
							<td className="px-6 py-3 text-text-muted">-</td>
							<td className="px-6 py-3 text-right">{fmt(group.summary.requests)}</td>
							<td className="px-6 py-3 text-right text-text-muted whitespace-nowrap">
								{fmtTime(group.summary.lastUsed)}
							</td>
						</>
					),
					renderDetailCells: (item) => (
						<>
							<td className="px-6 py-3 font-medium font-mono text-sm">{item.endpoint}</td>
							<td className="px-6 py-3">
								{item.rawModel}
								{item.resolvedModel && item.resolvedModel !== item.rawModel && (
									<div className="truncate text-xs text-text-muted" title={item.resolvedModel}>
										→ {item.resolvedModel}
									</div>
								)}
							</td>
							<td className="px-6 py-3">
								<Badge variant="default" size="sm">
									{item.provider}
								</Badge>
							</td>
							<td className="px-6 py-3 text-right">{fmt(item.requests)}</td>
							<td className="px-6 py-3 text-right text-text-muted whitespace-nowrap">
								{fmtTime(item.lastUsed)}
							</td>
						</>
					),
				}
			}
		}
	}, [stats, tableView, sortBy, sortOrder])

	if (!stats && !loading)
		return <div className="text-text-muted">Failed to load usage statistics.</div>

	const spinner = (
		<div className="flex items-center justify-center py-12 text-text-muted">
			<Icon name="progress_activity" size={32} className="animate-spin" />
		</div>
	)

	return (
		<div className="flex min-w-0 flex-col gap-6">
			{/* Period selector (hidden when controlled by parent) */}
			{!hidePeriodSelector && (
				<div className="flex w-full items-center gap-2 sm:w-auto sm:self-end">
					<div className="grid flex-1 grid-cols-6 items-center gap-1 rounded-lg border border-border bg-bg-subtle p-1 sm:flex sm:flex-none">
						{PERIODS.map((p) => (
							<button
								type="button"
								key={p.value}
								onClick={() => setPeriod(p.value)}
								disabled={fetching}
								className={`rounded-md px-3 py-1 text-sm font-medium transition-colors ${period === p.value ? "bg-primary text-white shadow-sm" : "text-text-muted hover:bg-bg-hover hover:text-text"}`}
							>
								{p.label}
							</button>
						))}
					</div>
					{fetching && (
						<Icon name="progress_activity" size={16} className="text-text-muted animate-spin" />
					)}
				</div>
			)}

			{/* The signing-in key's own allowance, for an API-key session. */}
			{!loading && isApiKeyUser && keyQuota && <KeyQuotaCard quota={keyQuota} />}

			{/* Models this key may call. Key sessions only: admins keep the page
          exactly as it was, with no card rendered for them. */}
			{!loading && isApiKeyUser && <AvailableModelsCard visible={isApiKeyUser === true} />}

			{/* Overview cards */}
			{loading ? spinner : <OverviewCards stats={stats} trends={sparks} />}

			{/* Provider map, then the live request stream. The map shows every
          provider wired into 9Router, which is infrastructure rather than one
          key's usage, so an API-key session gets a quiet note in its place. The
          stream sits on its own full-width row: it is one box per lane (LLM,
          embedding, System One, …), and squeezing that grid into half a row is
          what forced the old single-table layout. */}
			{loading || isApiKeyUser === null ? (
				spinner
			) : (
				<>
					{isApiKeyUser ? (
						<TopologyUnavailableNote />
					) : (
						<ProviderTopology
							providers={providers}
							activeRequests={stats.activeRequests || []}
							lastProvider={stats.recentRequests?.[0]?.provider || ""}
							errorProvider={stats.errorProvider || ""}
						/>
					)}
					<LiveRequestStream requests={stats.recentRequests || []} />
				</>
			)}

			{/* Charts. Both chart endpoints are scoped to the session's allowed models,
          so a key-authenticated session sees its own numbers, not the global view. */}
			{loading ? (
				spinner
			) : (
				<>
					<UsageChart period={period} updateKey={chartUpdateKey} />

					{heat && heat.total > 0 && (
						<Card className="flex min-w-0 flex-col gap-3" padding="sm">
							<span className="text-xs font-semibold text-text-muted uppercase tracking-wide">
								Activity heatmap
							</span>
							<ActivityHeatmap grid={heat.grid} max={heat.max} />
							<span className="text-[11px] text-text-muted">
								Requests by weekday and hour in your local time · last {sparks.heatTimestamps.length}{" "}
								session requests
							</span>
						</Card>
					)}

					{/* By Provider + Top Models. Both charts group the shared catalog by
              provider and by model. A key session is one customer's slice of
              that catalog, so the two read as if the key had traffic everywhere
              and had used nothing at all - which is exactly what an empty
              "No provider usage yet" looked like. The usage chart and heatmap
              above stay: those are this key's own requests over time. */}
					{!isApiKeyUser && (stats.byProvider || stats.byModel) && (
						<div className="grid min-w-0 grid-cols-1 gap-2 lg:grid-cols-2">
							<ProviderBarChart byProvider={stats.byProvider} />
							<TopModelsChart byModel={stats.byModel} />
						</div>
					)}
				</>
			)}

			{/* Breakdown table (by model / account / key / endpoint). All four views
          group the shared catalog, so for a key session they read the same way
          the charts did: an empty "No usage recorded yet" where the key
          expected its own numbers. Hidden for key sessions; their history is
          already above in the usage chart, heatmap and recent requests. */}
			{!isApiKeyUser && (
				<div className="flex flex-col gap-3">
					<div className="flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between">
						<select
							value={tableView}
							onChange={(e) => setTableView(e.target.value)}
							className="w-full rounded-lg border border-border bg-surface px-3 py-1.5 text-sm font-medium text-text-main focus:outline-none focus:ring-2 focus:ring-primary/50 sm:w-auto"
							style={{ colorScheme: "auto" }}
						>
							{TABLE_OPTIONS.map((opt) => (
								<option key={opt.value} value={opt.value}>
									{opt.label}
								</option>
							))}
						</select>
						<div className="grid grid-cols-2 items-center gap-1 rounded-lg border border-border bg-bg-subtle p-1 sm:flex">
							<button
								type="button"
								onClick={() => setViewMode("costs")}
								className={`px-3 py-1 rounded-md text-sm font-medium transition-colors ${viewMode === "costs" ? "bg-primary text-white shadow-sm" : "text-text-muted hover:text-text hover:bg-bg-hover"}`}
							>
								Costs
							</button>
							<button
								type="button"
								onClick={() => setViewMode("tokens")}
								className={`px-3 py-1 rounded-md text-sm font-medium transition-colors ${viewMode === "tokens" ? "bg-primary text-white shadow-sm" : "text-text-muted hover:text-text hover:bg-bg-hover"}`}
							>
								Tokens
							</button>
						</div>
					</div>
					{loading
						? spinner
						: activeTableConfig && (
								<UsageTable
									title=""
									columns={activeTableConfig.columns}
									groupedData={activeTableConfig.groupedData}
									tableType={tableView}
									sortBy={sortBy}
									sortOrder={sortOrder}
									onToggleSort={toggleSort}
									viewMode={viewMode}
									storageKey={activeTableConfig.storageKey}
									renderSummaryCells={activeTableConfig.renderSummaryCells}
									renderDetailCells={activeTableConfig.renderDetailCells}
									emptyMessage={activeTableConfig.emptyMessage}
								/>
							)}
				</div>
			)}
		</div>
	)
}
