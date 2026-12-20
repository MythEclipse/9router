import { Readable } from "node:stream"
import { normalizeConfigString as normalizeString } from "../../src/lib/network/normalizeConfigString.ts"
import {
	FETCH_MAX_CONNECTIONS_PER_ORIGIN,
	FRESH_RETRY_KEEPALIVE_TIMEOUT_MS,
	isFreshSocketReplayEnabled,
	MEMORY_CONFIG,
	NON_STALE_SOCKET_ERROR_CODES,
	resolveKeepAliveTimeouts,
	STALE_SOCKET_ERROR_CODES,
	STALE_SOCKET_ERROR_SUBSTRINGS,
} from "../config/runtimeConfig.ts"
import { applyClaudeCliVersion, ensureClaudeCliVersion } from "./claudeCliVersion.ts"
import { dbg } from "./debugLog.ts"

const CLAUDE_UA_PROBE = /claude-cli\/\d/
function hasClaudeCliHeader(headers: any): boolean {
	if (!headers) return false
	const values =
		headers instanceof Headers
			? [...headers.values()]
			: Array.isArray(headers)
				? headers.map((h: any) => h[1])
				: Object.values(headers)
	return values.some((v) => typeof v === "string" && CLAUDE_UA_PROBE.test(v))
}

/** scheme://host:port only — never credentials. */
function safeProxyHost(proxyUrl: any): string {
	try {
		const parsed = new URL(String(proxyUrl))
		return `${parsed.protocol}//${parsed.hostname}${parsed.port ? `:${parsed.port}` : ""}`
	} catch {
		return "unparseable-proxy-url"
	}
}

/** Destination host only, never the full URL (which may carry a query/path). */
function safeTargetHost(url: any): string {
	try {
		return new URL(typeof url === "string" ? url : url.toString()).host
	} catch {
		return "unparseable-url"
	}
}

// Bun's fetch ignores undici's `dispatcher`, so a ProxyAgent silently becomes
// a direct connection — the pool looks configured while every request actually
// spends the host's own IP. Bun has a native `proxy` option instead; pick the
// mechanism the running engine actually honours.
const isBunRuntime = typeof (globalThis as { Bun?: unknown }).Bun !== "undefined"

const originalFetch = globalThis.fetch
const proxyDispatchers = new Map()

// Direct egress fetches through the package's own undici so a request can carry
// the capped/handshake-safe dispatcher built below. Bun's fetch ignores undici
// dispatchers entirely (it uses its native `proxy` option), so there the global
// fetch stays in charge. Resolved lazily: a dynamic import keeps a test's
// `vi.doMock("undici")` effective.
type DirectDial = (url: string | URL, init?: RequestInit) => Promise<Response>

const importUndiciFetch: () => Promise<DirectDial> = async () =>
	(await import("undici")).fetch as unknown as DirectDial

// The undici dial, overridable by tests. A test cannot rely on
// vi.doMock("undici") reaching the dynamic import above, so it substitutes the
// dial instead and keeps the rest of the direct path under test.
let directDial: (() => Promise<DirectDial>) | null = null

/** Replaces the undici dial. Tests only; pass null to restore. */
export function setDirectDialForTests(fn: (() => Promise<DirectDial>) | null) {
	directDial = fn
}

async function directEgressFetch(url: string | URL, init?: RequestInit) {
	if (isBunRuntime) return originalFetch(url, init)
	// A test double captured at import means the caller mocked the transport. Dial
	// it instead of undici: otherwise the request leaves for the real network while
	// the test believes it is intercepted, and assertions see zero calls.
	if (!directDial && isTestDouble(originalFetch)) return originalFetch(url, init)
	const fetchFn = await (directDial ?? importUndiciFetch)()
	return fetchFn(url, init)
}

/** True for a vitest/jest spy or stub (they always carry a .mock recorder). */
function isTestDouble(fn: unknown): boolean {
	return typeof fn === "function" && (fn as { mock?: unknown }).mock !== undefined
}
const directDispatchers = new Map()

export function resetDirectDispatchersForTests() {
	directDispatchers.clear()
	proxyDispatchers.clear()
}

export function isStaleSocketError(error) {
	if (!error || error.name === "AbortError" || isTlsCertError(error)) return false
	const code = error?.cause?.code || error?.code || ""
	if (NON_STALE_SOCKET_ERROR_CODES.has(code)) return false
	if (STALE_SOCKET_ERROR_CODES.has(code)) return true
	const msg = `${error?.message || ""} ${error?.cause?.message || ""}`.toLowerCase()
	return STALE_SOCKET_ERROR_SUBSTRINGS.some((sub) => msg.includes(sub))
}

