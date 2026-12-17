"use client"

import { useSearchParams } from "next/navigation"
import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import { Badge, Button, Card, PageShell, SegmentedControl } from "@/shared/components"
import { CONSOLE_LOG_CONFIG } from "@/shared/constants/config"
import {
	groupIdFor,
	groupLogs,
	parseLogLine,
	SYSTEM_GROUP_ID,
} from "@/shared/utils/consoleLogGroups"
import { createResilientEventSource } from "@/shared/utils/resilientEventSource"
import Icon from "../../../../shared/components/Icon"

type BadgeVariant = "default" | "error" | "primary" | "success" | "warning" | "info"

/** Provider filter sentinel: show lines from every provider. */
const ALL_PROVIDERS = "__all__"

function getStatusBadge(code: unknown): { variant: BadgeVariant; label: string } {
	const num = Number(code) || 500
	if (num >= 500) {
		return {
			variant: "error",
			label: `${num} Server Error`,
		}
	}
	if (num === 429) {
		return {
			variant: "warning",
			label: "429 Rate Limit",
		}
	}
	if (num === 401 || num === 403) {
		return {
			variant: "primary",
			label: num === 403 ? "403 Forbidden" : "401 Unauthorized",
		}
	}
	return {
		variant: "default",
		label: `${num} Error`,
	}
}

interface ConsoleItem {
	index: number
	tag: string
	variant: BadgeVariant
	raw?: string
	timestamp?: string
	[key: string]: unknown
}

function parseConsoleItem(line: string, index: number): ConsoleItem {
	let tag = "LOG"
	let variant: BadgeVariant = "default"

	if (
		line.includes("[ERROR]") ||
		line.includes("✗") ||
		line.includes("Error:") ||
		line.includes("FAILED")
	) {
		tag = "ERROR"
		variant = "error"
	} else if (line.includes("[WARN]") || line.includes("⚠️")) {
		tag = "WARN"
		variant = "warning"
	} else if (line.includes("[INFO]") || line.includes("▶") || line.includes("ℹ️")) {
		tag = "INFO"
		variant = "primary"
	} else if (line.includes("[DB]")) {
		tag = "DATABASE"
		variant = "primary"
	} else if (line.includes("[SYS]") || line.includes("[ROUTER]")) {
		tag = "SYSTEM"
		variant = "default"
	} else if (line.includes("✓") || line.includes("done") || line.includes("SUCCESS")) {
		tag = "SUCCESS"
		variant = "success"
	}

	let timestamp = null
	const tsMatch = line.match(/^(\d{4}-\d{2}-\d{2}T[\d:.]+Z?|\d{2}:\d{2}:\d{2})/)
	if (tsMatch) {
		timestamp = tsMatch[1]
	}

	return {
		index,
		raw: line,
		tag,
		variant,
		timestamp,
	}
}

