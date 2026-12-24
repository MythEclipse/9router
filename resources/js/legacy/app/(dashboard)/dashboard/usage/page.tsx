"use client"

import dynamic from "next/dynamic"
import { useSearchParams } from "next/navigation"
import { Suspense, useState } from "react"
import { CardSkeleton, SegmentedControl } from "@/shared/components"
import UsageStats from "@/shared/components/UsageStats"

// Only load secondary panels when their tab is selected.
const RequestLogger = dynamic(() => import("@/shared/components/RequestLogger"), {
	loading: CardSkeleton,
})
const ErrorClassificationTab = dynamic(() => import("./components/ErrorClassificationTab.tsx"), {
	loading: CardSkeleton,
})
const HealthTab = dynamic(() => import("./components/HealthTab.tsx"), { loading: CardSkeleton })
const ModelLeaderboardTab = dynamic(() => import("./components/ModelLeaderboardTab.tsx"), {
	loading: CardSkeleton,
})
const RequestDetailsTab = dynamic(() => import("./components/RequestDetailsTab.tsx"), {
	loading: CardSkeleton,
})
const TokenSavingsTab = dynamic(() => import("./components/TokenSavingsTab.tsx"), {
	loading: CardSkeleton,
})
const ConsoleLogClient = dynamic(() => import("../console-log/ConsoleLogClient.tsx"), {
	loading: CardSkeleton,
})

const PERIODS = [
	{ value: "today", label: "Today" },
	{ value: "24h", label: "24h" },
	{ value: "7d", label: "7D" },
	{ value: "30d", label: "30D" },
	{ value: "60d", label: "60D" },
	{ value: "all", label: "All" },
]

export default function UsagePage() {
	return (
		<Suspense fallback={<CardSkeleton />}>
			<UsageContent />
		</Suspense>
	)
}

function UsageContent() {
	const searchParams = useSearchParams()

	const [period, setPeriod] = useState("today")

	const tabFromUrl = searchParams.get("tab")
	const activeTab =
		tabFromUrl &&
		["overview", "logs", "console", "details", "errors", "leaderboard", "savings", "health"].includes(tabFromUrl)
			? tabFromUrl
			: "overview"

	const handleTabChange = (value) => {
		if (value === activeTab) return
		const params = new URLSearchParams(searchParams)
		params.set("tab", value)
		// Tabs are client state: sync the URL without requesting a new RSC payload.
		window.history.pushState(null, "", `?${params.toString()}${window.location.hash}`)
	}

	return (
		<div className="flex min-w-0 flex-col gap-6 px-1 sm:px-0">
			{/* Tabs + period selector on same row */}
			<div className="flex flex-col flex-wrap gap-2 sm:flex-row sm:items-center sm:justify-between">
				<SegmentedControl
					options={[
						{ value: "overview", label: "Overview" },
						{ value: "details", label: "Details" },
						{ value: "errors", label: "Errors" },
						{ value: "leaderboard", label: "Leaderboard" },
						{ value: "savings", label: "Savings" },
						{ value: "health", label: "Health" },
						{ value: "console", label: "Console Log" },
					]}
					value={activeTab}
					onChange={handleTabChange}
					className="w-full sm:w-auto"
				/>
				{(activeTab === "overview" ||
					activeTab === "errors" ||
					activeTab === "leaderboard" ||
					activeTab === "savings" ||
					activeTab === "health") && (
					<SegmentedControl
						options={PERIODS}
						value={period}
						onChange={setPeriod}
						size="sm"
						className="w-full sm:w-auto"
					/>
				)}
			</div>

			{activeTab === "overview" && (
				<Suspense fallback={<CardSkeleton />}>
					<UsageStats period={period} setPeriod={setPeriod} hidePeriodSelector />
				</Suspense>
			)}
			{activeTab === "logs" && <RequestLogger />}
			{activeTab === "details" && <RequestDetailsTab />}
			{activeTab === "errors" && <ErrorClassificationTab period={period} />}
			{activeTab === "leaderboard" && <ModelLeaderboardTab period={period} />}
			{activeTab === "savings" && <TokenSavingsTab period={period} />}
			{activeTab === "health" && <HealthTab period={period} />}
			{activeTab === "console" && <ConsoleLogClient />}
		</div>
	)
}