/**
 * Attach the egress dispatcher to a fetch init for whichever engine is running.
 *
 * The direct path needs the capped/DPI-safe agent too: undici's global agent keeps
 * sockets alive for 600s and sends Node's default ClientHello, which edge networks
 * silently drop. Bun ignores dispatchers entirely and uses its native `proxy`
 * option, so it only needs the proxy case.
 */
async function withProxy(
	init: RequestInit,
	proxyUrl: string | null,
	insecure = false,
	forceFreshSocket = false,
): Promise<RequestInit> {
	if (!proxyUrl) {
		if (isBunRuntime) return init
		const dispatcher = await getDispatcher(null, insecure, forceFreshSocket)
		return { ...init, dispatcher } as unknown as RequestInit
	}
	if (isBunRuntime) return { ...init, proxy: proxyUrl } as RequestInit
	const dispatcher = await getDispatcher(proxyUrl, insecure, forceFreshSocket)
	return { ...init, dispatcher } as unknown as RequestInit
}

// ─── TLS fingerprinting via got-scraping (browser-like JA3) ───────────────
// Disabled: not in use. Kept commented for future re-enable.
// Restore the original block to re-enable per-host JA3 spoofing.
/*
let _gotScraping = null;
let _gotScrapingChecked = false;
const _gotScrapingLoggedHosts = new Set();

async function getGotScraping() {
  if (_gotScrapingChecked) return _gotScraping;
  _gotScrapingChecked = true;
  try {
    const mod = await import("got-scraping");
    _gotScraping = typeof mod.gotScraping === "function" ? mod.gotScraping : null;
    if (_gotScraping) dbg("TLS", "got-scraping loaded (browser-like JA3 enabled)");
  } catch (e) {
    console.warn(`[ProxyFetch] got-scraping unavailable, falling back to native fetch: ${e.message}`);
    _gotScraping = null;
  }
  return _gotScraping;
}

async function gotScrapingFetch(url, options) {
  const gs = await getGotScraping();
  if (!gs) return null;

  const method = (options.method || "GET").toUpperCase();
  const headersInit = options.headers || {};
  const headers = headersInit instanceof Headers
    ? Object.fromEntries(headersInit.entries())
    : { ...headersInit };

  return new Promise((resolve, reject) => {
    let settled = false;
    const stream = gs.stream({
      url,
      method,
      headers,
      body: method === "GET" || method === "HEAD" ? undefined : options.body,
      throwHttpErrors: false,
      retry: { limit: 0 },
      timeout: { request: undefined },
      followRedirect: false,
      decompress: true,
    });

    if (options.signal) {
      const onAbort = () => { try { stream.destroy(new Error("aborted")); } catch { } };
      if (options.signal.aborted) onAbort();
      else options.signal.addEventListener("abort", onAbort, { once: true });
    }

    stream.once("response", (res) => {
      if (settled) return;
      settled = true;
      const resHeaders = new Headers();
      for (const [k, v] of Object.entries(res.headers || {})) {
        if (Array.isArray(v)) v.forEach((x) => resHeaders.append(k, String(x)));
        else if (v != null) resHeaders.set(k, String(v));
      }
      const body = Readable.toWeb(stream);
      resolve(new Response(body, { status: res.statusCode, statusText: res.statusMessage || "", headers: resHeaders }));
    });

    stream.once("error", (err) => {
      if (settled) return;
      settled = true;
      reject(err);
    });
  });
}

async function tryGotScrapingFetch(url, options) {
  try {
    const res = await gotScrapingFetch(url, options);
    if (res) {
      try {
        const host = new URL(typeof url === "string" ? url : url.toString()).hostname;
        if (!_gotScrapingLoggedHosts.has(host)) {
          _gotScrapingLoggedHosts.add(host);
          dbg("TLS", `using got-scraping for ${host}`);
        }
      } catch { }
    }
    return res;
  } catch (e) {
    console.warn(`[ProxyFetch] got-scraping request failed, fallback to native fetch: ${e.message}`);
    return null;
  }
}
*/

// DNS cache - use Map to avoid prototype pollution via malformed hostnames
const DNS_CACHE = new Map()
const TLS_CERT_ERRORS = new Set([
	"SELF_SIGNED_CERT_IN_CHAIN",
	"DEPTH_ZERO_SELF_SIGNED_CERT",
	"UNABLE_TO_VERIFY_LEAF_SIGNATURE",
	"UNABLE_TO_GET_ISSUER_CERT",
	"UNABLE_TO_GET_ISSUER_CERT_LOCALLY",
	"CERT_HAS_EXPIRED",
	"ERR_TLS_CERT_ALTNAME_INVALID",
])

