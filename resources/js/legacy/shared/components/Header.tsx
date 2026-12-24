"use client"

import Link from "next/link"
import { usePathname, useRouter } from "next/navigation"
import { useEffect, useMemo, useState } from "react"
import { translate } from "@/i18n/runtime"
import HeaderMenu from "@/shared/components/HeaderMenu"
import NotificationBell from "@/shared/components/NotificationBell"
import ProviderIcon from "@/shared/components/ProviderIcon"
import { APIKEY_PROVIDERS, OAUTH_PROVIDERS } from "@/shared/constants/config"
import { AI_PROVIDERS, MEDIA_PROVIDER_KINDS } from "@/shared/constants/providers"
import { getProviderIconSrc } from "@/shared/utils/providerIcon"
import { useHeaderSearchStore } from "@/store/headerSearchStore"
import Icon from "./Icon"

const getPageInfo = (pathname) => {
	if (!pathname) return { title: "", description: "", breadcrumbs: [] }

	const standalonePages = {
		"/security": { title: "Security", description: "Review security events", icon: "shield" },
		"/access-events": { title: "Access Events", description: "Review dashboard access", icon: "history" },
		"/diagnostics": {
			title: "Diagnostics",
			description: "Inspect latency and errors",
			icon: "stethoscope",
		},
		"/oauth": { title: "OAuth", description: "Manage OAuth provider tokens", icon: "passkey" },
		"/notifications": {
			title: "Notifications",
			description: "Manage notifications",
			icon: "notifications",
		},
		"/cloud": { title: "Cloud", description: "Cloud synchronization status", icon: "cloud" },
		"/tunnel": { title: "Tunnel", description: "Manage tunnel access", icon: "public" },
		"/headroom": { title: "Headroom", description: "Manage Headroom", icon: "compress" },
		"/pxpipe": { title: "Pxpipe", description: "Manage Pxpipe", icon: "image" },
		"/tray": { title: "Tray", description: "Desktop tray and autostart", icon: "desktop_windows" },
		"/pricing": { title: "Pricing", description: "View model pricing", icon: "sell" },
		"/provider-nodes": {
			title: "Provider Nodes",
			description: "Inspect configured provider nodes",
			icon: "account_tree",
		},
		"/dashboard-jobs": {
			title: "Dashboard Jobs",
			description: "Inspect scheduled dashboard jobs",
			icon: "schedule",
		},
		"/queue": { title: "Queue", description: "Inspect queued work", icon: "queue" },
		"/tags": { title: "Tags", description: "Manage tags", icon: "label" },
		"/backup": { title: "Backup", description: "Export and restore data", icon: "backup" },
		"/settings/history": {
			title: "Settings History",
			description: "Review settings changes",
			icon: "manage_history",
		},
	}
	if (standalonePages[pathname]) return { ...standalonePages[pathname], breadcrumbs: [] }

	// Media provider detail: /dashboard/media-providers/[kind]/[id]
	const mediaDetailMatch = pathname.match(/\/media-providers\/([^/]+)\/([^/]+)$/)
	if (mediaDetailMatch) {
		const kindId = mediaDetailMatch[1]
		const providerId = mediaDetailMatch[2]
		const kindConfig = MEDIA_PROVIDER_KINDS.find((k) => k.id === kindId)
		const provider = AI_PROVIDERS[providerId]
		return {
			title: provider?.name || providerId,
			description: "",
			breadcrumbs: [
				{ label: "Media Providers", href: `/dashboard/media-providers/${kindId}` },
				{ label: kindConfig?.label || kindId, href: `/dashboard/media-providers/${kindId}` },
				{ label: provider?.name || providerId, image: getProviderIconSrc(providerId) },
			],
		}
	}

	// Media provider kind: /dashboard/media-providers/[kind]
	const mediaKindMatch = pathname.match(/\/media-providers\/([^/]+)$/)
	if (mediaKindMatch) {
		const kindId = mediaKindMatch[1]
		if (kindId === "web") {
			return {
				title: "Web Fetch & Search",
				description: "Manage web search and fetch providers",
				icon: "travel_explore",
				breadcrumbs: [],
			}
		}
		const kindConfig = MEDIA_PROVIDER_KINDS.find((k) => k.id === kindId)
		return {
			title: kindConfig?.label || kindId,
			description: `Manage your ${kindConfig?.label || kindId} providers`,
			icon: kindConfig?.icon || "perm_media",
			breadcrumbs: [],
		}
	}

	// Provider detail page: /dashboard/providers/[id]
	const providerMatch = pathname.match(/\/providers\/([^/]+)$/)
	if (providerMatch) {
		const providerId = providerMatch[1]
		const providerInfo = OAUTH_PROVIDERS[providerId] || APIKEY_PROVIDERS[providerId]
		if (providerInfo) {
			return {
				title: providerInfo.name,
				description: "",
				breadcrumbs: [
					{ label: "Providers", href: "/dashboard/providers" },
					{
						label: providerInfo.name,
						image: getProviderIconSrc(providerInfo.id),
					},
				],
			}
		}
	}

	if (pathname.includes("/providers") && !pathname.includes("/media-providers"))
		return {
			title: "Providers",
			description: "Manage your AI provider connections",
			icon: "dns",
			breadcrumbs: [],
		}
	if (pathname.includes("/combos"))
		return {
			title: "Combos",
			description: "Model combos with fallback",
			icon: "layers",
			breadcrumbs: [],
		}
	if (pathname.includes("/usage"))
		return {
			title: "Usage & Analytics",
			description: "Monitor your API usage, token consumption, and request logs",
			icon: "bar_chart",
			breadcrumbs: [],
		}
	if (pathname.includes("/auth-files"))
		return {
			title: "Auth Files",
			description: "Map provider credentials stored in the local database",
			icon: "vpn_key",
			breadcrumbs: [],
		}
	if (pathname.includes("/quota"))
		return {
			title: "Quota Tracker",
			description: "Track and manage your API quota limits",
			icon: "data_usage",
			breadcrumbs: [],
		}
	if (pathname.includes("/mitm"))
		return {
			title: "MITM Proxy",
			description: "Intercept CLI tool traffic and route through 9Router",
			icon: "security",
			breadcrumbs: [],
		}
	if (pathname.includes("/token-saver"))
		return {
			title: "Token Saver",
			description: "Compress prompts and outputs to save tokens",
			icon: "savings",
			breadcrumbs: [],
		}
	if (pathname.includes("/cli-tools"))
		return {
			title: "CLI Tools",
			description: "Configure CLI tools",
			icon: "terminal",
			breadcrumbs: [],
		}
	if (pathname.includes("/proxy-pools"))
		return {
			title: "Proxy Pools",
			description: "Manage your proxy pool configurations",
			icon: "lan",
			breadcrumbs: [],
		}
	if (pathname.includes("/skills"))
		return {
			title: "Agent Skills",
			description: "Copy this link into your AI. No install needed.",
			icon: "extension",
			breadcrumbs: [],
		}
	if (pathname.includes("/endpoint"))
		return {
			title: "Endpoint",
			description: "API endpoint configuration",
			icon: "api",
			breadcrumbs: [],
		}
	if (pathname.includes("/profile"))
		return {
			title: "Settings",
			description: "9Router configuration and preferences",
			icon: "settings",
			breadcrumbs: [],
		}
	if (pathname.includes("/experiments"))
		return {
			title: "Experiment Features",
			description: "Experimental and advanced security toggles",
			icon: "science",
			breadcrumbs: [],
		}
	if (pathname.includes("/translator"))
		return {
			title: "Translator",
			description: "Debug translation flow between formats",
			icon: "translate",
			breadcrumbs: [],
		}

	if (pathname.includes("/console-log"))
		return {
			title: "Console Log",
			description: "Live server console output",
			icon: "monitor",
			breadcrumbs: [],
		}
	if (pathname.includes("/error-log"))
		return {
			title: "Error Log",
			description: "All captured system & provider errors",
			icon: "bug_report",
			breadcrumbs: [],
		}
	if (pathname === "/dashboard")
		return {
			title: "Endpoint",
			description: "API endpoint configuration",
			icon: "api",
			breadcrumbs: [],
		}
	return { title: "", description: "", breadcrumbs: [] }
}

