import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import {
	Badge,
	Button,
	Card,
	CardSkeleton,
	ConfirmModal,
	Input,
	Modal,
	PageShell,
	Pagination,
	Toggle,
} from "@/shared/components"
import {
	cancelDashboardJob,
	clearStoredDashboardJob,
	fetchDashboardJob,
	pollDashboardJob,
	readStoredDashboardJob,
	startDashboardJob,
} from "@/shared/utils/dashboardJobsClient"
import {
	cancelProxyImportJob,
	pollProxyImportJob,
	readStoredJob,
	startProxyImportJob,
	writeStoredJob,
} from "@/shared/utils/proxyImportClient"
import { updateProxyPoolSelection } from "@/shared/utils/proxyPoolSelection"
import { useNotificationStore } from "@/store/notificationStore"
import { useTaskStore } from "@/store/taskStore"
import Icon from "@/shared/components/Icon"
import {
	formatDateTime,
	getStatusVariant,
	normalizeFormData,
	parseProxyImport,
} from "./proxyPoolParsing.ts"

// One task id for the batch import, shared by the loop, the seed of `importing`
// after a navigation, and the banner in the layout dock.
const PROXY_IMPORT_TASK = "proxy-pools-import"

// The Vercel form's blank state, in one place because it is reset from two.
// `wreq` is the default: a Vercel relay exists to look like the client it stands
// in for, and that is the only hop that carries a chosen TLS fingerprint. The
// lighter `https` hop stays available for an operator who only needs new IPs.
const VERCEL_FORM_DEFAULTS = { vercelToken: "", projectName: "vercel-relay", transport: "wreq" }

const isRelayPool = (pool) =>
	pool?.type === "vercel" || pool?.type === "cloudflare" || pool?.type === "netlify"

const isComboPool = (pool) => pool?.type === "combo"

const COMBO_STRATEGIES = [
	{ value: "fallback", label: "Fallback (ordered priority — switch on limit/error)" },
	{ value: "round-robin", label: "Round-robin (rotate in order)" },
	{ value: "lowest-latency", label: "Lowest latency (fastest ping / nearest)" },
	{ value: "random", label: "Random" },
]

const COMBO_FORM_DEFAULTS = {
	name: "",
	comboStrategy: "fallback",
	poolIds: [] as string[],
	isActive: true,
}

// One task id per operation kind, so the banner, the bell, and a reloaded page
// all talk about the same run.
const dashboardTaskId = (kind) => `dashboard-job-${kind}`

/**
 * Adopt a server-side job: put its banner up, follow its progress, and hand
 * the finished record to `onFinal`. The job itself belongs to the server, so
 * an operator who closes the browser here still gets the work; the reattach
 * path below simply runs this again after a reload.
 */
const formatElapsed = (startedAt?: unknown, nowMs = Date.now()) => {
	const start = typeof startedAt === "number" ? startedAt : nowMs
	const totalSec = Math.max(0, Math.floor((nowMs - start) / 1000))
	const mins = Math.floor(totalSec / 60)
	const secs = totalSec % 60
	return `${mins}:${String(secs).padStart(2, "0")}`
}

const followDashboardJob = async (
	kind,
	jobId,
	{ title, pollMs = 1000, onFinal, onProgress = null }: { title: string; pollMs?: number; onFinal?: (job: any) => void | Promise<void>; onProgress?: ((job: any) => void) | null },
) => {
	const taskId = dashboardTaskId(kind)
	useTaskStore.getState().start({
		id: taskId,
		title,
		message: "Starting...",
		progress: 10,
		startedAt: Date.now(),
		href: "/dashboard/proxy-pools",
		onCancel: () => cancelDashboardJob(jobId),
	})
	try {
		const final = await pollDashboardJob(
			jobId,
			(job) => {
				onProgress?.(job)
				useTaskStore.getState().update(taskId, {
					message: job.message || "",
					progress: typeof job.progress === "number" ? job.progress : 0,
				})
			},
			{ pollMs },
		)
		if (final) onFinal?.(final)
	} finally {
		useTaskStore.getState().finish(taskId)
	}
}