function isTlsCertError(err) {
	const code = err?.cause?.code || err?.code
	return TLS_CERT_ERRORS.has(code)
}
const MITM_BYPASS_HOSTS = [
	"cloudcode-pa.googleapis.com",
	"daily-cloudcode-pa.googleapis.com",
	"api.individual.githubcopilot.com",
	"q.us-east-1.amazonaws.com",
	"codewhisperer.us-east-1.amazonaws.com",
	"api2.cursor.sh",
]
const GOOGLE_DNS_SERVERS = ["8.8.8.8", "8.8.4.4"]
const HTTPS_PORT = 443
const HTTP_SUCCESS_MIN = 200
const HTTP_SUCCESS_MAX = 300

const DNS_INFLIGHT = new Map<string, Promise<string | null>>()
let sharedResolve4: ((hostname: string) => Promise<string[]>) | null = null

async function getSharedResolve4() {
	if (sharedResolve4) return sharedResolve4
	const dns = await import("node:dns")
	const { promisify } = await import("node:util")
	const resolver = new dns.Resolver()
	resolver.setServers(GOOGLE_DNS_SERVERS)
	sharedResolve4 = promisify(resolver.resolve4.bind(resolver))
	return sharedResolve4
}

/**
 * Resolve real IP using Google DNS (bypass system DNS)
 */
async function resolveRealIP(hostname) {
	const cached = DNS_CACHE.get(hostname)
	if (cached && Date.now() < cached.expiry) return cached.ip

	const existing = DNS_INFLIGHT.get(hostname)
	if (existing) return existing

	const promise = (async () => {
		try {
			const resolve4 = await getSharedResolve4()
			const addresses = await resolve4(hostname)
			DNS_CACHE.set(hostname, { ip: addresses[0], expiry: Date.now() + MEMORY_CONFIG.dnsCacheTtlMs })
			return addresses[0]
		} catch (error) {
			console.warn(`[ProxyFetch] DNS resolve failed for ${hostname}:`, error.message)
			return null
		} finally {
			if (DNS_INFLIGHT.get(hostname) === promise) {
				DNS_INFLIGHT.delete(hostname)
			}
		}
	})()
	DNS_INFLIGHT.set(hostname, promise)
	return promise
}

/**
 * Check if request should bypass MITM DNS redirect
 */
function shouldBypassMitmDns(url) {
	try {
		const hostname = new URL(url).hostname
		return MITM_BYPASS_HOSTS.some((host) => hostname.includes(host))
	} catch {
		return false
	}
}

export function shouldBypassByNoProxy(targetUrl, noProxyValue) {
	const noProxy = normalizeString(noProxyValue)
	if (!noProxy) return false

	let hostname
	let port
	try {
		const parsed = new URL(targetUrl)
		hostname = parsed.hostname.toLowerCase()
		port = parsed.port || (parsed.protocol === "https:" ? "443" : "80")
	} catch {
		return false
	}
	const patterns = noProxy
		.split(",")
		.map((p) => p.trim().toLowerCase())
		.filter(Boolean)

	return patterns.some((rawPattern) => {
		if (rawPattern === "*") return true

		// `host:port` is standard NO_PROXY syntax; only bypass when the port matches.
		let pattern = rawPattern
		const portMatch = pattern.match(/^(.*):(\d+)$/)
		if (portMatch) {
			if (portMatch[2] !== port) return false
			pattern = portMatch[1]
		}

		// `*.example.com` is the most common way to write a suffix rule; treat it
		// exactly like the leading-dot form instead of requiring a literal `*` host.
		if (pattern.startsWith("*.")) pattern = pattern.slice(1)

		if (pattern.startsWith(".")) return hostname.endsWith(pattern) || hostname === pattern.slice(1)
		return hostname === pattern || hostname.endsWith(`.${pattern}`)
	})
}

/**
 * Get proxy URL from environment
 */
function getEnvProxyUrl(targetUrl) {
	const noProxy = process.env.NO_PROXY || process.env.no_proxy
	if (shouldBypassByNoProxy(targetUrl, noProxy)) return null

	let protocol
	try {
		protocol = new URL(targetUrl).protocol
	} catch {
		return null
	}

	if (protocol === "https:") {
		return (
			process.env.HTTPS_PROXY ||
			process.env.https_proxy ||
			process.env.ALL_PROXY ||
			process.env.all_proxy
		)
	}

	return (
		process.env.HTTP_PROXY || process.env.http_proxy || process.env.ALL_PROXY || process.env.all_proxy
	)
}

