import { getSessionContext } from "@9router/auth/dashboardPermissions"
import { NextResponse } from "next/server"
import { createApiClient, sessionClaimsOf } from "@/lib/orpcClient"
import { getUseCases } from "@/lib/useCases"

export const dynamic = "force-dynamic"

async function client() {
	return createApiClient({
		session: sessionClaimsOf(await getSessionContext()),
		useCases: getUseCases(),
		headers: new Headers(),
	})
}

/**
 * CodeBuddy settings.
 *
 * CodeBuddy's `/model` picker does not read `/v1/models`; it renders the `models` array from a
 * product config file (the one `ACC_PRODUCT_CONFIG_PATH` names, or the `product.json` it ships
 * with). That file lists 22 fixed models whose Cost column is a `credits` string with no real
 * money behind it.
 *
 * This route writes this install's own catalogue into that array, with each entry's `credits`
 * carrying its actual rate from `@9router/pricing` — "FREE" when it bills nothing, otherwise
 * the $/1M input and output rates. The host bundle that does the writing is named in
 * `lib/cliToolRegistry.ts`, so this route and any other caller configure it identically.
 */
export async function GET() {
	const answer = await (await client()).cliTools.readSettings({ tool: "codebuddy" })
	return NextResponse.json(answer.body, { status: answer.status })
}

export async function POST(request: Request) {
	let body: unknown
	try {
		body = await request.json()
	} catch {
		return NextResponse.json({ error: "Invalid request body" }, { status: 400 })
	}
	const answer = await (await client()).cliTools.writeSettings({ tool: "codebuddy", body })
	return NextResponse.json(answer.body, { status: answer.status })
}

export async function DELETE() {
	const answer = await (await client()).cliTools.resetSettings({ tool: "codebuddy" })
	return NextResponse.json(answer.body, { status: answer.status })
}
