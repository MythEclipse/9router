import { useEffect, useState } from "react"

interface VersionInfo {
	currentVersion?: string
	latestVersion?: string | null
	hasUpdate?: boolean
	releaseUrl?: string | null
	updateCommand?: string
}

export default function SidebarVersion({ props }: { props?: { version?: string } }) {
	const version = props?.version
	const [info, setInfo] = useState<VersionInfo | null>(null)
	const [open, setOpen] = useState(false)
	const [updating, setUpdating] = useState(false)
	const [copied, setCopied] = useState(false)
	const [statusMsg, setStatusMsg] = useState<string | null>(null)
	const [statusIsError, setStatusIsError] = useState(false)

	useEffect(() => {
		const controller = new AbortController()
		fetch("/api/version", { signal: controller.signal })
			.then((res) => (res.ok ? res.json() : null))
			.then((data: VersionInfo | null) => {
				if (data) setInfo(data)
			})
			.catch(() => {
				// Offline or aborted — keep showing current version silently.
			})
		return () => controller.abort()
	}, [])

	if (!version) return null

	const hasUpdate = Boolean(info?.hasUpdate && info?.latestVersion)
	const updateCommand = info?.updateCommand || "9router update"

	const handleCopy = async () => {
		try {
			await navigator.clipboard.writeText(updateCommand)
			setCopied(true)
			setTimeout(() => setCopied(false), 1800)
		} catch {
			// Ignore clipboard failures in restricted contexts.
		}
	}

	const handleUpdate = async () => {
		setUpdating(true)
		setStatusMsg(null)
		setStatusIsError(false)
		try {
			const res = await fetch("/api/version/update", {
				method: "POST",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({}),
			})
			const data = (await res.json().catch(() => ({}))) as {
				success?: boolean
				message?: string
			}
			if (res.ok && data.success) {
				setStatusMsg(data.message || "Update installed. Restarting...")
			} else {
				setStatusIsError(true)
				setStatusMsg(data.message || "Update failed")
			}
		} catch {
			setStatusIsError(true)
			setStatusMsg("Could not reach update endpoint")
		} finally {
			setUpdating(false)
		}
	}

	return (
		<div className="px-3 pb-2 group-data-[collapsible=icon]:hidden">
			<div className="flex flex-wrap items-center gap-1.5">
				<span className="inline-flex items-center rounded-md border border-border/60 bg-muted/40 px-2 py-0.5 font-mono text-[11px] font-medium text-muted-foreground">
					v{version}
				</span>
				{hasUpdate && info?.latestVersion && (
					<button
						type="button"
						onClick={() => setOpen((prev) => !prev)}
						className="inline-flex cursor-pointer items-center gap-1 rounded-md border border-amber-500/40 bg-amber-500/10 px-1.5 py-0.5 font-mono text-[10px] font-medium text-amber-600 transition-colors hover:bg-amber-500/20 dark:text-amber-400"
						title={`Update available: v${info.latestVersion}`}
					>
						<span>v{info.latestVersion}</span>
						<span aria-hidden="true">{open ? "▴" : "▾"}</span>
					</button>
				)}
			</div>

			{hasUpdate && open && info?.latestVersion && (
				<div className="mt-2 space-y-2 rounded-md border border-border/70 bg-muted/30 p-2 text-[11px]">
					<div className="flex items-center justify-between gap-2">
						<span className="font-medium text-foreground">Update available</span>
						{info.releaseUrl && (
							<a
								href={info.releaseUrl}
								target="_blank"
								rel="noreferrer"
								className="text-primary hover:underline"
							>
								Notes
							</a>
						)}
					</div>
					<div className="flex items-center justify-between gap-1 rounded border border-border/60 bg-background/60 px-1.5 py-1 font-mono text-[10px]">
						<span className="truncate">{updateCommand}</span>
						<button
							type="button"
							onClick={handleCopy}
							className="shrink-0 cursor-pointer text-muted-foreground hover:text-foreground"
						>
							{copied ? "Copied" : "Copy"}
						</button>
					</div>
					<button
						type="button"
						onClick={handleUpdate}
						disabled={updating}
						className="w-full cursor-pointer rounded-md bg-primary px-2 py-1 text-[11px] font-medium text-primary-foreground transition-opacity hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-60"
					>
						{updating ? "Updating..." : "Update & Restart"}
					</button>
					{statusMsg && (
						<p
							className={
								statusIsError
									? "text-[10px] text-red-500"
									: "text-[10px] text-emerald-600 dark:text-emerald-400"
							}
						>
							{statusMsg}
						</p>
					)}
				</div>
			)}
		</div>
	)
}