/**
 * Normalize proxy URL (allow host:port)
 */
function normalizeProxyUrl(proxyUrl) {
	const normalizedInput = normalizeString(proxyUrl)
	if (!normalizedInput) return null

	try {
		new URL(normalizedInput)
		return normalizedInput
	} catch {
		// Allow "127.0.0.1:7890" style values
		return `http://${normalizedInput}`
	}
}

function resolveConnectionProxyUrl(targetUrl, proxyOptions) {
	const enabled = proxyOptions?.enabled === true || proxyOptions?.connectionProxyEnabled === true
	if (!enabled) return null

	const proxyUrlRaw = normalizeString(proxyOptions?.url ?? proxyOptions?.connectionProxyUrl)
	if (!proxyUrlRaw) return null

	const noProxy = normalizeString(proxyOptions?.noProxy ?? proxyOptions?.connectionNoProxy)
	if (noProxy && shouldBypassByNoProxy(targetUrl, noProxy)) return null

	return normalizeProxyUrl(proxyUrlRaw)
}

// ISP DPI (VN → api.anthropic.com) RSTs Node's default TLS ClientHello curve
// list; a single curve rewrites the fingerprint enough to pass. Empirically:
// default agent = ECONNRESET 100%, X25519 = through 100%.
//
// X25519 must stay FIRST, but it cannot be the only offer: AWS OIDC
// (oidc.*.amazonaws.com — the Kiro Builder ID / IdC device flow) resets a
// ClientHello that advertises X25519 alone, which surfaces as "fetch failed"
// when adding a Kiro account. prime256v1 / secp384r1 keep the DPI-rewritten
// fingerprint while offering AWS a curve it accepts.
const TLS_ECDH_CURVE = process.env.NINEROUTER_TLS_ECDH_CURVE || "X25519:prime256v1:secp384r1"

// autoSelectFamilyAttemptTimeout = happy eyeballs (RFC 8305): race both address
// families, fall over in 250ms — replaces the old global ipv4first flag, which fixed
// one broken-family network by breaking the other (see claude-code#20240).
// requestTls must stay TLS-options-only (undici 8 rejects connect-level options there
// with UND_ERR_INVALID_ARG).
const EYEBALLS_CONNECT = { autoSelectFamily: true, autoSelectFamilyAttemptTimeout: 250 }

function buildConnectOptions(insecure: boolean) {
	return {
		...EYEBALLS_CONNECT,
		ecdhCurve: TLS_ECDH_CURVE,
		...(insecure ? { rejectUnauthorized: false } : {}),
	}
}

// Evict oldest entry if max size reached. The evicted dispatcher owns
// sockets/agents, so it must be closed or every eviction leaks them.
function evictOldest(cacheMap) {
	if (cacheMap.size >= MEMORY_CONFIG.proxyDispatchersMaxSize) {
		const oldestKey = cacheMap.keys().next().value
		const oldest = cacheMap.get(oldestKey)
		cacheMap.delete(oldestKey)
		try {
			oldest?.close?.()
		} catch {
			/* already closing */
		}
	}
}

async function getOrCreateDirectAgent(key, insecure, keepAliveTimeout, keepAliveMaxTimeout) {
	const cached = directDispatchers.get(key)
	if (cached) return cached
	const { Agent } = await import("undici")
	evictOldest(directDispatchers)
	const maxConnections =
		FETCH_MAX_CONNECTIONS_PER_ORIGIN > 0 ? FETCH_MAX_CONNECTIONS_PER_ORIGIN : null
	const agent = new Agent({
		connect: buildConnectOptions(insecure),
		keepAliveTimeout,
		keepAliveMaxTimeout,
		bodyTimeout: 0,
		connections: maxConnections,
	})
	directDispatchers.set(key, agent)
	return agent
}

/**
 * Shared direct dispatcher with capped keep-alive TTL. Prevents undici from
 * reusing idle sockets that upstream edges (NVIDIA NIM, Cloudflare) silently
 * dropped without sending a TCP RST.
 */
export function getDirectDispatcher(insecure = false) {
	const { keepAliveTimeout, keepAliveMaxTimeout } = resolveKeepAliveTimeouts()
	const key = `direct::${insecure ? "insecure" : "secure"}::${keepAliveTimeout}::${keepAliveMaxTimeout}`
	return getOrCreateDirectAgent(key, insecure, keepAliveTimeout, keepAliveMaxTimeout)
}