interface HeaderProps {
	onMenuClick?(...args: unknown[]): unknown
	showMenuButton?: boolean
}

export default function Header({ onMenuClick, showMenuButton = true }: HeaderProps) {
	const pathname = usePathname()
	const router = useRouter()
	const [displayName, setDisplayName] = useState("")
	const [loginMethod, setLoginMethod] = useState("")
	const [_donateOpen, _setDonateOpen] = useState(false)

	// Memoize page info to prevent unnecessary recalculations
	const pageInfo = useMemo(() => getPageInfo(pathname), [pathname])
	const { title, description, icon, breadcrumbs } = pageInfo

	useEffect(() => {
		let cancelled = false

		async function loadAuthStatus() {
			try {
				const res = await fetch("/api/auth/status", { cache: "no-store" })
				if (!res.ok) return
				const data = await res.json()
				if (!cancelled) {
					setDisplayName(
						data?.displayName ||
							data?.samlName ||
							data?.samlEmail ||
							data?.oidcName ||
							data?.oidcEmail ||
							"",
					)
					setLoginMethod(data?.loginMethod || "")
				}
			} catch {
				if (!cancelled) {
					setDisplayName("")
					setLoginMethod("")
				}
			}
		}

		loadAuthStatus()
		return () => {
			cancelled = true
		}
	}, [])

	const handleLogout = async () => {
		try {
			const res = await fetch("/api/auth/logout", { method: "POST" })
			if (res.ok) {
				// replace() keeps the authenticated page out of history; refresh() makes
				// the layouts re-read /api/auth/status now that the cookie is gone.
				router.replace("/login")
				router.refresh()
			}
		} catch (err) {
			console.error("Failed to logout:", err)
		}
	}

	return (
		<header className="shrink-0 flex items-center justify-between gap-3 px-4 lg:px-8 pt-3 pb-2 border-b border-border-subtle bg-surface/60 backdrop-blur-xl lg:bg-transparent lg:backdrop-blur-none z-20">
			{/* Mobile menu button */}
			<div className="flex items-center gap-3 lg:hidden shrink-0">
				{showMenuButton && (
					<button
						onClick={onMenuClick}
						className="flex items-center justify-center p-1.5 rounded-[10px] text-text-main hover:text-primary hover:bg-surface-2 transition-colors"
					>
						<Icon name="menu" />
					</button>
				)}
			</div>

			{/* Page title with breadcrumbs */}
			<div className="flex flex-col min-w-0 flex-1">
				{breadcrumbs.length > 0 ? (
					<div className="flex items-center gap-1.5 sm:gap-2 min-w-0">
						{breadcrumbs.map((crumb, index) => (
							<div
								key={`${crumb.label}-${crumb.href || "current"}`}
								className={`items-center gap-1.5 sm:gap-2 min-w-0 ${
									index < breadcrumbs.length - 1 ? "hidden sm:flex shrink-0" : "flex flex-1"
								}`}
							>
								{index > 0 && (
									<Icon name="chevron_right" size={16} className="text-text-muted hidden sm:inline" />
								)}
								{crumb.href ? (
									<Link
										href={crumb.href}
										className="text-text-muted hover:text-primary transition-colors truncate"
									>
										{crumb.label}
									</Link>
								) : (
									<div className="flex items-center gap-1.5 sm:gap-2 min-w-0">
										{crumb.image && (
											<ProviderIcon
												src={crumb.image}
												alt={crumb.label}
												size={28}
												className="object-contain rounded max-w-[24px] max-h-[24px] sm:max-w-[28px] sm:max-h-[28px] shrink-0"
												fallbackText={crumb.label.slice(0, 2).toUpperCase()}
											/>
										)}
										<h1 className="text-base lg:text-2xl font-semibold text-text-main tracking-tight truncate">
											{translate(crumb.label)}
										</h1>
									</div>
								)}
							</div>
						))}
					</div>
				) : title ? (
					<div>
						<div className="flex items-center gap-2.5">
							{icon && (
								<div className="hidden sm:flex items-center justify-center size-8 rounded-[10px] bg-brand-500/10 border border-brand-500/20">
									<Icon name={icon} size={18} className="text-primary" />
								</div>
							)}
							<div className="min-w-0">
								<h1 className="text-base lg:text-2xl font-semibold tracking-tight truncate">
									{translate(title)}
								</h1>
								{description && (
									<p className="hidden lg:block text-sm text-text-muted truncate">
										{translate(description)}
									</p>
								)}
							</div>
						</div>
					</div>
				) : null}
			</div>

			{/* Right actions */}
			<div className="flex min-w-0 items-center gap-1">
				{displayName && (loginMethod === "OIDC" || loginMethod === "SAML") && (
					<div
						className="hidden sm:flex items-center min-w-0 max-w-[220px] px-3 py-1.5 rounded-full border border-border bg-surface/70 text-xs text-text-muted truncate"
						title={displayName}
					>
						<Icon name="person" size={14} className="mr-1.5 text-primary" />
						<span className="truncate">{displayName}</span>
						<span className="ml-2 shrink-0 rounded-full bg-primary/10 px-2 py-0.5 text-[10px] font-semibold uppercase tracking-wide text-primary">
							{loginMethod}
						</span>
					</div>
				)}
				<HeaderSearch />
				<a
					href="https://github.com/asepharyana/9router"
					target="_blank"
					rel="noopener noreferrer"
					className="flex items-center gap-2 px-3 py-1.5 rounded-[10px] text-xs font-medium text-text-muted hover:text-text-main hover:bg-surface-2 transition-all border border-border-subtle"
					title="GitHub Repository"
					aria-label="GitHub Repository"
				>
					<svg className="size-4 fill-current shrink-0" viewBox="0 0 24 24">
						<path d="M12 0C5.37 0 0 5.37 0 12c0 5.31 3.435 9.795 8.205 11.385.6.105.825-.255.825-.57 0-.285-.015-1.23-.015-2.235-3.015.555-3.795-.735-4.035-1.41-.135-.345-.72-1.41-1.23-1.695-.42-.225-1.02-.78-.015-.795.945-.015 1.62.87 1.845 1.23 1.08 1.815 2.805 1.305 3.495.99.105-.78.42-1.305.765-1.605-2.67-.3-5.46-1.335-5.46-5.925 0-1.305.465-2.385 1.23-3.225-.12-.3-.54-1.53.12-3.18 0 0 1.005-.315 3.3 1.23.96-.27 1.98-.405 3-.405s2.04.135 3 .405c2.295-1.56 3.3-1.23 3.3-1.23.66 1.65.24 2.88.12 3.18.765.84 1.23 1.905 1.23 3.225 0 4.605-2.805 5.625-5.475 5.925.435.375.81 1.095.81 2.22 0 1.605-.015 2.895-.015 3.3 0 .315.225.69.825.57A12.02 12.02 0 0024 12c0-6.63-5.37-12-12-12z" />
					</svg>
					<span className="whitespace-nowrap hidden sm:inline">Visit On GitHub</span>
				</a>
				<NotificationBell />
				<HeaderMenu onLogout={handleLogout} />
			</div>
		</header>
	)
}

function HeaderSearch() {
	const visible = useHeaderSearchStore((s) => s.visible)
	const query = useHeaderSearchStore((s) => s.query)
	const placeholder = useHeaderSearchStore((s) => s.placeholder)
	const setQuery = useHeaderSearchStore((s) => s.setQuery)

	if (!visible) return null

	return (
		<div className="relative min-w-0 w-[160px] sm:w-[220px]">
			<Icon
				name="search"
				size={16}
				className="absolute left-2 top-1/2 -translate-y-1/2 text-text-muted pointer-events-none"
			/>
			<input
				type="text"
				value={query}
				onChange={(e) => setQuery(e.target.value)}
				placeholder={placeholder}
				className="w-full h-8 pl-7 pr-7 rounded-lg border border-border bg-surface/60 text-sm focus:outline-none focus:border-primary/50 transition-colors"
			/>
			{query && (
				<button
					type="button"
					onClick={() => setQuery("")}
					className="absolute right-1 top-1/2 -translate-y-1/2 text-text-muted hover:text-text-main p-0.5 rounded"
					aria-label="Clear search"
				>
					<Icon name="close" size={16} />
				</button>
			)}
		</div>
	)
}
