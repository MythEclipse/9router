import { useEffect, useRef, useState } from "react"
import { Button, Card, ConfirmModal, PageShell } from "@/shared/components"
import { CONSOLE_LOG_CONFIG } from "@/shared/constants/config"
import { createResilientEventSource } from "@/shared/utils/resilientEventSource"
import { useNotificationStore } from "@/store/notificationStore"
import Icon from "@/shared/components/Icon"

function colorLine(line, index) {
	// Detect log level from tags like [LOG], [INFO], [WARN], [ERROR], [DEBUG]
	let levelColor = "text-text-main"
	if (line.includes("[ERROR]") || line.includes("✗")) levelColor = "text-danger"
	else if (line.includes("[WARN]")) levelColor = "text-warning"
	else if (line.includes("[INFO]") || line.includes("▶")) levelColor = "text-info"
	else if (line.includes("[DEBUG]")) levelColor = "text-text-muted"
	else if (line.includes("✓") || line.includes("done")) levelColor = "text-success"

	return (
		<div className="flex gap-2 hover:bg-surface-2 px-1 rounded">
			<span className="text-text-muted select-none shrink-0 w-8 text-right">{index + 1}</span>
			<span className={levelColor}>{line}</span>
		</div>
	)
}

export default function ConsoleLogClient() {
	const [logs, setLogs] = useState([])
	const [connected, setConnected] = useState(false)
	const [connecting, setConnecting] = useState(true)
	const [clearing, setClearing] = useState(false)
	const [confirmClear, setConfirmClear] = useState(false)
	const [pinnedToBottom, setPinnedToBottom] = useState(true)
	const logRef = useRef<HTMLDivElement | null>(null)
	const notify = useNotificationStore()

	const handleClear = async () => {
		setConfirmClear(false)
		setClearing(true)
		try {
			const res = await fetch("/api/translator/console-logs", { method: "DELETE" })
			if (!res.ok) {
				notify.error("Failed to clear console logs")
				return
			}
			setLogs([])
			notify.success("Console logs cleared")
		} catch (err) {
			console.error("Failed to clear console logs:", err)
			notify.error("Failed to clear console logs")
		} finally {
			setClearing(false)
		}
	}

	const handleScroll = () => {
		const el = logRef.current
		if (!el) return
		const distance = el.scrollHeight - el.scrollTop - el.clientHeight
		setPinnedToBottom(distance < 48)
	}

	const jumpToBottom = () => {
		const el = logRef.current
		if (!el) return
		el.scrollTop = el.scrollHeight
		setPinnedToBottom(true)
	}

	useEffect(() => {
		const handle = createResilientEventSource("/api/translator/console-logs/stream", {
			onStateChange: (isConnected) => {
				setConnecting(false)
				setConnected(isConnected)
			},
			onMessage: (e) => {
				let msg: { type?: string; logs?: string[]; line?: string; lines?: string[] }
				try {
					msg = JSON.parse(e.data)
				} catch {
					return
				}
				if (msg.type === "init" && Array.isArray(msg.logs)) {
					setLogs(msg.logs.slice(-CONSOLE_LOG_CONFIG.maxLines))
				} else if (msg.type === "line" && typeof msg.line === "string") {
					setLogs((prev) => {
						const next = [...prev, msg.line]
						return next.length > CONSOLE_LOG_CONFIG.maxLines
							? next.slice(-CONSOLE_LOG_CONFIG.maxLines)
							: next
					})
				} else if (msg.type === "lines" && Array.isArray(msg.lines)) {
					setLogs((prev) => {
						const next = [...prev, ...msg.lines]
						return next.length > CONSOLE_LOG_CONFIG.maxLines
							? next.slice(-CONSOLE_LOG_CONFIG.maxLines)
							: next
					})
				} else if (msg.type === "clear") {
					setLogs([])
				}
			},
		})

		return () => handle.close()
	}, [])

	// Auto-scroll to bottom only while the user is pinned near the bottom
	useEffect(() => {
		if (!pinnedToBottom || !logRef.current) return
		logRef.current.scrollTop = logRef.current.scrollHeight
	}, [logs, pinnedToBottom])

	return (
		<PageShell width="full" className="min-w-0">
			<Card>
				<div className="flex items-center justify-between px-4 pt-3 pb-2">
					<div className="flex items-center gap-2">
						<Icon name="receipt_long" size={18} className="text-text-muted" />
						<span className="text-sm font-medium text-text-main">Console Logs</span>
						<span className="text-xs text-text-muted">({logs.length} lines)</span>
					</div>
					<div className="flex items-center gap-2">
						{!pinnedToBottom && logs.length > 0 && (
							<Button size="sm" variant="ghost" icon="arrow_downward" onClick={jumpToBottom}>
								Bottom
							</Button>
						)}
						<span
							className={`text-xs px-2 py-0.5 rounded ${
								connecting
									? "bg-surface-2 text-text-muted"
									: connected
										? "bg-success/10 text-success"
										: "bg-danger/10 text-danger"
							}`}
						>
							{connecting ? "Connecting…" : connected ? "Connected" : "Disconnected"}
						</span>
						<Button
							size="sm"
							variant="outline"
							icon="delete"
							loading={clearing}
							disabled={logs.length === 0 || clearing}
							onClick={() => setConfirmClear(true)}
						>
							Clear
						</Button>
					</div>
				</div>
				<div
					ref={logRef}
					onScroll={handleScroll}
					className="rounded-b-lg border border-border-subtle p-3 font-mono text-xs h-[calc(100dvh-260px)] md:p-4 md:h-[calc(100dvh-220px)] overflow-y-auto bg-surface-2 text-text-main select-text custom-scrollbar"
				>
					{logs.length === 0 ? (
						<span className="text-text-muted">No console logs yet.</span>
					) : (
						<div className="space-y-0.5">
							{logs.map((line, i) => (
								<div key={i}>{colorLine(line, i)}</div>
							))}
						</div>
					)}
				</div>
			</Card>
			<ConfirmModal
				isOpen={confirmClear}
				onClose={() => setConfirmClear(false)}
				onConfirm={handleClear}
				title="Clear Console Logs"
				message="Clear all console stream logs?"
				confirmText="Clear"
				variant="danger"
				loading={clearing}
			/>
		</PageShell>
	)
}