/**
 * No-keep-alive retry dispatcher (`keepAliveTimeout: 1ms`) — guarantees a fresh
 * TCP/TLS connection after a poisoned pooled socket or a connect timeout.
 */
export function getFreshRetryDispatcher(insecure = false) {
	const key = `fresh::${insecure ? "insecure" : "secure"}`
	return getOrCreateDirectAgent(
		key,
		insecure,
		FRESH_RETRY_KEEPALIVE_TIMEOUT_MS,
		FRESH_RETRY_KEEPALIVE_TIMEOUT_MS,
	)
}

/**
 * Create proxy or direct dispatcher lazily (undici-compatible).
 * Always returns a dispatcher — the direct path needs the custom Agent too,
 * otherwise the default global agent's ClientHello gets RST-ed by DPI.
 */
async function getDispatcher(proxyUrl, insecure = false, forceFreshSocket = false) {
	const normalized = normalizeProxyUrl(proxyUrl)
	if (!normalized) {
		return forceFreshSocket ? getFreshRetryDispatcher(insecure) : getDirectDispatcher(insecure)
	}

	const key = `${normalized}::${insecure ? "insecure" : "secure"}`
	if (!proxyDispatchers.has(key)) {
		evictOldest(proxyDispatchers)
		const { ProxyAgent } = await import("undici")
		const maxConnections =
			FETCH_MAX_CONNECTIONS_PER_ORIGIN > 0 ? FETCH_MAX_CONNECTIONS_PER_ORIGIN : null
		const dispatcher = new ProxyAgent({
			uri: normalized,
			connect: EYEBALLS_CONNECT,
			bodyTimeout: 0,
			connections: maxConnections,
			requestTls: {
				ecdhCurve: TLS_ECDH_CURVE,
				...(insecure ? { rejectUnauthorized: false } : {}),
			},
		})
		proxyDispatchers.set(key, dispatcher)
	}

	return proxyDispatchers.get(key)
}

/** Transport override for the direct (non-proxy) egress path. */
type DirectFetchFn = (url: string | URL, options: RequestInit) => Promise<Response>

function isBodyReplaySafe(body) {
	return !(body && typeof body.getReader === "function" && body.locked)
}

async function fetchWithTlsFallback(
	url,
	options,
	proxyUrl,
	directFetch: DirectFetchFn | null = null,
	forceFreshSocket = false,
) {
	try {
		// Protocol adapters may need Node's HTTP/1 transport on the direct path.
		// Keep proxy/no-proxy resolution and strict-proxy enforcement here.
		if (!proxyUrl && (directFetch || options.directFetch)) {
			return await (directFetch || options.directFetch)(url, { ...options, forceFreshSocket })
		}
		const init = await withProxy(options, proxyUrl, false, forceFreshSocket)
		return await (proxyUrl || isBunRuntime ? originalFetch(url, init) : directEgressFetch(url, init))
	} catch (err) {
		const isStrictSsl =
			options.strictTls === true || process.env.STRICT_SSL === "true" || process.env.STRICT_SSL === "1"
		if (!isStrictSsl && isTlsCertError(err)) {
			if (!isBodyReplaySafe(options.body)) {
				throw err
			}
			// ponytail: in-memory insecure agent fallback for self-signed MITM corporate/antivirus certs
			console.warn(
				`[ProxyFetch] TLS cert verification failed (${err.cause?.code || err.code}), retrying with insecure TLS: ${url}`,
			)
			const insecureInit = await withProxy(options, proxyUrl, true, forceFreshSocket)
			return await (proxyUrl || isBunRuntime
				? originalFetch(url, insecureInit)
				: directEgressFetch(url, insecureInit))
		}

		// Stale keep-alive recovery: a pooled socket died before returning headers. Replay
		// once on the fresh-socket dispatcher instead of waiting out the connect timeout.
		if (
			!proxyUrl &&
			!forceFreshSocket &&
			!options.directFetch &&
			!directFetch &&
			!options.signal?.aborted &&
			isBodyReplaySafe(options.body) &&
			isFreshSocketReplayEnabled() &&
			isStaleSocketError(err)
		) {
			dbg(
				"FETCH",
				`stale keep-alive socket (${err.cause?.code || err.code || err.message}), retrying on fresh socket: ${url}`,
			)
			return await fetchWithTlsFallback(url, options, proxyUrl, null, true)
		}
		throw err
	}
}