export default function LogsClient({ initialTab = "errors" }) {
	const searchParams = useSearchParams()
	const queryTab = searchParams?.get("tab")
	const [activeTab, setActiveTab] = useState(queryTab || initialTab)

	/* --- Console Stream State --- */
	const [consoleLogs, setConsoleLogs] = useState([])
	const [consoleConnected, setConsoleConnected] = useState(false)
	const [consoleFilter, setConsoleFilter] = useState("")
	const [consoleLevel, setConsoleLevel] = useState("all")
	const [consoleProvider, setConsoleProvider] = useState(ALL_PROVIDERS)
	const [autoScroll, setAutoScroll] = useState(true)
	const [consoleCopiedId, setConsoleCopiedId] = useState(null)
	const consoleRef = useRef(null)

	/* --- Error Records State --- */
	const [errorLogs, setErrorLogs] = useState([])
	const [errorsLoading, setErrorsLoading] = useState(true)
	const [errorSearch, setErrorSearch] = useState("")
	const [errorStatusFilter, setErrorStatusFilter] = useState("all")
	const [expandedErrorIds, setExpandedErrorIds] = useState(new Set())
	const [errorCopiedId, setErrorCopiedId] = useState(null)
	const [expandedPayloadIds, setExpandedPayloadIds] = useState(new Set())
	const [payloadCache, setPayloadCache] = useState({})
	const [payloadViewTab, setPayloadViewTab] = useState({})

	/* Connect to SSE Console Stream */
	useEffect(() => {
		const handle = createResilientEventSource("/api/translator/console-logs/stream", {
			onStateChange: (isConnected) => setConsoleConnected(isConnected),
			onMessage: (e) => {
				try {
					const msg = JSON.parse(e.data)
					if (msg.type === "init") {
						setConsoleLogs(msg.logs.slice(-CONSOLE_LOG_CONFIG.maxLines))
					} else if (msg.type === "line") {
						setConsoleLogs((prev) => {
							const next = [...prev, msg.line]
							return next.length > CONSOLE_LOG_CONFIG.maxLines
								? next.slice(-CONSOLE_LOG_CONFIG.maxLines)
								: next
						})
					} else if (msg.type === "lines") {
						setConsoleLogs((prev) => {
							const next = [...prev, ...msg.lines]
							return next.length > CONSOLE_LOG_CONFIG.maxLines
								? next.slice(-CONSOLE_LOG_CONFIG.maxLines)
								: next
						})
					} else if (msg.type === "clear") {
						setConsoleLogs([])
					}
				} catch {
					/* fail open */
				}
			},
		})
		return () => handle.close()
	}, [])

	/* Auto-scroll console */
	useEffect(() => {
		if (!autoScroll || !consoleRef.current || activeTab !== "console") return
		consoleRef.current.scrollTop = consoleRef.current.scrollHeight
	}, [consoleLogs, autoScroll, activeTab])

	/* Fetch Error Logs */
	const fetchErrorLogs = useCallback(async () => {
		try {
			const res = await fetch("/api/error-logs", { cache: "no-store" })
			if (res.ok) {
				const data = await res.json()
				setErrorLogs(data.logs || [])
			}
		} catch (err) {
			console.error("Failed to load error logs:", err)
		} finally {
			setErrorsLoading(false)
		}
	}, [])

	useEffect(() => {
		// Same shape as the availability poll: `fetchErrorLogs` only sets state
		// from its own HTTP callback, so the first fetch rides the scheduled tick.
		const tick = () => {
			void fetchErrorLogs()
		}
		tick()
		const interval = setInterval(tick, 6000)
		return () => clearInterval(interval)
	}, [fetchErrorLogs])

	/* Actions */
	const handleClearConsole = async () => {
		if (!window.confirm("Clear all console stream logs?")) return
		try {
			await fetch("/api/translator/console-logs", { method: "DELETE" })
			setConsoleLogs([])
		} catch (err) {
			console.error("Failed to clear console logs:", err)
		}
	}

	const copyText = (text, id, setter) => {
		navigator.clipboard.writeText(text)
		setter(id)
		setTimeout(() => setter(null), 1500)
	}

	const loadErrorPayload = useCallback(
		async (id) => {
			if (payloadCache[id]?.data || payloadCache[id]?.loading) {
				return payloadCache[id]?.data ?? null
			}
			setPayloadCache((prev) => ({ ...prev, [id]: { loading: true } }))
			try {
				const res = await fetch(`/api/error-logs/${id}`, { cache: "no-store" })
				if (!res.ok) throw new Error(`HTTP ${res.status}`)
				const json = await res.json()
				const data = json?.log?.payload ?? null
				setPayloadCache((prev) => ({ ...prev, [id]: { loading: false, data } }))
				return data
			} catch (err) {
				setPayloadCache((prev) => ({
					...prev,
					[id]: { loading: false, error: err?.message || "Failed to load payload" },
				}))
				return null
			}
		},
		[payloadCache],
	)

	const togglePayloadExpand = useCallback(
		(id) => {
			setExpandedPayloadIds((prev) => {
				const next = new Set(prev)
				if (next.has(id)) {
					next.delete(id)
				} else {
					next.add(id)
					void loadErrorPayload(id)
				}
				return next
			})
		},
		[loadErrorPayload],
	)

	const handleDownloadPayload = useCallback(
		async (log) => {
			const data = await loadErrorPayload(log.id)
			if (!data) return
			const blob = new Blob([JSON.stringify(data, null, 2)], { type: "application/json" })
			const url = URL.createObjectURL(blob)
			const a = document.createElement("a")
			a.href = url
			a.download = `error-${log.id}-${log.provider || "provider"}-${log.statusCode || 500}.json`
			document.body.appendChild(a)
			a.click()
			a.remove()
			URL.revokeObjectURL(url)
		},
		[loadErrorPayload],
	)

	const handleCopyAllConsole = () => {
		const text = filteredConsoleItems.map((item) => item.raw).join("\n")
		copyText(text, "all-console", setConsoleCopiedId)
	}

	const handleClearErrors = async () => {
		if (!window.confirm("Clear all recorded error entries?")) return
		try {
			const res = await fetch("/api/error-logs", { method: "DELETE" })
			if (res.ok) setErrorLogs([])
		} catch (err) {
			console.error("Failed to clear error logs:", err)
		}
	}

	const handleCopyAllErrors = () => {
		const formatted = filteredErrorLogs
			.map(
				(l) =>
					`[${l.timestamp}] [${l.statusCode}] ${l.provider || "gateway"}/${l.model || "none"}: ${l.errorMessage}${
						l.stack ? `\n\nStack:\n${l.stack}` : ""
					}`,
			)
			.join("\n\n---\n\n")
		copyText(formatted, "all-errors", setErrorCopiedId)
	}

	const toggleErrorExpand = (id) => {
		setExpandedErrorIds((prev) => {
			const next = new Set(prev)
			if (next.has(id)) next.delete(id)
			else next.add(id)
			return next
		})
	}

	/* Parsed and Filtered Console Items */
	// Derived straight from render data: the stream is already capped by
	// CONSOLE_LOG_CONFIG.maxLines, so re-parsing per render costs less than the
	// extra pass the memo booked in - and it keeps the compiler from having to
	// reason about a cache whose input it cannot see.
	const filteredConsoleItems = consoleLogs
		.map((line, idx) => parseConsoleItem(line, idx))
		.filter((item) => {
			if (consoleLevel === "error" && item.tag !== "ERROR") return false
			if (consoleLevel === "warn" && item.tag !== "WARN") return false
			if (
				consoleLevel === "info" &&
				item.tag !== "INFO" &&
				item.tag !== "DATABASE" &&
				item.tag !== "SYSTEM"
			)
				return false

			if (
				consoleProvider !== ALL_PROVIDERS &&
				groupIdFor(parseLogLine(item.raw)) !== consoleProvider
			) {
				return false
			}

			if (!consoleFilter) return true
			return item.raw.toLowerCase().includes(consoleFilter.toLowerCase())
		})

	// One chip per provider (plus System), so a failing model can be isolated
	// instead of hunting through every request line in the buffer.
	const consoleProviderGroups = useMemo(() => groupLogs(consoleLogs), [consoleLogs])

	const consoleMetrics = useMemo(() => {
		let errors = 0
		let warns = 0
		let info = 0
		for (const line of consoleLogs) {
			if (
				line.includes("[ERROR]") ||
				line.includes("✗") ||
				line.includes("Error:") ||
				line.includes("FAILED")
			)
				errors++
			else if (line.includes("[WARN]") || line.includes("⚠️")) warns++
			else if (line.includes("[INFO]") || line.includes("[DB]") || line.includes("[SYS]")) info++
		}
		return {
			total: consoleLogs.length,
			errors,
			warns,
			info,
		}
	}, [consoleLogs])

	/* Error Metrics & Filtering */
	const filteredErrorLogs = errorLogs.filter((l) => {
		const code = Number(l.statusCode) || 500
		if (errorStatusFilter === "5xx" && code < 500) return false
		if (errorStatusFilter === "429" && code !== 429) return false
		if (errorStatusFilter === "auth" && code !== 401 && code !== 403) return false

		if (!errorSearch) return true
		const term = errorSearch.toLowerCase()
		return (
			(l.errorMessage || "").toLowerCase().includes(term) ||
			(l.provider || "").toLowerCase().includes(term) ||
			(l.model || "").toLowerCase().includes(term) ||
			String(l.statusCode || "").includes(term)
		)
	})

	const errorMetrics = useMemo(() => {
		let server5xx = 0
		let rate429 = 0
		let auth4xx = 0
		for (const l of errorLogs) {
			const c = Number(l.statusCode) || 500
			if (c >= 500) server5xx++
			else if (c === 429) rate429++
			else if (c === 401 || c === 403) auth4xx++
		}
		return {
			total: errorLogs.length,
			server5xx,
			rate429,
			auth4xx,
		}
	}, [errorLogs])

	return (
		<PageShell width="full" className="min-w-0">
			<div className="flex flex-col gap-4 max-w-5xl">
				{/* Main Header & Dual Tab Switcher */}
				<div className="flex flex-col sm:flex-row sm:items-center justify-between gap-3 border-b border-border-subtle pb-4">
					<div>
						<h1 className="text-xl font-bold text-text-main flex items-center gap-2">
							<Icon name="receipt_long" size={22} className="text-primary" />
							Error &amp; Console Logs
						</h1>
						<p className="text-xs text-text-muted mt-0.5">System output and exception logs</p>
					</div>

					<SegmentedControl
						options={[
							{ value: "errors", label: `Error Records (${errorLogs.length})`, icon: "bug_report" },
							{ value: "console", label: `Live Console (${consoleLogs.length})`, icon: "terminal" },
						]}
						value={activeTab}
						onChange={setActiveTab}
						className="self-start sm:self-auto"
					/>
				</div>

				{/* TAB 1: ERROR RECORDS */}
				{activeTab === "errors" && (
					<div className="flex flex-col gap-3">
						{/* Quick Metrics */}
						<div className="grid grid-cols-2 sm:grid-cols-4 gap-2.5">
							<Card padding="xs" className="flex flex-col">
								<span className="text-[11px] text-text-muted uppercase font-medium tracking-wide">
									Total Errors
								</span>
								<span className="text-xl font-bold text-text-main font-mono mt-0.5">
									{errorMetrics.total}
								</span>
							</Card>
							<Card padding="xs" className="flex flex-col">
								<span className="text-[11px] text-danger uppercase font-medium tracking-wide">
									5xx Server
								</span>
								<span className="text-xl font-bold text-danger font-mono mt-0.5">
									{errorMetrics.server5xx}
								</span>
							</Card>
							<Card padding="xs" className="flex flex-col">
								<span className="text-[11px] text-warning uppercase font-medium tracking-wide">
									429 Rate Limits
								</span>
								<span className="text-xl font-bold text-warning font-mono mt-0.5">
									{errorMetrics.rate429}
								</span>
							</Card>
							<Card padding="xs" className="flex flex-col">
								<span className="text-[11px] text-primary uppercase font-medium tracking-wide">
									401/403 Auth
								</span>
								<span className="text-xl font-bold text-primary font-mono mt-0.5">
									{errorMetrics.auth4xx}
								</span>
							</Card>
						</div>

						{/* Standard 9Router Search & Filter Row */}
						<div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2.5">
							<div className="relative flex-1 sm:max-w-sm">
								<Icon
									name="search"
									size={18}
									className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-text-muted"
								/>
								<input
									type="text"
									value={errorSearch}
									onChange={(e) => setErrorSearch(e.target.value)}
									placeholder="Filter by message, model, or status..."
									className="w-full rounded-[10px] border border-border-subtle bg-surface-2 py-2 pl-9 pr-8 text-xs text-text-main placeholder-text-muted/60 transition-colors focus:border-brand-500/50 focus:outline-none focus:ring-1 focus:ring-brand-500/30 font-sans"
								/>
								{errorSearch && (
									<button
										type="button"
										onClick={() => setErrorSearch("")}
										className="absolute right-2.5 top-1/2 -translate-y-1/2 text-text-muted hover:text-text-main p-0.5"
									>
										<Icon name="close" size={15} />
									</button>
								)}
							</div>

							<div className="flex flex-wrap items-center gap-2">
								<SegmentedControl
									size="sm"
									options={[
										{ value: "all", label: `All (${errorLogs.length})` },
										{ value: "5xx", label: `5xx (${errorMetrics.server5xx})` },
										{ value: "429", label: `429 (${errorMetrics.rate429})` },
										{ value: "auth", label: `Auth (${errorMetrics.auth4xx})` },
									]}
									value={errorStatusFilter}
									onChange={setErrorStatusFilter}
								/>

								{errorLogs.length > 0 && (
									<>
										<Button
											size="sm"
											variant="outline"
											icon={errorCopiedId === "all-errors" ? "check" : "content_copy"}
											onClick={handleCopyAllErrors}
										>
											{errorCopiedId === "all-errors" ? "Copied" : "Copy"}
										</Button>
										<Button size="sm" variant="danger" icon="delete" onClick={handleClearErrors}>
											Clear
										</Button>
									</>
								)}
								<Button size="sm" variant="ghost" icon="refresh" onClick={fetchErrorLogs} title="Refresh" />
							</div>
						</div>

						{/* Error List */}
						<Card
							padding="none"
							className="divide-y divide-border-subtle max-h-[calc(100dvh-320px)] overflow-y-auto"
						>
							{errorsLoading ? (
								<div className="py-16 text-center text-xs text-text-muted">Loading recorded errors...</div>
							) : filteredErrorLogs.length === 0 ? (
								<div className="py-16 text-center text-xs text-text-muted">
									{errorLogs.length === 0 ? "No error records logged." : "No records match search."}
								</div>
							) : (
								filteredErrorLogs.map((log) => {
									const badgeInfo = getStatusBadge(log.statusCode)
									const isExpanded = expandedErrorIds.has(log.id)

									return (
										<div key={log.id} className="p-3.5 text-xs transition-colors hover:bg-surface-2/40">
											<div className="flex items-start justify-between gap-3">
												<div className="flex items-start gap-2.5 flex-1 min-w-0">
													<Badge variant={badgeInfo.variant} size="sm" className="mt-0.5 shrink-0 font-mono">
														{badgeInfo.label}
													</Badge>

													<div className="flex-1 min-w-0">
														<div className="flex flex-wrap items-center gap-2 text-[11px] text-text-muted font-mono">
															<span>{log.timestamp}</span>
															{(log.provider || log.model) && (
																<span className="text-primary font-semibold">
																	{log.provider ? `${log.provider}/` : ""}
																	{log.model || ""}
																</span>
															)}
														</div>
														<div className="mt-1 text-sm text-text-main font-medium break-words leading-relaxed font-sans">
															{log.errorMessage}
														</div>
													</div>
												</div>

												<div className="flex items-center gap-1 shrink-0">
													<button
														type="button"
														onClick={() =>
															copyText(
																`[${log.timestamp}] [${log.statusCode}] ${log.provider}/${log.model}: ${log.errorMessage}${
																	log.stack ? `\n\nStack:\n${log.stack}` : ""
																}`,
																log.id,
																setErrorCopiedId,
															)
														}
														className="p-1 rounded text-text-muted hover:text-text-main transition-colors"
														title="Copy error"
													>
														<Icon name={errorCopiedId === log.id ? "check" : "content_copy"} size={16} />
													</button>

													{log.hasPayload ? (
														<>
															<button
																type="button"
																onClick={() => togglePayloadExpand(log.id)}
																className={`px-2 py-1 rounded text-[11px] font-mono border transition-colors flex items-center gap-1 ${
																	expandedPayloadIds.has(log.id)
																		? "border-brand-500/50 bg-brand-500/10 text-text-main"
																		: "border-border-subtle text-text-muted hover:text-text-main"
																}`}
																title="Inspect debug payload"
															>
																<Icon name="code" size={14} />
																Payload
															</button>
															<button
																type="button"
																onClick={() => void handleDownloadPayload(log)}
																className="p-1 rounded text-text-muted hover:text-text-main transition-colors"
																title="Download payload JSON"
															>
																<Icon name="download" size={16} />
															</button>
														</>
													) : null}

													{log.stack && (
														<button
															type="button"
															onClick={() => toggleErrorExpand(log.id)}
															className="p-1 rounded text-text-muted hover:text-text-main transition-colors"
															title={isExpanded ? "Hide stack" : "View stack"}
														>
															<Icon name={isExpanded ? "expand_less" : "expand_more"} size={16} />
														</button>
													)}
												</div>
											</div>

											{isExpanded && log.stack && (
												<div className="mt-2.5 p-3 rounded-[var(--r-control)] bg-surface-2 text-text-main font-mono text-[11px] overflow-x-auto whitespace-pre-wrap border border-border-subtle">
													<div className="text-[10px] text-text-muted uppercase tracking-wider mb-1 font-sans font-semibold">
														Stack Trace
													</div>
													{log.stack}
												</div>
											)}

											{expandedPayloadIds.has(log.id) && (
												<div className="mt-2.5 p-3 rounded-[var(--r-control)] bg-surface-2 text-text-main font-mono text-[11px] border border-border-subtle space-y-2.5">
													{payloadCache[log.id]?.loading ? (
														<div className="text-text-muted py-2">Loading payload dump...</div>
													) : payloadCache[log.id]?.error ? (
														<div className="text-danger py-2">{payloadCache[log.id].error}</div>
													) : payloadCache[log.id]?.data ? (
														(() => {
															const p = payloadCache[log.id].data
															const diag = p.diagnostics || {}
															const msgs = diag.messages || {}
															const tools = diag.tools || {}
															const activeTabKey = payloadViewTab[log.id] || "diagnostics"
															const viewData =
																activeTabKey === "diagnostics"
																	? diag
																	: activeTabKey === "providerRequest"
																		? p.providerRequest
																		: activeTabKey === "clientRequest"
																			? (p.clientRequest ?? { omitted: true })
																			: activeTabKey === "headers"
																				? {
																						requestHeaders: p.requestHeaders,
																						responseHeaders: p.responseHeaders,
																					}
																				: p
															const viewJson = JSON.stringify(viewData ?? null, null, 2)
															return (
																<>
																	<div className="flex flex-wrap items-center justify-between gap-2">
																		<div className="flex flex-wrap items-center gap-1.5 text-[10px]">
																			{diag.providerUrl && (
																				<span className="px-1.5 py-0.5 rounded bg-surface-1 border border-border-subtle text-text-muted">
																					{diag.providerUrl}
																				</span>
																			)}
																			{msgs.count !== undefined && (
																				<span className="px-1.5 py-0.5 rounded bg-surface-1 border border-border-subtle text-text-muted">
																					msgs: {msgs.count} (last: {msgs.lastRole || "-"})
																				</span>
																			)}
																			{tools.count !== undefined && (
																				<span className="px-1.5 py-0.5 rounded bg-surface-1 border border-border-subtle text-text-muted">
																					tools: {tools.count}
																				</span>
																			)}
																			{Array.isArray(msgs.orphanToolResultIds) &&
																				msgs.orphanToolResultIds.length > 0 && (
																					<span className="px-1.5 py-0.5 rounded bg-danger/15 text-danger border border-danger/30">
																						orphan tool_results: {msgs.orphanToolResultIds.length}
																					</span>
																				)}
																			{Array.isArray(msgs.missingToolResultIds) &&
																				msgs.missingToolResultIds.length > 0 && (
																					<span className="px-1.5 py-0.5 rounded bg-warning/15 text-warning border border-warning/30">
																						missing tool_results: {msgs.missingToolResultIds.length}
																					</span>
																				)}
																			{msgs.emptyToolCallsCount > 0 && (
																				<span className="px-1.5 py-0.5 rounded bg-warning/15 text-warning border border-warning/30">
																					empty tool_calls[]: {msgs.emptyToolCallsCount}
																				</span>
																			)}
																		</div>
																		<div className="flex items-center gap-1.5">
																			<button
																				type="button"
																				onClick={() => copyText(viewJson, `payload-${log.id}`, setErrorCopiedId)}
																				className="px-2 py-0.5 rounded border border-border-subtle text-[10px] text-text-muted hover:text-text-main"
																			>
																				{errorCopiedId === `payload-${log.id}` ? "Copied" : "Copy JSON"}
																			</button>
																			<button
																				type="button"
																				onClick={() => void handleDownloadPayload(log)}
																				className="px-2 py-0.5 rounded border border-border-subtle text-[10px] text-text-muted hover:text-text-main"
																			>
																				Download .json
																			</button>
																		</div>
																	</div>

																	{p.dumpFile && (
																		<div className="flex items-center justify-between gap-2 px-2 py-1 rounded bg-surface-1 border border-border-subtle text-[10px] text-text-muted">
																			<span className="truncate">Dump: {p.dumpFile}</span>
																			<button
																				type="button"
																				onClick={() => copyText(p.dumpFile, `dump-${log.id}`, setErrorCopiedId)}
																				className="shrink-0 text-primary hover:underline"
																			>
																				{errorCopiedId === `dump-${log.id}` ? "Copied" : "Copy path"}
																			</button>
																		</div>
																	)}

																	<div className="flex flex-wrap items-center gap-1 border-b border-border-subtle pb-1.5">
																		{[
																			{ key: "diagnostics", label: "Diagnostics" },
																			{ key: "providerRequest", label: "Provider Request" },
																			{ key: "clientRequest", label: "Client Request" },
																			{ key: "headers", label: "Headers" },
																			{ key: "raw", label: "Raw JSON" },
																		].map((tab) => (
																			<button
																				key={tab.key}
																				type="button"
																				onClick={() =>
																					setPayloadViewTab((prev) => ({
																						...prev,
																						[log.id]: tab.key,
																					}))
																				}
																				className={`px-2 py-0.5 rounded text-[10px] font-sans transition-colors ${
																					activeTabKey === tab.key
																						? "bg-brand-500/15 text-text-main font-semibold"
																						: "text-text-muted hover:text-text-main"
																				}`}
																			>
																				{tab.label}
																			</button>
																		))}
																	</div>

																	<pre className="max-h-80 overflow-auto whitespace-pre-wrap break-words text-[11px] leading-relaxed select-text">
																		{viewJson}
																	</pre>
																</>
															)
														})()
													) : (
														<div className="text-text-muted py-2">No payload captured for this record.</div>
													)}
												</div>
											)}
										</div>
									)
								})
							)}
						</Card>
					</div>
				)}

				{/* TAB 2: LIVE CONSOLE STREAM (DESIGN IDENTICAL TO ERROR RECORDS) */}
				{activeTab === "console" && (
					<div className="flex flex-col gap-3">
						{/* Quick Metrics Bar (Identical layout to Error Records) */}
						<div className="grid grid-cols-2 sm:grid-cols-4 gap-2.5">
							<Card padding="xs" className="flex flex-col">
								<span className="text-[11px] text-text-muted uppercase font-medium tracking-wide">
									Total Lines
								</span>
								<span className="text-xl font-bold text-text-main font-mono mt-0.5">
									{consoleMetrics.total}
								</span>
							</Card>
							<Card padding="xs" className="flex flex-col">
								<span className="text-[11px] text-danger uppercase font-medium tracking-wide">Errors</span>
								<span className="text-xl font-bold text-danger font-mono mt-0.5">
									{consoleMetrics.errors}
								</span>
							</Card>
							<Card padding="xs" className="flex flex-col">
								<span className="text-[11px] text-warning uppercase font-medium tracking-wide">
									Warnings
								</span>
								<span className="text-xl font-bold text-warning font-mono mt-0.5">
									{consoleMetrics.warns}
								</span>
							</Card>
							<Card padding="xs" className="flex flex-col">
								<span className="text-[11px] text-primary uppercase font-medium tracking-wide">
									Stream Status
								</span>
								<div className="flex items-center gap-1.5 mt-1">
									<span className={`size-2 rounded-full ${consoleConnected ? "bg-success" : "bg-danger"}`} />
									<span className="text-sm font-bold text-text-main font-mono">
										{consoleConnected ? "Connected" : "Offline"}
									</span>
								</div>
							</Card>
						</div>

						{/* Standard Search & Filter Row (Identical layout to Error Records) */}
						<div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2.5">
							<div className="relative flex-1 sm:max-w-sm">
								<Icon
									name="search"
									size={18}
									className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-text-muted"
								/>
								<input
									type="text"
									value={consoleFilter}
									onChange={(e) => setConsoleFilter(e.target.value)}
									placeholder="Filter console by keyword or tag..."
									className="w-full rounded-[10px] border border-border-subtle bg-surface-2 py-2 pl-9 pr-8 text-xs text-text-main placeholder-text-muted/60 transition-colors focus:border-brand-500/50 focus:outline-none focus:ring-1 focus:ring-brand-500/30 font-sans"
								/>
								{consoleFilter && (
									<button
										type="button"
										onClick={() => setConsoleFilter("")}
										className="absolute right-2.5 top-1/2 -translate-y-1/2 text-text-muted hover:text-text-main p-0.5"
									>
										<Icon name="close" size={15} />
									</button>
								)}
							</div>

							<div className="flex flex-wrap items-center gap-2">
								<SegmentedControl
									size="sm"
									options={[
										{ value: "all", label: `All (${consoleLogs.length})` },
										{ value: "error", label: `Err (${consoleMetrics.errors})` },
										{ value: "warn", label: `Warn (${consoleMetrics.warns})` },
										{ value: "info", label: `Info (${consoleMetrics.info})` },
									]}
									value={consoleLevel}
									onChange={setConsoleLevel}
								/>

								<Button
									size="sm"
									variant={autoScroll ? "primary" : "outline"}
									onClick={() => setAutoScroll(!autoScroll)}
									icon={autoScroll ? "vertical_align_bottom" : "pause"}
								>
									{autoScroll ? "Auto-scroll" : "Paused"}
								</Button>

								{consoleLogs.length > 0 && (
									<>
										<Button
											size="sm"
											variant="outline"
											icon={consoleCopiedId === "all-console" ? "check" : "content_copy"}
											onClick={handleCopyAllConsole}
										>
											{consoleCopiedId === "all-console" ? "Copied" : "Copy"}
										</Button>
										<Button size="sm" variant="danger" icon="delete" onClick={handleClearConsole}>
											Clear
										</Button>
									</>
								)}
							</div>
						</div>

						{/* Provider filter. Only rendered once a request line exists, so a
                quiet server is not buried under an "All / System" pair. */}
						{consoleProviderGroups.some((group) => group.id !== SYSTEM_GROUP_ID) && (
							<div className="flex flex-wrap items-center gap-1.5">
								<span className="text-[11px] text-text-muted uppercase font-medium tracking-wide mr-1">
									Provider
								</span>
								<button
									type="button"
									onClick={() => setConsoleProvider(ALL_PROVIDERS)}
									aria-pressed={consoleProvider === ALL_PROVIDERS}
									className={`px-2 py-1 rounded-md border text-[11px] font-medium transition-colors ${
										consoleProvider === ALL_PROVIDERS
											? "border-brand-500/50 bg-brand-500/10 text-text-main"
											: "border-border-subtle bg-surface-2 text-text-muted hover:text-text-main"
									}`}
								>
									All <span className="tabular-nums opacity-70">{consoleLogs.length}</span>
								</button>
								{consoleProviderGroups.map((group) => {
									const selected = consoleProvider === group.id
									const problems = group.counts.error + group.counts.warn
									return (
										<button
											key={group.id}
											type="button"
											onClick={() => setConsoleProvider(group.id)}
											aria-pressed={selected}
											title={group.label}
											className={`flex items-center gap-1.5 px-2 py-1 rounded-md border text-[11px] font-medium transition-colors ${
												selected
													? "border-brand-500/50 bg-brand-500/10 text-text-main"
													: "border-border-subtle bg-surface-2 text-text-muted hover:text-text-main"
											}`}
										>
											<span
												className={`size-1.5 rounded-full shrink-0 ${
													group.counts.error > 0
														? "bg-danger"
														: group.counts.warn > 0
															? "bg-warning"
															: "bg-success"
												}`}
											/>
											<span className="truncate max-w-[150px]">{group.label}</span>
											<span className="tabular-nums opacity-70">{group.lines.length}</span>
											{problems > 0 && (
												<span
													className={`tabular-nums ${group.counts.error > 0 ? "text-danger" : "text-warning"}`}
												>
													{problems}
												</span>
											)}
										</button>
									)
								})}
							</div>
						)}

						{/* Console Log List (Identical Card style to Error Records) */}
						<Card
							padding="none"
							className="divide-y divide-border-subtle max-h-[calc(100dvh-320px)] overflow-y-auto"
						>
							<div ref={consoleRef}>
								{filteredConsoleItems.length === 0 ? (
									<div className="py-16 text-center text-xs text-text-muted">
										{consoleLogs.length === 0
											? "No console output recorded."
											: "No lines match search filter."}
									</div>
								) : (
									filteredConsoleItems.map((item) => (
										<div key={item.index} className="p-3 text-xs transition-colors hover:bg-surface-2/40">
											<div className="flex items-start justify-between gap-3">
												<div className="flex items-start gap-2.5 flex-1 min-w-0">
													<Badge variant={item.variant} size="sm" className="mt-0.5 shrink-0 font-mono">
														{item.tag}
													</Badge>

													<div className="flex-1 min-w-0">
														<div className="flex flex-wrap items-center gap-2 text-[11px] text-text-muted font-mono">
															<span>Line #{item.index + 1}</span>
															{item.timestamp && <span>{item.timestamp}</span>}
														</div>
														<div className="mt-1 font-mono text-xs text-text-main break-words whitespace-pre-wrap leading-relaxed select-text">
															{item.raw}
														</div>
													</div>
												</div>

												<div className="flex items-center gap-1 shrink-0">
													<button
														type="button"
														onClick={() => copyText(item.raw, `line-${item.index}`, setConsoleCopiedId)}
														className="p-1 rounded text-text-muted hover:text-text-main transition-colors"
														title="Copy line"
													>
														<Icon
															name={consoleCopiedId === `line-${item.index}` ? "check" : "content_copy"}
															size={16}
														/>
													</button>
												</div>
											</div>
										</div>
									))
								)}
							</div>
						</Card>
					</div>
				)}
			</div>
		</PageShell>
	)
}
