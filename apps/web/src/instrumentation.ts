export async function register() {
	if (process.env.NEXT_RUNTIME === "nodejs") {
		const { initConsoleLogCapture } = await import("@/lib/consoleLogBuffer")
		initConsoleLogCapture()

		// Server-only: lets capabilities.js read the synced catalog without pulling
		// node:fs into the dashboard's browser bundle.
		const { installCatalogSource } = await import("open-sse/providers/catalogOverride")
		await installCatalogSource()

		// Server-only, same reason: a provider that publishes its own model catalogue
		// (CodeBuddy's `product.json`) is the authority on its windows and output limits,
		// and capabilities.js cannot read that file from the browser bundle.
		const { installCodebuddyVendorSource } = await import(
			"open-sse/providers/codebuddyVendorOverride"
		)
		await installCodebuddyVendorSource()

		const { startModelCatalogSync } = await import("@/lib/modelCatalog/sync")
		startModelCatalogSync()
	}
}
