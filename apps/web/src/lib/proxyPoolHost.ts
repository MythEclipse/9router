import type {
	ProxyPoolDeps,
	StoredPool,
} from "9router-api/application/proxy-pools/manage-proxy-pools"
import { egressIpFrom } from "9router-api/domain/proxy-egress"
import {
	RELAY_PROBE_PATH,
	RELAY_PROBE_TARGET,
	relayProxied,
	usesRelay,
} from "9router-api/domain/proxy-pool"
import { fetch as undiciFetch } from "undici"
import { isSupportedProxyScheme } from "@/lib/network/outboundProxy"
import { testProxyUrl } from "@/lib/network/proxyTest"
import {
	createProxyPool as createPool,
	deleteProxyPool as deletePool,
	deleteProxyPools as deletePools,
	getProviderConnections,
	getProxyPoolById,
	getProxyPools,
	updateProxyPool as updatePool,
} from "@/models"

/**
 * The pool store, the connection store, and the two ways to probe an egress path.
 *
 * The relay probe lives here because it needs a transport: a deployed relay has no proxy
 * URL to dial, so proving it works means asking *it* to fetch something.
 */
const RELAY_TIMEOUT_MS = 10_000

interface RelayProbe {
	ok: boolean
	status: number
	statusText?: string
	elapsedMs: number
	error?: string
	egressIp?: string | null
	egressIpError?: string | null
}

/**
 * Ask the relay what address it egresses from.
 *
 * A relay that answers with the target's body has proven it proxied *something*, but not
 * that it proxied from the address the operator wanted. Asking it to fetch an IP-echo
 * endpoint answers that: the address in the reply is the relay deployment's own egress,
 * which is the address every relayed request will carry.
 *
 * A failure here is reported, never thrown: the relay already answered, so an unreachable
 * IP endpoint says the address is unknown, not that the relay is broken.
 */
async function relayEgressIp(
	relayUrl: string,
	signal: AbortSignal,
): Promise<{ ip: string | null; error: string | null }> {
	try {
		const res = await undiciFetch(relayUrl, {
			method: "GET",
			headers: { "x-relay-target": "https://httpbin.org", "x-relay-path": "/ip" },
			signal,
		})
		if (!res.ok) return { ip: null, error: `relay answered ${res.status} for the egress probe` }
		const ip = egressIpFrom(await res.text())
		return ip ? { ip, error: null } : { ip: null, error: "relay answered without an address" }
	} catch (error) {
		const reason = error instanceof Error && error.name === "AbortError" ? "timed out" : String(error)
		return { ip: null, error: reason }
	}
}

async function probeRelay(relayUrl: string): Promise<RelayProbe> {
	const controller = new AbortController()
	const startedAt = Date.now()
	const timer = setTimeout(() => controller.abort(), RELAY_TIMEOUT_MS)
	try {
		const res = await undiciFetch(relayUrl, {
			method: "GET",
			headers: { "x-relay-target": RELAY_PROBE_TARGET, "x-relay-path": RELAY_PROBE_PATH },
			signal: controller.signal,
		})
		const elapsedMs = Date.now() - startedAt
		if (!res.ok) {
			return { ok: false, status: res.status, statusText: res.statusText, elapsedMs }
		}
		// A 200 is not proof of a proxy: a deployment that was never compiled into a
		// function serves its own source with 200, and a captive portal serves a login
		// page. Only the probe target's own answer proves the hop happened.
		const proxied = relayProxied(await res.text())

		// The address the relay egresses from, asked through the same relay. Only
		// meaningful once the hop is proven, so it is skipped when it is not.
		let egress: { ip: string | null; error: string | null } = { ip: null, error: null }
		if (proxied) {
			const egressController = new AbortController()
			const egressTimer = setTimeout(() => egressController.abort(), RELAY_TIMEOUT_MS)
			try {
				egress = await relayEgressIp(relayUrl, egressController.signal)
			} finally {
				clearTimeout(egressTimer)
			}
		}

		return {
			ok: proxied,
			status: res.status,
			statusText: res.statusText,
			elapsedMs,
			egressIp: egress.ip,
			egressIpError: proxied ? egress.error : null,
			...(proxied ? {} : { error: "Relay answered without proxying the target" }),
		}
	} catch (error) {
		return {
			ok: false,
			status: 500,
			elapsedMs: Date.now() - startedAt,
			error:
				error instanceof Error && error.name === "AbortError"
					? "Relay test timed out"
					: error instanceof Error
						? error.message
						: String(error),
		}
	} finally {
		clearTimeout(timer)
	}
}

/**
 * The pool row, narrowed to the fields the use-case declares.
 *
 * The store's type is wider — it carries `testStatus`, timestamps, and columns these
 * selectors do not name — so the coercion happens once, here.
 */
function narrowPool(pool: Record<string, unknown>): StoredPool {
	return {
		id: String(pool.id),
		type: typeof pool.type === "string" ? pool.type : "http",
		proxyUrl: typeof pool.proxyUrl === "string" ? pool.proxyUrl : "",
		name: pool.name == null ? null : String(pool.name),
		noProxy: pool.noProxy == null ? null : String(pool.noProxy),
		isActive: pool.isActive === true,
		strictProxy: pool.strictProxy === true,
	}
}

export function createProxyPoolDeps(): ProxyPoolDeps {
	return {
		exists: async (id) => Boolean(await getProxyPoolById(id)),

		list: async (filter) => {
			const pools = await getProxyPools(filter)
			return pools.map(narrowPool)
		},

		findById: async (id) => {
			const pool = await getProxyPoolById(id)
			return pool ? narrowPool(pool) : null
		},

		create: async (input) => narrowPool(await createPool(input)),

		update: async (id, patch) => narrowPool(await updatePool(id, patch)),

		remove: async (id) => {
			await deletePool(id)
		},

		removeMany: async (ids) => {
			const removed = await deletePools(ids)
			return removed.map(narrowPool)
		},

		boundConnections: async () => await getProviderConnections(),

		supportedScheme: isSupportedProxyScheme,

		/**
		 * Probe the pool's own egress path, by the method its type dictates.
		 *
		 * A relay pool stores the deployment's URL rather than a proxy URL, so dialling it
		 * as an HTTP proxy would fail for every healthy relay.
		 */
		probe: async (pool) => {
			if (usesRelay(pool.type)) return probeRelay(pool.proxyUrl)
			const result = await testProxyUrl({ proxyUrl: pool.proxyUrl })
			return {
				ok: result?.ok === true,
				status: typeof result?.status === "number" ? result.status : null,
				statusText: result?.statusText ?? null,
				error: result?.error ?? null,
				elapsedMs: result?.elapsedMs ?? null,
				// The address the target saw. A pool that answers 200 from the host's own
				// address is not carrying traffic, and only this field shows that.
				egressIp: result?.egressIp ?? null,
				egressIpError: result?.egressIpError ?? null,
			}
		},
	}
}

/**
 * The pool store as `ConnectionHost.pools` wants it.
 *
 * The same object `createProxyPoolDeps` builds: the pool CRUD and the provider
 * create-path's `exists` check must not hold two views of the same table.
 */
export const proxyPoolHost = createProxyPoolDeps()