export function buildNodeIncomingResponse(res) {
	const headers = new Headers()
	for (const [key, value] of Object.entries(res.headers || {})) {
		if (Array.isArray(value)) {
			for (const item of value) headers.append(key, String(item))
		} else if (value !== undefined) {
			headers.set(key, String(value))
		}
	}
	const status = res.statusCode || 200
	const nullBody = status === 204 || status === 205 || status === 304
	return new Response(nullBody ? null : (Readable.toWeb(res) as unknown as BodyInit), {
		status,
		statusText: res.statusMessage || "",
		headers,
	})
}

/**
 * Create HTTPS request with manual socket connection (bypass DNS)
 */
export async function createBypassRequest(parsedUrl, realIP, options) {
	const signal = options?.signal
	if (signal?.aborted) {
		const err = new Error("The operation was aborted")
		err.name = "AbortError"
		throw err
	}

	const httpsModule = await import("node:https")
	const netModule = await import("node:net")
	// CJS modules expose exports via .default in ESM dynamic import context
	const https = httpsModule.default ?? httpsModule
	const net = netModule.default ?? netModule

	return new Promise((resolve, reject) => {
		const socket = new net.Socket()
		let req: ReturnType<typeof https.request> | null = null
		let settled = false

		const cleanup = () => {
			if (signal && onAbort) signal.removeEventListener("abort", onAbort)
		}

		const fail = (err: unknown) => {
			if (settled) return
			settled = true
			cleanup()
			try {
				req?.destroy()
			} catch {}
			try {
				socket.destroy()
			} catch {}
			reject(err)
		}

		const onAbort = () => {
			const err = new Error("The operation was aborted")
			err.name = "AbortError"
			fail(err)
		}
		if (signal) signal.addEventListener("abort", onAbort, { once: true })

		socket.connect(HTTPS_PORT, realIP, () => {
			if (settled) return
			const reqOptions = {
				socket,
				// SNI + cert hostname are validated against the hostname the caller
				// asked for, not the IP we connected to. This keeps the DNS-bypass
				// (avoiding /etc/hosts MITM) while still rejecting on-path attackers
				// that present a different cert. The MITM_BYPASS_HOSTS targets are
				// all public-CA-issued (Google / GitHub / AWS / Cursor) so default
				// verification works without any extra trust store.
				servername: parsedUrl.hostname,
				path: parsedUrl.pathname + parsedUrl.search,
				method: options.method || "POST",
				headers: {
					...options.headers,
					Host: parsedUrl.hostname,
				},
			}

			req = https.request(reqOptions, (res) => {
				if (settled) return
				settled = true
				cleanup()
				resolve(buildNodeIncomingResponse(res))
			})

			req.on("error", fail)
			if (options.body) {
				req.write(
					typeof options.body === "string" ||
						Buffer.isBuffer(options.body) ||
						options.body instanceof Uint8Array
						? options.body
						: JSON.stringify(options.body),
				)
			}
			req.end()
		})

		socket.on("error", fail)
	})
}

// OpenCode's free-tier gate answers 403 `FreeTierError` when the request
// exits from an IP it has flagged — the transport itself succeeded, so the
// proxy-failure fallback below never sees it and every retry keeps leaving
// through the same flagged proxy. Live measurement (#4983): identical body and
// headers in the same minute — flagged pool egress → 403 FreeTierError,
// direct egress → 200.
const FREE_TIER_ERROR_MARKER = "FreeTierError"

/** Rebuild a response whose body we buffered while inspecting it. */
function bufferedResponse(text, original) {
	const headers = new Headers(original.headers)
	// The body was decoded while reading, so upstream framing no longer applies.
	headers.delete("content-length")
	headers.delete("content-encoding")
	return new Response(text, { status: original.status, statusText: original.statusText, headers })
}

/**
 * After a proxied attempt, replay once on the direct egress when upstream
 * rejected the *proxy's IP* (403 FreeTierError). A body already consumed by
 * the first attempt cannot be resent, and strictProxy keeps its contract of
 * never leaving over another path — both return the rejection as-is.
 */