export default function ProxyPoolsPage() {
	const [proxyPools, setProxyPools] = useState([])
	const [loading, setLoading] = useState(true)
	const [showFormModal, setShowFormModal] = useState(false)
	const [showComboModal, setShowComboModal] = useState(false)
	const [editingCombo, setEditingCombo] = useState(null)
	const [comboForm, setComboForm] = useState(COMBO_FORM_DEFAULTS)
	const [comboPoolSearch, setComboPoolSearch] = useState("")
	const [showBatchImportModal, setShowBatchImportModal] = useState(false)
	const [showVercelModal, setShowVercelModal] = useState(false)
	const [showCloudflareModal, setShowCloudflareModal] = useState(false)
	const [showNetlifyModal, setShowNetlifyModal] = useState(false)
	const [showRelayMenu, setShowRelayMenu] = useState(false)
	const [editingProxyPool, setEditingProxyPool] = useState(null)
	const [formData, setFormData] = useState(normalizeFormData())
	const [batchImportText, setBatchImportText] = useState("")
	const [vercelForm, setVercelForm] = useState(VERCEL_FORM_DEFAULTS)
	const [cloudflareForm, setCloudflareForm] = useState({
		accountId: "",
		apiToken: "",
		projectName: "cloudflare-relay",
	})
	const [netlifyForm, setNetlifyForm] = useState({ netlifyToken: "", projectName: "netlify-relay" })
	const [saving, setSaving] = useState(false)
	const [importing, setImporting] = useState(() =>
		// A finished run lingers in the store marked `done` (see taskStore.finish),
		// so presence alone no longer means the import is in flight.
		useTaskStore.getState().tasks.some((t) => t.id === PROXY_IMPORT_TASK && t.state !== "done"),
	)
	const importAbortRef = useRef(null)
	const [deploying, setDeploying] = useState(false)
	const [deployLabel, setDeployLabel] = useState<string | null>(null)
	const [deployKind, setDeployKind] = useState<
		"deploy-relay" | "redeploy-relay" | "redeploy-outdated" | null
	>(null)
	const [redeployingId, setRedeployingId] = useState<string | null>(null)
	const [togglingId, setTogglingId] = useState<string | null>(null)
	const [testingId, setTestingId] = useState(null)
	const [rotatingId, setRotatingId] = useState(null)
	const [selectedIds, setSelectedIds] = useState([])
	const selectionAnchorRef = useRef<string | null>(null)
	// The row markup is heavy, so a large import used to render every pool at
	// once and lock the page up. A page window plus a filter bounds the DOM.
	const [search, setSearch] = useState("")
	const [page, setPage] = useState(1)
	const [pageSize, setPageSize] = useState(20)
	const [statusFilter, setStatusFilter] = useState("all")
	const [healthChecking, setHealthChecking] = useState(false)
	const [healthProgress, setHealthProgress] = useState({ current: 0, total: 0 })
	const [bulkBusy, setBulkBusy] = useState(false)
	const [bulkAction, setBulkAction] = useState<"activate" | "deactivate" | "delete" | null>(null)
	const [confirmState, setConfirmState] = useState(null)
	const allTasks = useTaskStore((state) => state.tasks)
	const activeTasks = useMemo(
		() =>
			allTasks.filter(
				(t) =>
					t.state !== "done" &&
					(t.id === PROXY_IMPORT_TASK || t.id.startsWith("dashboard-job-")),
			),
		[allTasks],
	)
	const [nowMs, setNowMs] = useState(() => Date.now())
	const hasLiveActivity = activeTasks.length > 0 || deploying || healthChecking || importing
	useEffect(() => {
		if (!hasLiveActivity) return
		const timer = setInterval(() => setNowMs(Date.now()), 1000)
		return () => clearInterval(timer)
	}, [hasLiveActivity])
	const relayMenuRef = useRef(null)
	const notify = useNotificationStore()
	// The actions are stable store functions but the store object itself is not,
	// so mount-only effects read them through this memo instead of depending on
	// `notify` (which would restart them on every notification).
	const notifyActions = useMemo(
		() => ({
			success: notify.success,
			info: notify.info,
			error: notify.error,
			warning: notify.warning,
		}),
		[notify.success, notify.info, notify.error, notify.warning],
	)

	useEffect(() => {
		const handleClickOutside = (e) => {
			if (relayMenuRef.current && !relayMenuRef.current.contains(e.target)) {
				setShowRelayMenu(false)
			}
		}
		if (showRelayMenu) {
			document.addEventListener("mousedown", handleClickOutside)
		}
		return () => document.removeEventListener("mousedown", handleClickOutside)
	}, [showRelayMenu])

	const fetchProxyPools = useCallback(async () => {
		try {
			const res = await fetch("/api/proxy-pools?includeUsage=true", { cache: "no-store" })
			const data = await res.json()
			if (res.ok) {
				setProxyPools(data.proxyPools || [])
			}
		} catch (error) {
			console.log("Error fetching proxy pools:", error)
		} finally {
			setLoading(false)
		}
	}, [])

	useEffect(() => {
		// `fetchProxyPools` only publishes into state from its awaited response.
		const tick = () => {
			void fetchProxyPools()
		}
		tick()
	}, [fetchProxyPools])

	const resetForm = () => {
		setEditingProxyPool(null)
		setFormData(normalizeFormData())
	}

	const openCreateModal = () => {
		resetForm()
		setShowFormModal(true)
	}

	const openEditModal = (proxyPool, options: { redeployOnSave?: boolean } = {}) => {
		setEditingProxyPool(proxyPool)
		setFormData({
			...normalizeFormData(proxyPool),
			redeployOnSave: options.redeployOnSave === true,
		})
		setShowFormModal(true)
	}

	const closeFormModal = () => {
		setShowFormModal(false)
		resetForm()
	}

	const openCreateComboModal = () => {
		setEditingCombo(null)
		setComboForm(COMBO_FORM_DEFAULTS)
		setComboPoolSearch("")
		setShowComboModal(true)
	}

	const openEditComboModal = (combo) => {
		setEditingCombo(combo)
		setComboForm({
			name: combo.name || "",
			comboStrategy: combo.comboStrategy || "fallback",
			poolIds: Array.isArray(combo.poolIds) ? [...combo.poolIds] : [],
			isActive: combo.isActive !== false,
		})
		setComboPoolSearch("")
		setShowComboModal(true)
	}

	const closeComboModal = () => {
		setShowComboModal(false)
		setEditingCombo(null)
		setComboForm(COMBO_FORM_DEFAULTS)
		setComboPoolSearch("")
	}

	const moveComboMember = (index: number, delta: number) => {
		setComboForm((prev) => {
			const next = [...prev.poolIds]
			const target = index + delta
			if (target < 0 || target >= next.length) return prev
			;[next[index], next[target]] = [next[target], next[index]]
			return { ...prev, poolIds: next }
		})
	}

	const addComboMember = (poolId: string) => {
		setComboForm((prev) =>
			prev.poolIds.includes(poolId) ? prev : { ...prev, poolIds: [...prev.poolIds, poolId] },
		)
	}

	const removeComboMember = (poolId: string) => {
		setComboForm((prev) => ({
			...prev,
			poolIds: prev.poolIds.filter((id) => id !== poolId),
		}))
	}

	const handleSaveCombo = async () => {
		const name = comboForm.name.trim()
		if (!name || comboForm.poolIds.length === 0) return
		setSaving(true)
		try {
			const isEdit = !!editingCombo
			const res = await fetch(
				isEdit ? `/api/proxy-pools/${editingCombo.id}` : "/api/proxy-pools",
				{
					method: isEdit ? "PUT" : "POST",
					headers: { "Content-Type": "application/json" },
					body: JSON.stringify({
						type: "combo",
						name,
						comboStrategy: comboForm.comboStrategy,
						poolIds: comboForm.poolIds,
						isActive: comboForm.isActive === true,
					}),
				},
			)
			const data = await res.json().catch(() => ({}))
			if (res.ok) {
				await fetchProxyPools()
				closeComboModal()
				notify.success(isEdit ? "Proxy combo updated" : "Proxy combo created")
			} else {
				notify.error(data.error || "Failed to save proxy combo")
			}
		} catch (error) {
			console.log("Error saving proxy combo:", error)
			notify.error("Failed to save proxy combo")
		} finally {
			setSaving(false)
		}
	}

	const runRelayRedeploy = async (pool) => {
		if (!pool.canRedeploy) {
			notify.info("Enter and save your relay API token to enable redeploy.")
			openEditModal(pool, { redeployOnSave: true })
			return
		}
		setDeployLabel(`Redeploying ${pool.name}`)
		setDeployKind("redeploy-relay")
		setRedeployingId(pool.id)
		setDeploying(true)
		try {
			const { jobId, pollMs } = await startDashboardJob(
				"redeploy-relay",
				{ poolId: pool.id },
				`Redeploying ${pool.name}`,
			)
			await followDashboardJob("redeploy-relay", jobId, {
				title: `Redeploying ${pool.name}`,
				pollMs,
				onFinal: async (job) => {
					await fetchProxyPools()
					if (job.status === "done") {
						notify.success(job.message || "Relay redeployed")
					} else if (job.status === "cancelled") {
						notify.info(job.message || "Redeploy cancelled")
					} else {
						notify.error(job.error || job.message || "Redeploy failed")
					}
				},
			})
		} catch (error) {
			notify.error(error?.message || "Redeploy failed")
		} finally {
			clearStoredDashboardJob("redeploy-relay")
			setDeploying(false)
			setDeployKind(null)
			setRedeployingId(null)
			setDeployLabel(null)
		}
	}

	const runRedeployOutdated = async () => {
		setDeployLabel("Redeploying outdated relays")
		setDeployKind("redeploy-outdated")
		setDeploying(true)
		try {
			const { jobId, pollMs } = await startDashboardJob(
				"redeploy-outdated",
				{},
				"Redeploying outdated relays",
			)
			await followDashboardJob("redeploy-outdated", jobId, {
				title: "Redeploying outdated relays",
				pollMs,
				onFinal: async (job) => {
					await fetchProxyPools()
					if (job.status === "done") {
						notify.success(job.message || "Outdated relays redeployed")
					} else if (job.status === "cancelled") {
						notify.info(job.message || "Redeploy cancelled")
					} else {
						notify.error(job.error || job.message || "Redeploy failed")
					}
				},
			})
		} catch (error) {
			notify.error(error?.message || "Redeploy failed")
		} finally {
			clearStoredDashboardJob("redeploy-outdated")
			setDeploying(false)
			setDeployKind(null)
			setDeployLabel(null)
		}
	}

	const handleSave = async () => {
		const isEdit = !!editingProxyPool
		const editingRelay = isEdit && isRelayPool(editingProxyPool)
		const payload: Record<string, unknown> = {
			name: formData.name.trim(),
			proxyUrl: formData.proxyUrl.trim(),
			noProxy: formData.noProxy.trim(),
			vpnRotateUrl: formData.vpnRotateUrl.trim() || null,
			isActive: formData.isActive === true,
			strictProxy: formData.strictProxy === true,
		}
		if (editingRelay) {
			payload.redeploy = false
			if (formData.clearDeployToken) {
				payload.clearDeployToken = true
			} else if (formData.deployToken.trim()) {
				payload.deployToken = formData.deployToken.trim()
			}
			if (formData.relayProjectName.trim()) {
				payload.relayProjectName = formData.relayProjectName.trim()
			}
			if (editingProxyPool.type === "cloudflare" && formData.relayAccountId.trim()) {
				payload.relayAccountId = formData.relayAccountId.trim()
			}
			if (editingProxyPool.type === "vercel") {
				payload.relayTransport = formData.relayTransport
			}
		}

		if (!payload.name || !payload.proxyUrl) return

		const shouldTriggerRedeploy =
			editingRelay &&
			!formData.clearDeployToken &&
			formData.redeployOnSave &&
			(editingProxyPool.hasDeployToken || formData.deployToken.trim().length > 0)
		const savedPoolRef = editingProxyPool

		setSaving(true)
		try {
			const res = await fetch(
				isEdit ? `/api/proxy-pools/${editingProxyPool.id}` : "/api/proxy-pools",
				{
					method: isEdit ? "PUT" : "POST",
					headers: { "Content-Type": "application/json" },
					body: JSON.stringify(payload),
				},
			)

			if (res.ok) {
				const data = await res.json().catch(() => ({}))
				await fetchProxyPools()
				closeFormModal()
				notify.success(editingProxyPool ? "Proxy pool updated" : "Proxy pool created")
				if (shouldTriggerRedeploy && savedPoolRef) {
					const targetPool = data?.id ? data : { ...savedPoolRef, canRedeploy: true }
					void runRelayRedeploy(targetPool)
				}
			} else {
				const data = await res.json()
				notify.error(data.error || "Failed to save proxy pool")
			}
		} catch (error) {
			console.log("Error saving proxy pool:", error)
		} finally {
			setSaving(false)
		}
	}

	const handleDelete = async (proxyPool) => {
		setConfirmState({
			title: "Delete Proxy Pool",
			message: `Delete proxy pool "${proxyPool.name}"?`,
			onConfirm: async () => {
				setConfirmState(null)
				try {
					const res = await fetch(`/api/proxy-pools/${proxyPool.id}`, { method: "DELETE" })
					if (res.ok) {
						setProxyPools((prev) => prev.filter((item) => item.id !== proxyPool.id))
						notify.success("Proxy pool deleted")
						return
					}

					const data = await res.json()
					if (res.status === 409) {
						notify.warning(
							`Cannot delete: ${data.boundConnectionCount || 0} connection(s) are still using this pool.`,
						)
					} else {
						notify.error(data.error || "Failed to delete proxy pool")
					}
				} catch (error) {
					console.log("Error deleting proxy pool:", error)
					notify.error("Failed to delete proxy pool")
				}
			},
		})
	}

	const handleTest = async (proxyPoolId) => {
		setTestingId(proxyPoolId)
		try {
			const res = await fetch(`/api/proxy-pools/${proxyPoolId}/test`, { method: "POST" })
			const data = await res.json()

			if (!res.ok) {
				notify.error(data.error || "Failed to test proxy")
				return
			}

			await fetchProxyPools()
			if (data.combo === true) {
				if (data.ok) {
					notify.success(`Combo test passed (${data.passed}/${data.total} pools alive)`)
				} else {
					notify.error(data.error || `Combo test failed (0/${data.total || 0} pools alive)`)
				}
				return
			}
			const egressNote = data.egressIp
				? data.egressChanged === false
					? ` · egress ${data.egressIp} (unchanged)`
					: ` · egress ${data.egressIp}`
				: ""
			if (data.ok) {
				notify.success(`Proxy test passed${egressNote}`)
			} else {
				notify.error(data.error || "Proxy test failed")
			}
		} catch (error) {
			console.log("Error testing proxy pool:", error)
			notify.error("Failed to test proxy")
		} finally {
			setTestingId(null)
		}
	}

	const handleRotate = async (pool) => {
		setRotatingId(pool.id)
		try {
			const res = await fetch(`/api/proxy-pools/${pool.id}/rotate`, {
				method: "POST",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({ reason: "manual" }),
			})
			const data = await res.json()
			if (res.ok && data.ok) {
				const detail = data.newIp
					? ` (${data.newIp}${data.profile ? ` · ${data.profile}` : ""})`
					: data.fromCooldown
						? " (cooldown)"
						: ""
				notify.success(`VPN exit rotated${detail}`)
				await fetchProxyPools()
			} else {
				notify.error(data.error || "Failed to rotate VPN exit")
			}
		} catch (error) {
			console.log("Error rotating VPN exit:", error)
			notify.error("Failed to rotate VPN exit")
		} finally {
			setRotatingId(null)
		}
	}

	const handleToggleActive = async (pool) => {
		const next = !pool.isActive
		setTogglingId(pool.id)
		setProxyPools((prev) => prev.map((p) => (p.id === pool.id ? { ...p, isActive: next } : p)))
		try {
			const res = await fetch(`/api/proxy-pools/${pool.id}`, {
				method: "PUT",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({ isActive: next }),
			})
			if (!res.ok) {
				setProxyPools((prev) =>
					prev.map((p) => (p.id === pool.id ? { ...p, isActive: pool.isActive } : p)),
				)
				notify.error("Failed to update active state")
			}
		} catch (error) {
			console.log("Error toggling active:", error)
			setProxyPools((prev) =>
				prev.map((p) => (p.id === pool.id ? { ...p, isActive: pool.isActive } : p)),
			)
		} finally {
			setTogglingId(null)
		}
	}

	// Shift+click extends the selection across the filtered list, so a range can
	// span pages. The anchor is the last row clicked without Shift.
	const toggleSelect = (id: string, checked: boolean, shiftKey = false) => {
		setSelectedIds((prev) =>
			updateProxyPoolSelection(filteredPools, prev, {
				id,
				anchorId: selectionAnchorRef.current,
				checked,
				shiftKey,
			}),
		)
		selectionAnchorRef.current = id
	}
	const filteredPools = useMemo(() => {
		const q = search.trim().toLowerCase()
		return proxyPools.filter((pool) => {
			if (statusFilter === "active" && pool.isActive !== true) return false
			if (statusFilter === "inactive" && pool.isActive === true) return false
			if (statusFilter === "combos" && !isComboPool(pool)) return false
			if (statusFilter === "unbound" && (pool.boundConnectionCount || 0) > 0) return false
			if (!q) return true
			return (
				String(pool.name || "")
					.toLowerCase()
					.includes(q) ||
				String(pool.proxyUrl || "")
					.toLowerCase()
					.includes(q)
			)
		})
	}, [proxyPools, search, statusFilter])

	const poolById = useMemo(
		() => new Map(proxyPools.map((pool) => [String(pool.id), pool])),
		[proxyPools],
	)

	const nonComboPools = useMemo(() => proxyPools.filter((p) => !isComboPool(p)), [proxyPools])

	const comboCount = useMemo(() => proxyPools.filter(isComboPool).length, [proxyPools])

	const totalPages = Math.max(1, Math.ceil(filteredPools.length / pageSize))
	// Clamping in render (not in an effect) keeps one source of truth and
	// avoids a paint where the list is briefly the wrong page.
	const safePage = Math.min(page, totalPages)
	const visiblePools = useMemo(
		() => filteredPools.slice((safePage - 1) * pageSize, safePage * pageSize),
		[filteredPools, safePage, pageSize],
	)

	// Selection is kept as "what the operator picked"; rows that disappear (a
	// deleted pool, a refresh that drops one) are filtered out during render.
	// The stale ids stay in the set so an undo/refresh that brings the pool back
	// restores the tick, which the old effect+setState cleanup lost.
	const livePoolIds = useMemo(() => new Set(proxyPools.map((p) => p.id)), [proxyPools])
	const selectedPoolIds = useMemo(
		() => selectedIds.filter((id) => livePoolIds.has(id)),
		[selectedIds, livePoolIds],
	)

	// Narrowing the filter invalidates the current page number. Rather than
	// resetting it from an effect (which would render once on the stale page),
	// a new filter is folded into the page state on the first interaction after
	// it changed - the clamped `safePage` shown meanwhile is already correct.
	const [_pageQuery, setPageQuery] = useState({ search, statusFilter, pageSize })
	const changePage = (nextPage: number) => {
		setPageQuery({ search, statusFilter, pageSize })
		setPage(nextPage)
	}
	const changePageSize = (nextPageSize: number) => {
		setPageQuery({ search, statusFilter, pageSize: nextPageSize })
		setPageSize(nextPageSize)
		setPage(1)
	}

	// Select-all spans the whole filtered list, not just the visible page window.
	// The old code selected the 20 visible rows only, so with hundreds of pools
	// "Select all" silently left the rest behind.
	const allSelected =
		filteredPools.length > 0 && filteredPools.every((p) => selectedPoolIds.includes(p.id))
	// Bulk actions still act on the whole selection across pages; the checkbox
	// only ever refers to the visible window.
	const _someVisibleSelected = visiblePools.some((p) => selectedPoolIds.includes(p.id))

	const toggleSelectAll = () => {
		setSelectedIds(allSelected ? [] : filteredPools.map((p) => p.id))
		selectionAnchorRef.current = null
	}
	const clearSelection = () => {
		setSelectedIds([])
		selectionAnchorRef.current = null
	}

	const bulkSetActive = async (isActive) => {
		const targets = selectedPoolIds.length > 0 ? selectedPoolIds : proxyPools.map((p) => p.id)
		if (targets.length === 0) return
		setBulkBusy(true)
		try {
			let ok = 0
			let failed = 0
			for (const id of targets) {
				try {
					const res = await fetch(`/api/proxy-pools/${id}`, {
						method: "PUT",
						headers: { "Content-Type": "application/json" },
						body: JSON.stringify({ isActive }),
					})
					if (res.ok) ok += 1
					else failed += 1
				} catch {
					failed += 1
				}
			}
			await fetchProxyPools()
			notify.success(
				`${isActive ? "Activated" : "Deactivated"} ${ok}${failed ? `, failed ${failed}` : ""}`,
			)
		} finally {
			setBulkBusy(false)
		}
	}

	// Shared by "Delete selected" and "Delete all": one request to
	// /api/proxy-pools/bulk, which deletes in a single transaction. The old loop
	// asked the server once per id, so clearing hundreds of pools meant hundreds
	// of round trips and a half-finished delete if the tab closed midway.
	const runBulkDelete = async ({ ids = null, all = false, boundLabel }) => {
		// Close the confirm dialog before the request: bulkDelete used to do this
		// inline, and ConfirmModal stays mounted until confirmState is cleared.
		setConfirmState(null)
		setBulkBusy(true)
		try {
			const res = await fetch("/api/proxy-pools/bulk", {
				method: "DELETE",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify(all ? { all: true } : { ids }),
			})

			if (res.status === 409) {
				const data = await res.json().catch(() => ({}))
				notify.error(
					`${data.boundConnectionCount ?? "Some"} connection(s) still use a selected proxy pool. Unbind them first.`,
				)
				return
			}
			if (!res.ok) {
				notify.error("Failed to delete proxy pools")
				return
			}

			const data = await res.json().catch(() => ({}))
			const deletedCount = data.deletedCount ?? data.deleted?.length ?? 0
			await fetchProxyPools()
			clearSelection()

			if (deletedCount === 0) {
				notify.error("Nothing deleted: every selected pool is still bound to a connection")
				return
			}
			notify.success(`Deleted ${deletedCount}${boundLabel}`)
		} catch (error) {
			console.error("Error deleting proxy pools:", error)
			notify.error("Failed to delete proxy pools")
		} finally {
			setBulkBusy(false)
		}
	}

	const bulkDelete = () => {
		if (selectedPoolIds.length === 0) return
		setConfirmState({
			title: "Delete Proxy Pools",
			message: `Delete ${selectedPoolIds.length} proxy pool(s)? This cannot be undone.`,
			onConfirm: () =>
				runBulkDelete({
					ids: selectedPoolIds,
					boundLabel: selectedPoolIds.length === 1 ? " proxy pool" : " proxy pools",
				}),
		})
	}

	// Deletes everything on the server, not just the current page or filter, so
	// it is unaffected by how much of the list the browser happens to have loaded.
	const deleteAllPools = () => {
		if (proxyPools.length === 0) return
		const boundCount = proxyPools.reduce((sum, p) => sum + (p.boundConnectionCount || 0), 0)
		setConfirmState({
			title: "Delete All Proxy Pools",
			message:
				boundCount > 0
					? `This deletes all ${proxyPools.length} proxy pool(s). ${boundCount} connection(s) are still bound to a pool and will be left untouched. This cannot be undone.`
					: `This deletes all ${proxyPools.length} proxy pool(s). This cannot be undone.`,
			onConfirm: () =>
				runBulkDelete({
					all: true,
					boundLabel: " proxy pools",
				}),
		})
	}

	// The pool list can hold six thousand entries, and testing them is one request
	// each - minutes of work that used to be driven by this component. If the tab
	// closed mid-run the loop died with it and the health status was left half
	// written, so the work now belongs to the server: one POST starts it, this
	// page only reads progress, and the banner and the bell can show it after a
	// reload or from another menu.
	const handleHealthCheck = async () => {
		const targets = (
			selectedPoolIds.length > 0
				? proxyPools.filter((p) => selectedPoolIds.includes(p.id))
				: proxyPools
		).filter((p) => !isComboPool(p))
		if (targets.length === 0) return

		setHealthChecking(true)
		setHealthProgress({ current: 0, total: targets.length })

		try {
			const { jobId, pollMs } = await startDashboardJob(
				"health-check",
				{ poolIds: targets.map((p) => p.id) },
				"Health check",
			)
			await followDashboardJob("health-check", jobId, {
				title: "Health check",
				pollMs,
				onProgress: (job) => {
					const m = /(\d+)\s*\/\s*(\d+)/.exec(String(job.message || ""))
					if (m) {
						setHealthProgress({ current: Number(m[1]), total: Number(m[2]) })
					}
				},
				onFinal: (job) => {
					if (job.status === "cancelled") {
						notify.info(job.message || "Health check stopped")
						return
					}
					if (job.status !== "done") {
						notify.error(job.error || job.message || "Health check failed")
						return
					}
					const deadIds = job.result?.deadIds || []
					if (deadIds.length > 0) {
						setConfirmState({
							title: "Disable Dead Proxies",
							message: `Alive: ${job.result.alive}, Dead: ${deadIds.length}.\n\nDisable ${deadIds.length} dead proxies?`,
							onConfirm: async () => {
								setConfirmState(null)
								setBulkBusy(true)
								try {
									// Count what actually landed. The previous version reported every id
									// as disabled without looking at a single response, so a rejected
									// write still showed a green "Disabled N" toast.
									let disabled = 0
									const failed: string[] = []
									for (const id of deadIds) {
										try {
											const res = await fetch(`/api/proxy-pools/${id}`, {
												method: "PUT",
												headers: { "Content-Type": "application/json" },
												body: JSON.stringify({ isActive: false }),
											})
											if (res.ok) disabled++
											else failed.push(id)
										} catch (error) {
											console.error(`Failed to disable proxy ${id}:`, error)
											failed.push(id)
										}
									}
									await fetchProxyPools()
									if (failed.length === 0) {
										notify.success(`Disabled ${disabled} dead proxies`)
									} else if (disabled === 0) {
										notify.error(`Could not disable any of the ${failed.length} dead proxies`)
									} else {
										notify.warning(
											`Disabled ${disabled} of ${deadIds.length} dead proxies; ${failed.length} failed`,
										)
									}
								} finally {
									setBulkBusy(false)
								}
							},
						})
					} else {
						notify.success(job.message || "Health check done")
					}
				},
			})
		} catch (error) {
			notify.error(error?.message || "Could not start the health check")
		} finally {
			await fetchProxyPools()
			setHealthChecking(false)
			setHealthProgress({ current: 0, total: 0 })
		}
	}

	// Reattach to a health check that outlived this page. The server kept it
	// running, so this only reconnects the banner - it never starts a new run.
	useEffect(() => {
		const stored = readStoredDashboardJob("health-check")
		if (!stored) return
		let alive = true
		;(async () => {
			const job = await fetchDashboardJob(stored.jobId)
			if (!alive) return
			if (!job || job.status === "done" || job.status === "error" || job.status === "cancelled") {
				clearStoredDashboardJob("health-check")
				return
			}
			setHealthChecking(true)
			setHealthProgress({
				current: 0,
				total: Number(job.result?.total) || 0,
			})
			await followDashboardJob("health-check", stored.jobId, {
				title: "Health check",
				onFinal: (final) => {
					clearStoredDashboardJob("health-check")
					if (!alive) return
					if (final.status === "done") {
						notifyActions.success(final.message || "Health check done")
					} else if (final.status === "cancelled") {
						notifyActions.info(final.message || "Health check stopped")
					} else {
						notifyActions.error(final.error || final.message || "Health check failed")
					}
				},
			})
		})()
		return () => {
			alive = false
		}
		// Mount-only by design: fetchDashboardJob/followDashboardJob are module
		// functions with stable identity, and notifyActions is memoized on the
		// stable store actions.
	}, [notifyActions])

	// Reattach to any relay deploy / redeploy jobs that outlived this page.
	useEffect(() => {
		let alive = true
		const configs = [
			{ kind: "deploy-relay", title: "Deploying relay" },
			{ kind: "redeploy-relay", title: "Redeploying relay" },
			{ kind: "redeploy-outdated", title: "Redeploying outdated relays" },
		] as const
		for (const { kind, title } of configs) {
			const stored = readStoredDashboardJob(kind)
			if (!stored) continue
			;(async () => {
				const job = await fetchDashboardJob(stored.jobId)
				if (!alive) return
				if (!job || job.status === "done" || job.status === "error" || job.status === "cancelled") {
					clearStoredDashboardJob(kind)
					return
				}
				setDeploying(true)
				setDeployKind(kind)
				setDeployLabel(job.title || title)
				await followDashboardJob(kind, stored.jobId, {
					title: job.title || title,
					onFinal: async (final) => {
						clearStoredDashboardJob(kind)
						if (!alive) return
						await fetchProxyPools()
						if (final.status === "done") {
							notifyActions.success(final.message || "Done")
						} else if (final.status === "cancelled") {
							notifyActions.info(final.message || "Cancelled")
						} else {
							notifyActions.error(final.error || final.message || "Failed")
						}
					},
				})
				if (alive) {
					setDeploying(false)
					setDeployKind(null)
					setDeployLabel(null)
				}
			})()
		}
		return () => {
			alive = false
		}
	}, [fetchProxyPools, notifyActions])

	// Reattach after a navigation or reload: the server keeps the run going, so a
	// stored job id only needs its progress banner back, not a new run.
	useEffect(() => {
		const stored = readStoredJob()
		if (!stored) return
		let alive = true
		;(async () => {
			const total = stored.total || 0
			setImporting(true)
			importAbortRef.current = stored.jobId
			useTaskStore.getState().start({
				id: PROXY_IMPORT_TASK,
				title: "Importing proxies",
				message: `0/${total} proxies`,
				progress: 0,
				href: "/dashboard/proxy-pools",
				onCancel: () => cancelProxyImportJob(stored.jobId),
			})
			const final = await pollProxyImportJob(
				stored.jobId,
				(job) => {
					if (!alive) return
					useTaskStore.getState().update(PROXY_IMPORT_TASK, {
						message: job.message || `${job.counts?.processed ?? 0}/${total} proxies`,
						progress: Number(job.progress) || 0,
					})
				},
				{ pollMs: 1000 },
			)
			if (!alive) return
			if (final?.status === "done") {
				await fetchProxyPools()
				notifyActions.success(final.message || "Batch import completed")
			} else if (final?.status === "cancelled") {
				await fetchProxyPools()
				notifyActions.info(final.message || "Batch import stopped")
			} else if (final?.status === "error") {
				notifyActions.error(final.error || final.message || "Batch import failed")
			}
			useTaskStore.getState().finish(PROXY_IMPORT_TASK)
			importAbortRef.current = null
			setImporting(false)
		})()
		return () => {
			alive = false
		}
		// One shot on mount: this reconnects to a run that outlived the page, and
		// polling keeps going through `pollProxyImportJob` even across later
		// navigations while the task store keeps the banner. notifyActions is
		// memoized on the stable store actions, so it never invalidates this.
	}, [fetchProxyPools, notifyActions])

	const openBatchImportModal = () => {
		setBatchImportText("")
		setShowBatchImportModal(true)
	}

	// No `importing` guard: the modal is already closed once a run starts, and
	// the docked banner owns Cancel. Re-opening the dialog mid-run to paste a
	// different list is harmless - handleBatchImport refuses a second run itself.
	const closeBatchImportModal = () => {
		setShowBatchImportModal(false)
	}

	const openVercelModal = () => {
		setVercelForm(VERCEL_FORM_DEFAULTS)
		setShowVercelModal(true)
	}

	// No `deploying` guard. Both guards below were wrong twice over: the modal
	// kept its own `fixed inset-0` overlay on screen for the whole deploy, and the
	// success path called these closers *while* `deploying` was still true, so
	// `if (deploying) return` turned the close into a no-op and the dialog never
	// went away. Deploy progress is announced through the bell task store.
	const closeVercelModal = () => {
		setShowVercelModal(false)
	}

	const openCloudflareModal = () => {
		setCloudflareForm({ accountId: "", apiToken: "", projectName: "cloudflare-relay" })
		setShowCloudflareModal(true)
	}

	const closeCloudflareModal = () => {
		setShowCloudflareModal(false)
	}

	// Relay deploys are one long request each (the provider builds, uploads, and
	// reports ready). The dialog closes the moment the request starts and the run
	// belongs to the server, so closing the browser during a minute-long deploy
	// no longer loses it: the banner follows it here, and a reload reattaches.
	const runRelayDeploy = async (provider, form, { label, onDone }) => {
		setDeployLabel(label)
		setDeployKind("deploy-relay")
		setDeploying(true)
		try {
			const { jobId, pollMs } = await startDashboardJob("deploy-relay", { provider, form }, label)
			await followDashboardJob("deploy-relay", jobId, {
				title: label,
				pollMs,
				onFinal: async (job) => {
					await fetchProxyPools()
					onDone?.()
					if (job.status === "done") {
						notify.success(job.message || "Deployed")
					} else if (job.status === "cancelled") {
						notify.info(job.message || "Deploy cancelled")
					} else {
						notify.error(job.error || job.message || "Deploy failed")
					}
				},
			})
		} catch (error) {
			notify.error(error?.message || "Deploy failed")
		} finally {
			clearStoredDashboardJob("deploy-relay")
			setDeploying(false)
			setDeployKind(null)
			setDeployLabel(null)
		}
	}

	const openNetlifyModal = () => {
		setNetlifyForm({ netlifyToken: "", projectName: "netlify-relay" })
		setShowNetlifyModal(true)
	}

	const closeNetlifyModal = () => {
		setShowNetlifyModal(false)
	}

	const handleVercelDeploy = async () => {
		if (!vercelForm.vercelToken.trim()) return
		setShowVercelModal(false)
		await runRelayDeploy("vercel", vercelForm, {
			label: "Deploying Vercel Relay",
			onDone: closeVercelModal,
		})
	}

	const handleCloudflareDeploy = async () => {
		if (!cloudflareForm.accountId.trim() || !cloudflareForm.apiToken.trim()) return
		setShowCloudflareModal(false)
		await runRelayDeploy("cloudflare", cloudflareForm, {
			label: "Deploying Cloudflare Worker",
			onDone: closeCloudflareModal,
		})
	}

	const handleNetlifyDeploy = async () => {
		if (!netlifyForm.netlifyToken.trim()) return
		setShowNetlifyModal(false)
		await runRelayDeploy("netlify", netlifyForm, {
			label: "Deploying Netlify Relay",
			onDone: closeNetlifyModal,
		})
	}

	const handleBatchImport = async () => {
		const { entries: parsedEntries, errors: invalidLines } = parseProxyImport(batchImportText)

		if (parsedEntries.length === 0 && invalidLines.length === 0) {
			notify.warning("Please paste at least one proxy line.")
			return
		}

		if (invalidLines.length > 0) {
			notify.error(`Invalid proxy format:\n${invalidLines.join("\n")}`)
			return
		}

		setImporting(true)
		// Close the modal as soon as the run starts. Its `fixed inset-0` overlay
		// used to stay mounted with both buttons disabled and swallowed every click
		// on the page. Progress reports through the task store, which survives
		// navigation and surfaces in the notification bell.
		setShowBatchImportModal(false)

		const total = parsedEntries.length
		try {
			// The insert loop now runs on the server: posting a thousand entries one
			// round trip at a time from the page meant the run died with the tab, so
			// closing the browser or refreshing halfway left the list half-imported
			// with no resume. The server keeps going and this page only reads
			// progress, which is also what lets the operator navigate elsewhere.
			const { jobId, pollMs } = await startProxyImportJob(parsedEntries)
			writeStoredJob(jobId, total)
			importAbortRef.current = jobId
			useTaskStore.getState().start({
				id: PROXY_IMPORT_TASK,
				title: "Importing proxies",
				message: `0/${total} proxies`,
				progress: 0,
				href: "/dashboard/proxy-pools",
				onCancel: () => cancelProxyImportJob(jobId),
			})

			const final = await pollProxyImportJob(
				jobId,
				(job) => {
					useTaskStore.getState().update(PROXY_IMPORT_TASK, {
						message: job.message || `${job.counts?.processed ?? 0}/${total} proxies`,
						progress: Number(job.progress) || 0,
					})
				},
				{ pollMs },
			)

			if (final?.status === "done") {
				await fetchProxyPools()
				notify.success(final.message || "Batch import completed")
			} else if (final?.status === "cancelled") {
				await fetchProxyPools()
				notify.info(final.message || "Batch import stopped")
			} else if (final?.status === "error") {
				notify.error(final.error || final.message || "Batch import failed")
			}
			// A null final means the record expired (server restarted, or the run
			// outlived its TTL). No toast either way: nothing is known to have gone
			// wrong, and claiming otherwise would be the worse lie.
		} catch (error) {
			console.log("Error starting proxy import:", error)
			notify.error(error?.message || "Batch import failed")
		} finally {
			useTaskStore.getState().finish(PROXY_IMPORT_TASK)
			importAbortRef.current = null
			setImporting(false)
		}
	}

	const activeCount = useMemo(
		() => proxyPools.filter((pool) => pool.isActive === true).length,
		[proxyPools],
	)

	const outdatedRedeployableCount = useMemo(
		() => proxyPools.filter((pool) => pool.relayUpdateAvailable && pool.canRedeploy).length,
		[proxyPools],
	)

	if (loading) {
		return (
			<PageShell width="reading">
				<CardSkeleton />
				<CardSkeleton />
			</PageShell>
		)
	}

	return (
		<PageShell width="reading">
			<div className="flex flex-col gap-3 sm:flex-row sm:items-start sm:justify-between">
				<div className="min-w-0">
					<h1 className="text-xl font-semibold sm:text-2xl">Proxy Pools</h1>
				</div>

				<div className="grid grid-cols-1 gap-2 sm:flex sm:items-center">
					<div className="relative" ref={relayMenuRef}>
						<Button
							size="sm"
							variant="secondary"
							icon="rocket_launch"
							loading={deploying && deployKind === "deploy-relay"}
							disabled={deploying && deployKind === "deploy-relay"}
							onClick={() => setShowRelayMenu(!showRelayMenu)}
						>
							{deploying && deployKind === "deploy-relay" ? deployLabel || "Deploying..." : "Deploy Relay"}
							{!(deploying && deployKind === "deploy-relay") && (
								<Icon name={showRelayMenu ? "expand_less" : "expand_more"} size={18} className="ml-1" />
							)}
						</Button>

						{showRelayMenu && (
							<div className="absolute left-0 top-full z-50 mt-1 w-48 rounded-xl border border-border bg-surface p-1 shadow-xl sm:left-auto sm:right-0">
								<button
									onClick={() => {
										openCloudflareModal()
										setShowRelayMenu(false)
									}}
									className="flex w-full items-center gap-2 rounded-lg px-3 py-2 text-sm text-text-main transition-colors hover:bg-surface-2"
								>
									<Icon name="cloud" size={20} className="text-orange-500" />
									Cloudflare Relay
								</button>
								<button
									onClick={() => {
										openVercelModal()
										setShowRelayMenu(false)
									}}
									className="flex w-full items-center gap-2 rounded-lg px-3 py-2 text-sm text-text-main transition-colors hover:bg-surface-2"
								>
									<Icon name="cloud_upload" size={20} className="text-blue-500" />
									Vercel Relay
								</button>
								<button
									onClick={() => {
										openNetlifyModal()
										setShowRelayMenu(false)
									}}
									className="flex w-full items-center gap-2 rounded-lg px-3 py-2 text-sm text-text-main transition-colors hover:bg-surface-2"
								>
									<Icon name="deployed_code" size={20} className="text-teal-500" />
									Netlify Relay
								</button>
							</div>
						)}
					</div>

					<Button
						size="sm"
						variant="secondary"
						icon="upload"
						loading={importing}
						onClick={openBatchImportModal}
					>
						{importing ? "Importing..." : "Batch Import"}
					</Button>
					<Button size="sm" variant="secondary" icon="layers" onClick={openCreateComboModal}>
						Create Combo
					</Button>
					<Button size="sm" icon="add" onClick={openCreateModal}>
						Add Proxy Pool
					</Button>
				</div>
			</div>

			{activeTasks.length > 0 && (
				<div className="flex flex-col gap-2">
					{activeTasks.map((task) => {
						const pct =
							typeof task.progress === "number" && Number.isFinite(task.progress)
								? Math.min(100, Math.max(0, Math.round(task.progress)))
								: 0
						return (
							<div
								key={task.id}
								className="rounded-xl border border-primary/30 bg-primary/5 px-4 py-3 shadow-sm"
							>
								<div className="flex items-center gap-3">
									<Icon
										name="progress_activity"
										size={20}
										className="animate-spin text-primary shrink-0"
									/>
									<div className="min-w-0 flex-1">
										<p className="text-sm font-semibold text-text-main truncate">
											{task.title || "Working..."}
										</p>
										<p className="text-xs text-text-muted truncate">
											{task.message || "In progress..."}
										</p>
									</div>
									<div className="flex items-center gap-2 shrink-0">
										<span className="text-xs tabular-nums text-text-muted">
											{formatElapsed(task.startedAt, nowMs)}
										</span>
										{pct > 0 && (
											<Badge variant="info" size="sm">
												{pct}%
											</Badge>
										)}
										{typeof task.onCancel === "function" && (
											<Button
												size="xs"
												variant="ghost"
												onClick={() => useTaskStore.getState().cancel(task.id)}
											>
												Cancel
											</Button>
										)}
									</div>
								</div>
								<div className="mt-2.5 h-1.5 w-full overflow-hidden rounded-full bg-primary/15">
									<div
										className="h-full rounded-full bg-primary transition-all duration-300 animate-pulse"
										style={{ width: pct > 0 ? `${Math.max(8, pct)}%` : "33%" }}
									/>
								</div>
							</div>
						)
					})}
				</div>
			)}

			<Card>
				<div className="mb-4 flex flex-wrap items-center gap-2">
					{proxyPools.length > 0 && (
						<label className="flex items-center gap-1.5 text-xs text-text-muted cursor-pointer">
							<input
								type="checkbox"
								checked={allSelected}
								onChange={toggleSelectAll}
								className="size-4 rounded border-black/20 dark:border-white/20"
							/>
							{allSelected ? "Unselect all" : "Select all"}
						</label>
					)}
					<Badge variant="default">Total: {proxyPools.length}</Badge>
					<Badge variant="success">Active: {activeCount}</Badge>
					{comboCount > 0 && <Badge variant="info">Combos: {comboCount}</Badge>}
					{outdatedRedeployableCount > 0 && (
						<Button
							size="sm"
							variant="secondary"
							icon="rocket_launch"
							loading={deploying && deployKind === "redeploy-outdated"}
							onClick={runRedeployOutdated}
							disabled={deploying || bulkBusy || healthChecking}
						>
							{deploying && deployKind === "redeploy-outdated"
								? "Redeploying..."
								: `Redeploy Outdated (${outdatedRedeployableCount})`}
						</Button>
					)}
					{proxyPools.length > 0 && (
						<Button
							size="sm"
							variant="secondary"
							icon="delete"
							onClick={deleteAllPools}
							disabled={bulkBusy || healthChecking}
							className="ml-auto"
							title="Delete every proxy pool at once"
						>
							Delete All
						</Button>
					)}
				</div>

				{(selectedPoolIds.length > 0 || healthChecking) && (
					<div className="mb-4 flex flex-wrap items-center gap-2 rounded-lg border border-primary/30 bg-primary/5 px-3 py-2">
						<Icon name="checklist" size={18} className="text-primary" />
						<span className="text-xs font-medium text-primary">
							{selectedPoolIds.length > 0 ? `${selectedPoolIds.length} selected` : "All pools"}
						</span>
						<div className="ml-auto flex flex-wrap items-center gap-2">
							<Button
								size="sm"
								icon="health_and_safety"
								loading={healthChecking}
								onClick={handleHealthCheck}
								disabled={healthChecking || bulkBusy || proxyPools.length === 0}
							>
								{healthChecking
									? `Checking ${healthProgress.current}/${healthProgress.total}`
									: "Health Check"}
							</Button>
							{selectedPoolIds.length > 0 && (
								<>
									<Button
										size="sm"
										variant="secondary"
										icon="toggle_on"
										onClick={() => bulkSetActive(true)}
										disabled={bulkBusy || healthChecking}
									>
										Activate
									</Button>
									<Button
										size="sm"
										variant="secondary"
										icon="toggle_off"
										onClick={() => bulkSetActive(false)}
										disabled={bulkBusy || healthChecking}
									>
										Deactivate
									</Button>
									<Button
										size="sm"
										variant="secondary"
										icon="delete"
										onClick={bulkDelete}
										disabled={bulkBusy || healthChecking}
									>
										Delete
									</Button>
									<Button
										size="sm"
										variant="ghost"
										onClick={clearSelection}
										disabled={bulkBusy || healthChecking}
									>
										Clear
									</Button>
								</>
							)}
						</div>
					</div>
				)}

				{proxyPools.length > 0 && (
					<div className="flex flex-col sm:flex-row sm:items-center gap-3 pb-4">
						<div className="flex-1 min-w-0">
							<Input
								placeholder="Search by name or proxy URL..."
								value={search}
								onChange={(e) => setSearch(e.target.value)}
								icon="search"
								className="w-full"
							/>
						</div>
						<div className="flex items-center gap-1 p-1 rounded-lg bg-surface-2">
							{[
								{ id: "all", label: "All" },
								{ id: "active", label: "Active" },
								{ id: "inactive", label: "Inactive" },
								{ id: "combos", label: "Combos" },
								{ id: "unbound", label: "Unbound" },
							].map((opt) => (
								<button
									key={opt.id}
									type="button"
									onClick={() => setStatusFilter(opt.id)}
									aria-pressed={statusFilter === opt.id}
									className={`px-3 py-1.5 rounded-md text-xs font-medium transition-colors cursor-pointer whitespace-nowrap ${
										statusFilter === opt.id
											? "bg-surface text-text-main shadow-sm"
											: "text-text-muted hover:text-text-main"
									}`}
								>
									{opt.label}
								</button>
							))}
						</div>
						<span className="text-xs text-text-muted whitespace-nowrap">
							{filteredPools.length} of {proxyPools.length}
						</span>
					</div>
				)}

				{proxyPools.length === 0 ? (
					<div className="text-center py-10">
						<p className="text-text-main font-medium mb-1">No proxy pool entries yet</p>
						<p className="text-sm text-text-muted mb-4">
							Create a proxy pool entry, then assign it to connections.
						</p>
						<Button icon="add" onClick={openCreateModal}>
							Add Proxy Pool
						</Button>
					</div>
				) : filteredPools.length === 0 ? (
					<div className="text-center py-10">
						<p className="text-text-main font-medium mb-1">No proxy pools match this filter</p>
						<p className="text-sm text-text-muted mb-4">
							{proxyPools.length} entries are loaded. Clear the search or pick another status.
						</p>
						<Button
							variant="secondary"
							icon="filter_alt_off"
							onClick={() => {
								setSearch("")
								setStatusFilter("all")
							}}
						>
							Clear filter
						</Button>
					</div>
				) : (
					<div className="flex flex-col divide-y divide-border-subtle">
						{visiblePools.map((pool) => {
							const isRowRedeploying =
								redeployingId === pool.id ||
								(deploying &&
									deployKind === "redeploy-outdated" &&
									pool.relayUpdateAvailable &&
									pool.canRedeploy)
							return (
								<div
									key={pool.id}
									className="flex flex-col gap-3 py-3 sm:flex-row sm:items-center sm:justify-between"
								>
								<div className="flex items-start gap-3 min-w-0 flex-1">
									<input
										type="checkbox"
										checked={selectedPoolIds.includes(pool.id)}
										onChange={(event) =>
											toggleSelect(
												pool.id,
												event.target.checked,
												(event.nativeEvent as MouseEvent).shiftKey === true,
											)
										}
										aria-label={`Select ${pool.name}`}
										className="mt-1 size-4 shrink-0 rounded border-black/20 dark:border-white/20"
									/>
									<div className="min-w-0 flex-1">
										<div className="flex items-center gap-2 flex-wrap">
											<p className="min-w-0 max-w-full truncate text-sm font-medium sm:max-w-[18rem]">
												{pool.name}
											</p>
											<Badge variant={getStatusVariant(pool.testStatus)} size="sm" dot>
												{pool.testStatus || "unknown"}
											</Badge>
											<Badge variant={pool.isActive ? "success" : "default"} size="sm">
												{pool.isActive ? "active" : "inactive"}
											</Badge>
											{isComboPool(pool) && (
												<>
													<Badge variant="info" size="sm">
														combo
													</Badge>
													<Badge variant="default" size="sm">
														{pool.comboStrategy || "fallback"}
													</Badge>
												</>
											)}
											{pool.type === "vercel" && (
												<Badge variant="default" size="sm">
													vercel relay
												</Badge>
											)}
											{pool.type === "cloudflare" && (
												<Badge variant="default" size="sm">
													cloudflare relay
												</Badge>
											)}
											{pool.type === "netlify" && (
												<Badge variant="default" size="sm">
													netlify relay
												</Badge>
											)}
											{pool.type === "vercel" && pool.relayTransport && (
												<Badge variant="default" size="sm">
													{pool.relayTransport}
												</Badge>
											)}
											{isRelayPool(pool) && pool.hasDeployToken && (
												<Badge variant="info" size="sm">
													key saved
												</Badge>
											)}
											{isRelayPool(pool) && pool.relayUpdateAvailable && (
												<Badge variant="warning" size="sm">
													update available
												</Badge>
											)}
											{pool.isDefault === true && (
												<Badge variant="success" size="sm">
													Default
												</Badge>
											)}
											{pool.vpnRotateUrl && (
												<Badge variant="default" size="sm">
													vpn rotate
												</Badge>
											)}
											<Badge variant="default" size="sm">
												{pool.boundConnectionCount || 0} bound
											</Badge>
											{isRowRedeploying && (
												<Badge variant="info" size="sm">
													<span className="inline-flex items-center gap-1">
														<Icon name="progress_activity" size={12} className="animate-spin" />
														Redeploying...
													</span>
												</Badge>
											)}
											{testingId === pool.id && (
												<Badge variant="info" size="sm">
													<span className="inline-flex items-center gap-1">
														<Icon name="progress_activity" size={12} className="animate-spin" />
														Testing...
													</span>
												</Badge>
											)}
											{rotatingId === pool.id && (
												<Badge variant="info" size="sm">
													<span className="inline-flex items-center gap-1">
														<Icon name="progress_activity" size={12} className="animate-spin" />
														Rotating VPN...
													</span>
												</Badge>
											)}
										</div>
										{isComboPool(pool) ? (
											<div className="flex flex-wrap items-center gap-1.5 mt-1">
												{(pool.poolIds || []).map((mid, idx) => {
													const member = poolById.get(String(mid))
													const memberActive = member?.isActive === true
													return (
														<span
															key={`${pool.id}-${mid}`}
															className={`inline-flex items-center gap-1 rounded border px-1.5 py-0.5 text-[11px] ${
																member && memberActive
																	? "border-border bg-surface-2 text-text-main"
																	: "border-amber-500/30 bg-amber-500/10 text-amber-600 dark:text-amber-400"
															}`}
														>
															<span className="text-text-muted">{idx + 1}.</span>
															{member ? member.name : `${mid} (missing)`}
															{member && !memberActive ? " (inactive)" : ""}
														</span>
													)
												})}
											</div>
										) : (
											<>
												<p className="text-xs text-text-muted truncate mt-1">{pool.proxyUrl}</p>
												{pool.noProxy ? (
													<p className="text-xs text-text-muted truncate">
														No proxy: {pool.noProxy}
													</p>
												) : null}
											</>
										)}
										<p className="text-[11px] text-text-muted mt-1">
											Last tested: {formatDateTime(pool.lastTestedAt)}
											{typeof pool.lastLatencyMs === "number" ? ` · ${pool.lastLatencyMs}ms` : ""}
											{pool.egressIp
												? ` · Egress: ${pool.egressIp}${pool.egressChanged === false ? " (unchanged)" : ""}`
												: ""}
											{pool.lastError ? ` · ${pool.lastError}` : ""}
											{pool.lastRedeployError ? ` · Redeploy error: ${pool.lastRedeployError}` : ""}
										</p>
									</div>
								</div>

								<div className="flex items-center justify-end gap-1">
									<Toggle
										size="sm"
										checked={pool.isActive === true}
										disabled={togglingId === pool.id}
										onChange={() => handleToggleActive(pool)}
									/>
									{!isComboPool(pool) && pool.vpnRotateUrl && (
										<button
											onClick={() => handleRotate(pool)}
											className="p-2 rounded hover:bg-surface-2 text-text-muted hover:text-primary"
											title="Rotate VPN exit"
											disabled={rotatingId === pool.id}
										>
											<Icon
												name={rotatingId === pool.id ? "progress_activity" : "autorenew"}
												size={18}
												style={
													rotatingId === pool.id ? { animation: "spin 1s linear infinite" } : undefined
												}
											/>
										</button>
									)}
									{!isComboPool(pool) && isRelayPool(pool) && (
										<button
											onClick={() => runRelayRedeploy(pool)}
											className="p-2 rounded hover:bg-surface-2 text-text-muted hover:text-primary disabled:opacity-60"
											title={
												isRowRedeploying
													? "Redeploying relay..."
													: pool.canRedeploy
														? "Redeploy relay"
														: "Save API key to enable redeploy"
											}
											disabled={deploying}
										>
											<Icon
												name={isRowRedeploying ? "progress_activity" : "rocket_launch"}
												size={18}
												className={isRowRedeploying ? "animate-spin text-primary" : undefined}
											/>
										</button>
									)}
									<button
										onClick={() => handleTest(pool.id)}
										className="p-2 rounded hover:bg-surface-2 text-text-muted hover:text-primary"
										title={isComboPool(pool) ? "Test combo members" : "Test proxy"}
										disabled={testingId === pool.id}
									>
										<Icon
											name={testingId === pool.id ? "progress_activity" : "science"}
											size={18}
											style={testingId === pool.id ? { animation: "spin 1s linear infinite" } : undefined}
										/>
									</button>
									<button
										onClick={() => (isComboPool(pool) ? openEditComboModal(pool) : openEditModal(pool))}
										className="p-2 rounded hover:bg-surface-2 text-text-muted hover:text-primary"
										title="Edit"
									>
										<Icon name="edit" size={18} />
									</button>
									<button
										onClick={() => handleDelete(pool)}
										className="p-2 rounded hover:bg-red-500/10 text-red-500"
										title="Delete"
									>
										<Icon name="delete" size={18} />
									</button>
								</div>
							</div>
							)
						})}
					</div>
				)}

				{filteredPools.length > 0 && totalPages > 1 && (
					<Pagination
						currentPage={safePage}
						pageSize={pageSize}
						totalItems={filteredPools.length}
						onPageChange={changePage}
						onPageSizeChange={changePageSize}
					/>
				)}
			</Card>

			<Modal
				isOpen={showBatchImportModal}
				title="Batch Import Proxies"
				onClose={closeBatchImportModal}
			>
				<div className="flex flex-col gap-4">
					<div>
						<label className="text-sm font-medium text-text-main mb-1 block">
							Paste Proxy List (One per line)
						</label>
						<textarea
							value={batchImportText}
							onChange={(e) => setBatchImportText(e.target.value)}
							placeholder={"http://user:pass@127.0.0.1:7897\n127.0.0.1:7897:user:pass"}
							className="w-full min-h-[180px] py-2 px-3 text-sm text-text-main bg-surface border border-border dark:bg-white/5 rounded-md focus:ring-1 focus:ring-primary/30 focus:border-primary/50 focus:outline-none transition-all"
						/>
						<p className="text-xs text-text-muted mt-1">
							Supported formats: protocol://user:pass@host:port, host:port:user:pass
						</p>
					</div>

					<div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
						<Button fullWidth onClick={handleBatchImport} disabled={!batchImportText.trim() || importing}>
							{importing ? "Importing..." : "Import"}
						</Button>
						<Button fullWidth variant="ghost" onClick={closeBatchImportModal}>
							{importing ? "Run in background" : "Cancel"}
						</Button>
					</div>
				</div>

				{/* The import banner lives in the task store so it survives
            navigation and shows in the notification bell; no second card
            inside the modal. */}
			</Modal>

			<Modal isOpen={showVercelModal} title="Deploy Vercel Relay" onClose={closeVercelModal}>
				<div className="flex flex-col gap-4">
					<div className="rounded-lg bg-blue-500/5 border border-blue-500/10 p-3 flex flex-col gap-1.5">
						<p className="text-sm text-text-main font-medium">What is Vercel Relay?</p>
						<p className="text-xs text-text-muted">
							Forwards all AI provider requests through Vercel&apos;s edge network so your real IP stays
							hidden.
						</p>
						<ul className="text-xs text-text-muted list-disc pl-4 space-y-0.5">
							<li>
								Your IP is replaced by Vercel&apos;s dynamic edge IPs (hundreds of IPs across 20+ global
								regions)
							</li>
							<li>
								Vercel serves millions of apps - providers can&apos;t block Vercel IPs without affecting
								legitimate traffic
							</li>
							<li>Free tier: 100GB bandwidth/month, 500K edge invocations</li>
							<li>Deploy multiple relays on different accounts for more IP diversity</li>
						</ul>
					</div>
					<Input
						label="Vercel API Token"
						value={vercelForm.vercelToken}
						onChange={(e) => setVercelForm((prev) => ({ ...prev, vercelToken: e.target.value }))}
						placeholder="your-vercel-api-token"
						hint={
							<>
								Token is saved securely on this server so 9Router can redeploy automatically when updated.{" "}
								<a
									href="https://vercel.com/account/tokens"
									target="_blank"
									rel="noopener noreferrer"
									className="text-primary hover:underline"
								>
									Get token →
								</a>
							</>
						}
						type="password"
					/>
					<Input
						label="Project Name"
						value={vercelForm.projectName}
						onChange={(e) => setVercelForm((prev) => ({ ...prev, projectName: e.target.value }))}
						placeholder="my-relay"
						hint="Name for your Vercel project (leave empty to auto-generate)"
					/>
					<Toggle
						checked={vercelForm.transport === "wreq"}
						onChange={(next) =>
							setVercelForm((prev) => ({ ...prev, transport: next ? "wreq" : "https" }))
						}
						label="Emulate the client's TLS fingerprint"
						description="Installs wreq-js, a native TLS stack, so the upstream sees the same fingerprint as a local client instead of Vercel's. Turn off for a lighter relay that only rotates your IP."
					/>
					<div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
						<Button
							fullWidth
							onClick={handleVercelDeploy}
							disabled={!vercelForm.vercelToken.trim() || deploying}
						>
							Deploy
						</Button>
						<Button fullWidth variant="ghost" onClick={closeVercelModal} disabled={deploying}>
							Cancel
						</Button>
					</div>
				</div>
			</Modal>

			<Modal
				isOpen={showCloudflareModal}
				title="Deploy Cloudflare Relay"
				onClose={closeCloudflareModal}
			>
				<div className="flex flex-col gap-4">
					<div className="rounded-lg bg-orange-500/5 border border-orange-500/10 p-3 flex flex-col gap-1.5">
						<p className="text-sm text-text-main font-medium">What is Cloudflare Relay?</p>
						<p className="text-xs text-text-muted">
							Forwards all AI provider requests through Cloudflare&apos;s global edge network.
						</p>
						<ul className="text-xs text-text-muted list-disc pl-4 space-y-0.5">
							<li>High performance global routing and IP masking via Cloudflare Workers</li>
							<li>Free tier: 100,000 requests per day</li>
							<li>Requires Cloudflare Account ID and a Workers API Token (Edit Workers permission)</li>
						</ul>
						<div className="mt-2 pt-2 border-t border-orange-500/10 text-xs text-text-muted">
							<p className="font-medium text-text-main mb-1">How to generate your API Token:</p>
							<ol className="list-decimal pl-4 space-y-0.5">
								<li>
									Go to <b>My Profile</b> → <b>API Tokens</b> → <b>Create Token</b>
								</li>
								<li>
									Scroll down to <b>Custom Token</b> and click <b>Get started</b>
								</li>
								<li>
									Under <b>Permissions</b>: Account | Workers Scripts | Edit
								</li>
								<li>
									Under <b>Account Resources</b>: Include | Account | <i>Your Account Name</i>
								</li>
								<li>
									Click <b>Continue to summary</b> → <b>Create Token</b>
								</li>
							</ol>
						</div>
					</div>
					<Input
						label="Account ID"
						value={cloudflareForm.accountId}
						onChange={(e) => setCloudflareForm((prev) => ({ ...prev, accountId: e.target.value }))}
						placeholder="your-cloudflare-account-id"
						hint={<>Found on the right side of the Cloudflare dashboard overview page.</>}
					/>
					<Input
						label="API Token"
						value={cloudflareForm.apiToken}
						onChange={(e) => setCloudflareForm((prev) => ({ ...prev, apiToken: e.target.value }))}
						placeholder="your-cloudflare-api-token"
						hint={
							<>
								Requires &quot;Workers Scripts: Edit&quot; permission.{" "}
								<a
									href="https://dash.cloudflare.com/profile/api-tokens"
									target="_blank"
									rel="noopener noreferrer"
									className="text-primary hover:underline"
								>
									Get token →
								</a>
							</>
						}
						type="password"
					/>
					<Input
						label="Worker Name"
						value={cloudflareForm.projectName}
						onChange={(e) => setCloudflareForm((prev) => ({ ...prev, projectName: e.target.value }))}
						placeholder="my-relay"
						hint="Name for your Cloudflare Worker (leave empty to auto-generate)"
					/>
					<div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
						<Button
							fullWidth
							onClick={handleCloudflareDeploy}
							disabled={!cloudflareForm.accountId.trim() || !cloudflareForm.apiToken.trim() || deploying}
						>
							Deploy Worker
						</Button>
						<Button fullWidth variant="ghost" onClick={closeCloudflareModal} disabled={deploying}>
							Cancel
						</Button>
					</div>
				</div>
			</Modal>

			<Modal isOpen={showNetlifyModal} title="Deploy Netlify Relay" onClose={closeNetlifyModal}>
				<div className="flex flex-col gap-4">
					<div className="rounded-lg bg-teal-500/5 border border-teal-500/10 p-3 flex flex-col gap-1.5">
						<p className="text-sm text-text-main font-medium">What is Netlify Relay?</p>
						<p className="text-xs text-text-muted">
							Deploys a serverless relay function to Netlify&apos;s global edge network. All AI provider
							requests are forwarded through Netlify&apos;s edge, masking your real IP.
						</p>
						<ul className="text-xs text-text-muted list-disc pl-4 space-y-0.5">
							<li>Runs on Netlify Functions with a 60-second execution limit and streaming support</li>
							<li>Free tier: 125,000 function invocations and 100GB bandwidth per month</li>
							<li>Relay URL format: https://your-site.netlify.app/.netlify/functions/relay</li>
							<li>Deploy multiple relays on different accounts for more IP diversity</li>
						</ul>
						<div className="mt-2 pt-2 border-t border-teal-500/10 text-xs text-text-muted">
							<p className="font-medium text-text-main mb-1">How to generate API token:</p>
							<ol className="list-decimal pl-4 space-y-0.5">
								<li>
									Go to <b>User Settings</b> → <b>Applications</b> → <b>Personal access tokens</b>
								</li>
								<li>
									Select <b>New access token</b> and generate a token
								</li>
								<li>Copy the token — you won&apos;t see it again after leaving the page</li>
							</ol>
						</div>
					</div>
					<Input
						label="Netlify API Token"
						value={netlifyForm.netlifyToken}
						onChange={(e) => setNetlifyForm((prev) => ({ ...prev, netlifyToken: e.target.value }))}
						placeholder="nfp_xxxxxxxxxxxxxxxx"
						hint={
							<>
								Token is saved securely on this server so 9Router can redeploy automatically when updated.{" "}
								<a
									href="https://app.netlify.com/user/applications#personal-access-tokens"
									target="_blank"
									rel="noopener noreferrer"
									className="text-primary hover:underline"
								>
									Get token →
								</a>
							</>
						}
						type="password"
					/>
					<Input
						label="Site Name"
						value={netlifyForm.projectName}
						onChange={(e) => setNetlifyForm((prev) => ({ ...prev, projectName: e.target.value }))}
						placeholder="netlify-relay"
						hint="Unique site name (lowercase letters, numbers, hyphens). Your relay URL will be https://site-name.netlify.app/.netlify/functions/relay"
					/>
					<div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
						<Button
							fullWidth
							onClick={handleNetlifyDeploy}
							disabled={!netlifyForm.netlifyToken.trim() || deploying}
						>
							{deploying ? "Deploying... (may take ~1 min)" : "Deploy"}
						</Button>
						<Button fullWidth variant="ghost" onClick={closeNetlifyModal} disabled={deploying}>
							Cancel
						</Button>
					</div>
				</div>
			</Modal>

			<Modal
				isOpen={showFormModal}
				title={editingProxyPool ? "Edit Proxy Pool" : "Add Proxy Pool"}
				onClose={closeFormModal}
			>
				<div className="flex flex-col gap-4">
					<Input
						label="Name"
						value={formData.name}
						onChange={(e) => setFormData((prev) => ({ ...prev, name: e.target.value }))}
						placeholder="Office Proxy"
					/>
					<Input
						label="Proxy URL"
						value={formData.proxyUrl}
						onChange={(e) => setFormData((prev) => ({ ...prev, proxyUrl: e.target.value }))}
						placeholder="https://relay.asepharyana.my.id:18443"
					/>
					<Input
						label="No Proxy"
						value={formData.noProxy}
						onChange={(e) => setFormData((prev) => ({ ...prev, noProxy: e.target.value }))}
						placeholder="localhost,127.0.0.1,.internal"
						hint="Comma-separated hosts/domains to bypass proxy"
					/>
					<Input
						label="VPN Rotate URL"
						value={formData.vpnRotateUrl}
						onChange={(e) => setFormData((prev) => ({ ...prev, vpnRotateUrl: e.target.value }))}
						placeholder="https://relay.asepharyana.my.id/api/rotate"
						hint="Optional sidecar endpoint (e.g. fastvpnrelay) to rotate the VPN exit on rate limits"
					/>

					<div className="flex flex-col gap-3 rounded-lg border border-border/50 p-3 sm:flex-row sm:items-center sm:justify-between">
						<div>
							<p className="font-medium text-sm">Active</p>
							<p className="text-xs text-text-muted">Inactive pools are ignored by runtime resolution.</p>
						</div>
						<Toggle
							checked={formData.isActive === true}
							onChange={() => setFormData((prev) => ({ ...prev, isActive: !prev.isActive }))}
							disabled={saving}
						/>
					</div>

					<div className="flex flex-col gap-3 rounded-lg border border-border/50 p-3 sm:flex-row sm:items-center sm:justify-between">
						<div>
							<p className="font-medium text-sm">Strict Proxy</p>
							<p className="text-xs text-text-muted">
								Fail request if proxy is unreachable instead of falling back to direct.
							</p>
						</div>
						<Toggle
							checked={formData.strictProxy === true}
							onChange={() => setFormData((prev) => ({ ...prev, strictProxy: !prev.strictProxy }))}
							disabled={saving}
						/>
					</div>

					{editingProxyPool && isRelayPool(editingProxyPool) && (
						<div className="flex flex-col gap-3 rounded-lg border border-blue-500/20 bg-blue-500/5 p-3">
							<div>
								<p className="font-medium text-sm">Relay Deployment &amp; Auto-Update</p>
								<p className="text-xs text-text-muted">
									Save your API key here so 9Router can redeploy this relay automatically when updated.
								</p>
							</div>
							<Input
								label="Relay API Token"
								type="password"
								value={formData.deployToken}
								onChange={(e) =>
									setFormData((prev) => ({
										...prev,
										deployToken: e.target.value,
										clearDeployToken: e.target.value.trim().length > 0 ? false : prev.clearDeployToken,
										redeployOnSave: e.target.value.trim().length > 0 ? true : prev.redeployOnSave,
									}))
								}
								placeholder={
									editingProxyPool.hasDeployToken
										? "Token saved (leave blank to keep)"
										: "Enter API token to save & enable redeploy"
								}
							/>
							<Input
								label="Project / Worker / Site Name"
								value={formData.relayProjectName}
								onChange={(e) =>
									setFormData((prev) => ({
										...prev,
										relayProjectName: e.target.value,
										redeployOnSave: true,
									}))
								}
								placeholder="vercel-relay"
							/>
							{editingProxyPool.type === "cloudflare" && (
								<Input
									label="Cloudflare Account ID"
									value={formData.relayAccountId}
									onChange={(e) =>
										setFormData((prev) => ({
											...prev,
											relayAccountId: e.target.value,
											redeployOnSave: true,
										}))
									}
									placeholder="your-cloudflare-account-id"
								/>
							)}
							{editingProxyPool.type === "vercel" && (
								<Toggle
									checked={formData.relayTransport === "wreq"}
									onChange={(next) =>
										setFormData((prev) => ({
											...prev,
											relayTransport: next ? "wreq" : "https",
											redeployOnSave: true,
										}))
									}
									label="Emulate the client's TLS fingerprint"
									description="Uses wreq-js when enabled, or node:https when disabled."
								/>
							)}
							{editingProxyPool.hasDeployToken && (
								<Toggle
									checked={formData.clearDeployToken}
									onChange={(next) =>
										setFormData((prev) => ({
											...prev,
											clearDeployToken: next,
											deployToken: next ? "" : prev.deployToken,
											redeployOnSave: next ? false : prev.redeployOnSave,
										}))
									}
									label="Remove saved API token"
									description="Deletes the stored deploy key from this server and disables automatic redeploy."
								/>
							)}
							<Toggle
								checked={formData.redeployOnSave}
								onChange={(next) => setFormData((prev) => ({ ...prev, redeployOnSave: next }))}
								disabled={formData.clearDeployToken}
								label="Redeploy relay after saving"
								description="Automatically pushes the updated worker using your saved API key."
							/>
						</div>
					)}

					<div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
						<Button
							fullWidth
							onClick={handleSave}
							disabled={!formData.name.trim() || !formData.proxyUrl.trim() || saving}
						>
							{saving ? "Saving..." : "Save"}
						</Button>
						<Button fullWidth variant="ghost" onClick={closeFormModal} disabled={saving}>
							Cancel
						</Button>
					</div>
				</div>
			</Modal>

			{/* Create / Edit Proxy Combo Modal */}
			<Modal
				isOpen={showComboModal}
				title={editingCombo ? "Edit Proxy Combo" : "Create Proxy Combo"}
				onClose={closeComboModal}
			>
				<div className="flex flex-col gap-4">
					<Input
						label="Combo Name"
						value={comboForm.name}
						onChange={(e) => setComboForm((prev) => ({ ...prev, name: e.target.value }))}
						placeholder="e.g. opencode-fallback"
					/>

					<div className="flex flex-col gap-1.5">
						<label className="text-sm font-medium text-text-main">Combo Strategy</label>
						<select
							value={comboForm.comboStrategy}
							onChange={(e) =>
								setComboForm((prev) => ({ ...prev, comboStrategy: e.target.value }))
							}
							className="py-2 px-3 text-sm text-text-main bg-white dark:bg-white/5 border border-black/10 dark:border-white/10 rounded-md focus:ring-1 focus:ring-primary/30 focus:border-primary/50 focus:outline-none transition-all"
						>
							{COMBO_STRATEGIES.map((s) => (
								<option key={s.value} value={s.value}>
									{s.label}
								</option>
							))}
						</select>
					</div>

					<div className="flex flex-col gap-2">
						<div className="flex items-center justify-between">
							<label className="text-sm font-medium text-text-main">
								Selected Pools ({comboForm.poolIds.length})
							</label>
							<span className="text-[11px] text-text-muted">Order used by fallback / round-robin</span>
						</div>
						{comboForm.poolIds.length === 0 ? (
							<div className="rounded-lg border border-dashed border-border p-3 text-center text-xs text-text-muted">
								No pools selected yet. Add pools from the list below.
							</div>
						) : (
							<div className="flex flex-col divide-y divide-border-subtle rounded-lg border border-border max-h-48 overflow-y-auto">
								{comboForm.poolIds.map((pid, idx) => {
									const member = poolById.get(String(pid))
									return (
										<div key={pid} className="flex items-center gap-2 px-3 py-2 text-xs">
											<span className="w-5 text-text-muted font-medium">{idx + 1}.</span>
											<span className="flex-1 truncate font-medium text-text-main">
												{member ? member.name : `${pid} (missing)`}
											</span>
											{member?.type && (
												<Badge variant="default" size="sm">
													{member.type}
												</Badge>
											)}
											<button
												type="button"
												onClick={() => moveComboMember(idx, -1)}
												disabled={idx === 0}
												className="p-1 rounded hover:bg-surface-2 text-text-muted disabled:opacity-30"
												title="Move up"
											>
												<Icon name="arrow_upward" size={14} />
											</button>
											<button
												type="button"
												onClick={() => moveComboMember(idx, 1)}
												disabled={idx === comboForm.poolIds.length - 1}
												className="p-1 rounded hover:bg-surface-2 text-text-muted disabled:opacity-30"
												title="Move down"
											>
												<Icon name="arrow_downward" size={14} />
											</button>
											<button
												type="button"
												onClick={() => removeComboMember(pid)}
												className="p-1 rounded hover:bg-red-500/10 text-red-500"
												title="Remove"
											>
												<Icon name="close" size={14} />
											</button>
										</div>
									)
								})}
							</div>
						)}
					</div>

					<div className="flex flex-col gap-2">
						<label className="text-sm font-medium text-text-main">Add Proxy Pools</label>
						<Input
							placeholder="Filter available pools..."
							value={comboPoolSearch}
							onChange={(e) => setComboPoolSearch(e.target.value)}
							icon="search"
						/>
						<div className="flex flex-col divide-y divide-border-subtle rounded-lg border border-border max-h-40 overflow-y-auto">
							{nonComboPools
								.filter((p) => !comboForm.poolIds.includes(p.id))
								.filter((p) => {
									const q = comboPoolSearch.trim().toLowerCase()
									if (!q) return true
									return (
										String(p.name || "").toLowerCase().includes(q) ||
										String(p.proxyUrl || "").toLowerCase().includes(q)
									)
								})
								.map((p) => (
									<button
										key={p.id}
										type="button"
										onClick={() => addComboMember(p.id)}
										className="flex items-center gap-2 px-3 py-2 text-left text-xs hover:bg-surface-2 transition-colors"
									>
										<Icon name="add" size={14} className="text-primary shrink-0" />
										<span className="flex-1 truncate text-text-main">{p.name}</span>
										<Badge variant={p.isActive ? "success" : "default"} size="sm">
											{p.isActive ? "active" : "inactive"}
										</Badge>
									</button>
								))}
							{nonComboPools.filter((p) => !comboForm.poolIds.includes(p.id)).length === 0 && (
								<div className="px-3 py-2 text-xs text-text-muted text-center">
									All proxy pools are already in this combo.
								</div>
							)}
						</div>
					</div>

					<div className="flex items-center justify-between pt-1">
						<span className="text-sm text-text-main">Active</span>
						<Toggle
							size="sm"
							checked={comboForm.isActive === true}
							onChange={() => setComboForm((prev) => ({ ...prev, isActive: !prev.isActive }))}
						/>
					</div>

					<div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
						<Button
							fullWidth
							onClick={handleSaveCombo}
							disabled={!comboForm.name.trim() || comboForm.poolIds.length === 0 || saving}
						>
							{saving ? "Saving..." : editingCombo ? "Update Combo" : "Create Combo"}
						</Button>
						<Button fullWidth variant="ghost" onClick={closeComboModal} disabled={saving}>
							Cancel
						</Button>
					</div>
				</div>
			</Modal>

			{/* Confirm Modal */}
			<ConfirmModal
				isOpen={!!confirmState}
				onClose={() => setConfirmState(null)}
				onConfirm={confirmState?.onConfirm}
				title={confirmState?.title || "Confirm"}
				message={confirmState?.message}
				variant="danger"
			/>
		</PageShell>
	)
}
