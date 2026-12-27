export default function SidebarVersion({ props }: { props?: { version?: string } }) {
	const version = props?.version
	if (!version) return null

	return (
		<div className="px-3 pb-2 group-data-[collapsible=icon]:hidden">
			<span className="inline-flex items-center rounded-md border border-border/60 bg-muted/40 px-2 py-0.5 font-mono text-[11px] font-medium text-muted-foreground">
				v{version}
			</span>
		</div>
	)
}