async function replayFreeTierRejectionDirect(url, options, proxied, _proxyUrl, directFetch) {
	if (proxied.status !== 403) return proxied
	let text
	try {
		text = await proxied.text()
	} catch {
		return proxied
	}
	if (!text.includes(FREE_TIER_ERROR_MARKER)) return bufferedResponse(text, proxied)
	if (options?.body && typeof options.body.getReader === "function" && options.body.locked) {
		return bufferedResponse(text, proxied)
	}
	console.warn(
		`[ProxyFetch] Proxy egress rejected by the OpenCode free-tier gate (403 FreeTierError); replaying direct: ${targetHost(url)}`,
	)
	try {
		return await (directFetch || originalFetch)(url, options)
	} catch (directError) {
		// The direct replay failed outright — surface the original rejection.
		console.warn(`[ProxyFetch] Direct replay failed: ${directError.message}`)
		return bufferedResponse(text, proxied)
	}
}

function targetHost(url) {
	try {
		return new URL(typeof url === "string" ? url : url.toString()).host
	} catch {
		return String(url)
	}
}

/**
 * Rewrite an upstream request into the relay's header contract.
 *
 * Client-side forwarding headers are dropped so the relay cannot echo our own
 * IP to the upstream gate.
 */
function buildRelayRequest(
	relayUrl: string,
	targetUrl: string,
	options: RequestInit,
): [string, RequestInit] {
	const parsed = new URL(targetUrl)
	const baseHeaders: Record<string, string> =
		options.headers instanceof Headers
			? Object.fromEntries(options.headers.entries())
			: ({ ...(options.headers || {}) } as Record<string, string>)
	const relayHeaders: Record<string, string> = {
		...baseHeaders,
		"x-relay-target": `${parsed.protocol}//${parsed.host}`,
		"x-relay-path": `${parsed.pathname}${parsed.search}`,
	}
	for (const key of Object.keys(relayHeaders)) {
		const lower = key.toLowerCase()
		if (lower.startsWith("x-forwarded-") || lower === "x-real-ip" || lower.startsWith("x-vercel-")) {
			delete relayHeaders[key]
		}
	}
	return [relayUrl, { ...options, headers: relayHeaders }]
}

export async function proxyAwareFetch(
	url: string | URL,
	options: RequestInit = {},
	proxyOptions = null,
	directFetch: DirectFetchFn | null = null,
) {
	// Keep the spoofed Claude Code version current (new models require a minimum CLI version).
	// Refresh in the background: the request uses the version already known, so an
	// unreachable npm registry can never add latency to the chat path.
	if (hasClaudeCliHeader(options?.headers)) {
		void ensureClaudeCliVersion(originalFetch)
		options = { ...options, headers: applyClaudeCliVersion(options.headers) }
	}
	const targetUrl = typeof url === "string" ? url : url.toString()

	const connectionProxyUrl = resolveConnectionProxyUrl(targetUrl, proxyOptions)
	const envProxyUrl = connectionProxyUrl ? null : normalizeProxyUrl(getEnvProxyUrl(targetUrl))
	const proxyUrl = connectionProxyUrl || envProxyUrl
	// A pooled keep-alive socket that the edge already dropped is worthless to a retry:
	// callers escalate to a fresh connection after a connect timeout or a 502.
	const forceFreshSocket =
		proxyOptions?.forceFreshSocket === true ||
		(options as { forceFreshSocket?: boolean })?.forceFreshSocket === true
	const proxyWasAssigned = !!(proxyOptions?.proxyPoolId || proxyOptions?.enabled)
	if (!proxyUrl && proxyOptions?.strictProxy === true && proxyWasAssigned) {
		throw new Error("[ProxyFetch] strictProxy requires an active proxy URL; none resolved")
	}

	const effectiveDirectFetch = (options as any)?.directFetch || directFetch
	// Protocol adapters that own their transport (wreq-js TLS impersonation)
	// cannot use an undici dispatcher: they must drive the proxy themselves.
	// Only adapters that declare `proxyCapable` opt in — any other adapter
	// ignores the proxy URL and would leave over the direct interface, so they
	// keep the undici path below.
	if (proxyUrl && effectiveDirectFetch?.proxyCapable === true) {
		try {
			const res = await effectiveDirectFetch(url, { ...options, proxyUrl, forceFreshSocket }, proxyUrl)
			// Reported only after the adapter that holds the tunnel returned.
			const via = res?.headers?.get?.("x-9r-proxy-via")
			dbg(
				"PROXY",
				`PROXY ROUTING VERIFIED | ${safeTargetHost(targetUrl)} | transport=adapter | proxy=${via || safeProxyHost(proxyUrl)} | status=${res?.status}`,
			)
			return res
		} catch (err: any) {
			if (proxyOptions?.strictProxy === true) {
				throw new Error(`[ProxyFetch] Proxy required but failed (strictProxy=true): ${err.message}`)
			}
			throw err
		}
	}

	// Relay lane. The Vercel deploy path parks its URL in vercelRelayUrl, while
	// Cloudflare/Deno/Netlify pools and the generic connection resolver fill
	// relayUrl. Reading only vercelRelayUrl silently ignored every non-Vercel
	// relay: the request fell through to a direct dial and hit the upstream gate
	// as if no relay had been configured at all.
	//
	// The relay hop is the request's route to the relay; it is not a substitute
	// for the egress proxy. Dialling the relay directly would spend the host's
	// own IP on behalf of a pool that exists to avoid exactly that, so the hop
	// rides the proxy when one is configured.
	const relayUrl =
		normalizeString(proxyOptions?.vercelRelayUrl) || normalizeString(proxyOptions?.relayUrl)
	if (relayUrl) {
		const [hopUrl, hopInit] = buildRelayRequest(relayUrl, targetUrl, options)
		// The relay hop is an application-level route to our own relay, not an upstream
		// edge dial: it keeps the plain global fetch even though the direct upstream path
		// now carries the capped/DPI-safe agent.
		if (!proxyUrl) return originalFetch(hopUrl, hopInit)
		const res = await originalFetch(
			hopUrl,
			await withProxy(hopInit, proxyUrl, false, forceFreshSocket),
		)
		if (res.status === 407) {
			throw new Error("HTTP 407 Proxy Authentication Required (credentials invalid or plan expired)")
		}
		return res
	}

	// MITM DNS bypass: for known MITM-intercepted hosts, resolve real IP to avoid DNS spoof
	if (shouldBypassMitmDns(targetUrl)) {
		if (proxyUrl) {
			// Proxy resolves DNS externally (not affected by /etc/hosts) - use proxy directly
			try {
				return await fetchWithTlsFallback(url, options, proxyUrl, directFetch)
			} catch (proxyError) {
				if (proxyOptions?.strictProxy === true) {
					throw new Error(
						`[ProxyFetch] Proxy required but failed (strictProxy=true): ${proxyError.message}`,
					)
				}
				console.warn(`[ProxyFetch] Proxy failed, falling back to direct bypass: ${proxyError.message}`)
			}
		}
		// No proxy - manually resolve real IP to bypass DNS spoof
		try {
			const parsedUrl = new URL(targetUrl)
			const realIP = await resolveRealIP(parsedUrl.hostname)
			if (realIP) return await createBypassRequest(parsedUrl, realIP, options)
		} catch (error) {
			console.warn(`[ProxyFetch] MITM bypass failed: ${error.message}`)
		}
	}

	if (proxyUrl) {
		try {
			const res = await originalFetch(
				url as string | URL,
				await withProxy(options, proxyUrl, false, forceFreshSocket),
			)
			if (res.status === 407) {
				throw new Error("HTTP 407 Proxy Authentication Required (credentials invalid or plan expired)")
			}
			// strictProxy never leaves the configured path — pass the rejection through.
			if (proxyOptions?.strictProxy === true) return res
			return await replayFreeTierRejectionDirect(url, options, res, proxyUrl, directFetch)
		} catch (proxyError) {
			// If a proxy was configured, never fall back to direct egress which leaks
			// the host's main IP. strictProxy names that contract in the message so a
			// caller can tell a refused proxy from an ordinary network failure.
			if (proxyOptions?.strictProxy === true) {
				throw new Error(
					`[ProxyFetch] Proxy required but failed (strictProxy=true): ${proxyError.message}; direct fallback blocked to protect main IP.`,
				)
			}
			throw new Error(
				`[ProxyFetch] Proxy required but failed (${proxyError.message}); direct fallback blocked to protect main IP.`,
			)
		}
	}

	// got-scraping disabled - use native fetch directly
	// (Re-enable per-host by wrapping with tryGotScrapingFetch when needed)
	if (directFetch) return directFetch(url, { ...options, forceFreshSocket } as RequestInit)
	return fetchWithTlsFallback(url, options, null, null, forceFreshSocket)
}

/**
 * Patched global fetch with env-proxy support and MITM DNS bypass
 */
async function patchedFetch(url, options = {}) {
	return proxyAwareFetch(url, options, null)
}

// Idempotency guard - only patch once to avoid wrapping multiple times.
// The cast is required off Next: `bun-types` types `globalThis.fetch` as
// `typeof fetch` plus a `preconnect` member, which this wrapper does not carry.
// Bun's own docs prescribe exactly this cast for the same reason.
if (globalThis.fetch !== patchedFetch) {
	globalThis.fetch = patchedFetch as typeof fetch
}

export default patchedFetch
