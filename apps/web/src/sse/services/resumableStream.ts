import { createHash, randomBytes } from "node:crypto"
import { isIdempotencyKeyRefused, resolveIdempotencyKey } from "9router-api/domain/idempotency"
import {
	isAlwaysResumableStreamEnabled,
	STREAM_CLIENT_WRITE_TIMEOUT_MS,
	STREAM_DISCONNECT_GRACE_MS,
	STREAM_HEARTBEAT_INTERVAL_MS,
	STREAM_RESUME_MAX_BYTES_PER_SESSION,
	STREAM_RESUME_MAX_SESSIONS,
	STREAM_RESUME_TTL_MS,
} from "open-sse/config/runtimeConfig"
import { SSE_HEADERS_CORS, SSE_KEEPALIVE_COMMENT } from "open-sse/utils/sseConstants"

const encoder = new TextEncoder()
const decoder = new TextDecoder("utf-8", { fatal: false })
const HEARTBEAT_BYTES = encoder.encode(SSE_KEEPALIVE_COMMENT)
const RETRY_PRELUDE_BYTES = encoder.encode("retry: 2000\n\n")

export interface BufferedFrame {
	seq: number
	frameText: string
	byteLength: number
}

interface Subscriber {
	id: number
	enqueue: (bytes: Uint8Array) => void
	close: () => void
	cleanup: () => void
}

export interface ResumableStreamSession {
	id: string
	credentialHash: string
	idempotencyHash: string | null
	bodyFingerprint: string | null
	status: number
	headers: Headers
	emitEventIds: boolean
	frames: BufferedFrame[]
	bufferedBytes: number
	nextSeq: number
	evictedUpToSeq: number
	done: boolean
	aborted: boolean
	createdAt: number
	completedAt: number | null
	graceTimer: ReturnType<typeof setTimeout> | null
	ttlTimer: ReturnType<typeof setTimeout> | null
	upstreamAbort: () => void
	subscribers: Map<number, Subscriber>
	nextSubId: number
}

export interface StreamResumeStoreConfig {
	graceMs: number
	ttlMs: number
	maxSessions: number
	maxBytesPerSession: number
	heartbeatIntervalMs: number
	clientWriteTimeoutMs: number
}

function defaultStoreConfig(): StreamResumeStoreConfig {
	return {
		graceMs: STREAM_DISCONNECT_GRACE_MS,
		ttlMs: STREAM_RESUME_TTL_MS,
		maxSessions: STREAM_RESUME_MAX_SESSIONS,
		maxBytesPerSession: STREAM_RESUME_MAX_BYTES_PER_SESSION,
		heartbeatIntervalMs: STREAM_HEARTBEAT_INTERVAL_MS,
		clientWriteTimeoutMs: STREAM_CLIENT_WRITE_TIMEOUT_MS,
	}
}

function sha256(value: string): string {
	return createHash("sha256").update(value).digest("hex")
}

function readAuthTokenCookie(cookieHeader: string): string {
	if (!cookieHeader) return ""
	const match = cookieHeader.match(/(?:^|;\s*)auth_token=([^;]*)/)
	if (!match) return ""
	try {
		return decodeURIComponent(match[1])
	} catch {
		return match[1]
	}
}

/**
 * Derive an opaque per-caller credential hash so one tenant can never
 * resume, probe, or cancel another tenant's buffered stream.
 */
export function computeStreamCredentialHash(request: Request): string {
	const authorization = request.headers.get("authorization") ?? ""
	const apiKey = request.headers.get("x-api-key") ?? ""
	const googKey = request.headers.get("x-goog-api-key") ?? ""
	const authCookie = readAuthTokenCookie(request.headers.get("cookie") ?? "")
	if (!authorization && !apiKey && !googKey && !authCookie) {
		return sha256("local")
	}
	return sha256(`${authorization}\u0000${apiKey}\u0000${googKey}\u0000${authCookie}`)
}

function isTruthyHeader(value: string | null): boolean {
	if (!value) return false
	const normalized = value.trim().toLowerCase()
	return normalized === "1" || normalized === "true" || normalized === "yes" || normalized === "on"
}

/**
 * Parse a non-negative integer sequence cursor from Last-Event-ID or ?after=.
 */
export function parseStreamCursor(raw: string | null | undefined): number {
	if (!raw) return 0
	const trimmed = raw.trim()
	if (!/^\d+$/.test(trimmed)) return 0
	const parsed = Number.parseInt(trimmed, 10)
	return Number.isSafeInteger(parsed) && parsed >= 0 ? parsed : 0
}

function isCommentOnlyFrame(frameText: string): boolean {
	const lines = frameText.split("\n").filter((l) => l.length > 0)
	return lines.length > 0 && lines.every((l) => l.startsWith(":"))
}

function formatFrameWithId(frameText: string, seq: number, includeId: boolean): Uint8Array {
	if (!includeId) {
		return encoder.encode(`${frameText}\n\n`)
	}
	const withoutId = frameText
		.split("\n")
		.filter((line) => !line.startsWith("id:"))
		.join("\n")
	return encoder.encode(`id: ${seq}\n${withoutId}\n\n`)
}

function unrefTimer(timer: ReturnType<typeof setTimeout> | ReturnType<typeof setInterval>) {
	if (typeof timer === "object" && typeof timer.unref === "function") {
		timer.unref()
	}
}

export class StreamResumeStore {
	private sessions = new Map<string, ResumableStreamSession>()
	private idempotencyIndex = new Map<string, string>()
	private configProvider: () => StreamResumeStoreConfig

	constructor(configProvider: () => StreamResumeStoreConfig = defaultStoreConfig) {
		this.configProvider = configProvider
	}

	private get config(): StreamResumeStoreConfig {
		return this.configProvider()
	}

	get size(): number {
		return this.sessions.size
	}

	private deleteSession(session: ResumableStreamSession) {
		if (session.graceTimer) {
			clearTimeout(session.graceTimer)
			session.graceTimer = null
		}
		if (session.ttlTimer) {
			clearTimeout(session.ttlTimer)
			session.ttlTimer = null
		}
		this.sessions.delete(session.id)
		if (session.idempotencyHash) {
			const mapped = this.idempotencyIndex.get(session.idempotencyHash)
			if (mapped === session.id) {
				this.idempotencyIndex.delete(session.idempotencyHash)
			}
		}
	}

	private ensureCapacity(): boolean {
		const maxSessions = this.config.maxSessions
		if (this.sessions.size < maxSessions) return true

		// Evict oldest completed session first
		let oldestCompleted: ResumableStreamSession | null = null
		for (const session of this.sessions.values()) {
			if (session.done) {
				if (!oldestCompleted || (session.completedAt ?? 0) < (oldestCompleted.completedAt ?? 0)) {
					oldestCompleted = session
				}
			}
		}
		if (oldestCompleted) {
			for (const sub of [...oldestCompleted.subscribers.values()]) {
				sub.close()
			}
			this.deleteSession(oldestCompleted)
			return true
		}

		return false
	}

	createSession(params: {
		credentialHash: string
		idempotencyHash?: string | null
		bodyFingerprint?: string | null
		status: number
		headers: Headers
		emitEventIds: boolean
		upstreamAbort: () => void
	}): ResumableStreamSession | null {
		if (!this.ensureCapacity()) return null

		const session: ResumableStreamSession = {
			id: randomBytes(24).toString("hex"),
			credentialHash: params.credentialHash,
			idempotencyHash: params.idempotencyHash ?? null,
			bodyFingerprint: params.bodyFingerprint ?? null,
			status: params.status,
			headers: new Headers(params.headers),
			emitEventIds: params.emitEventIds,
			frames: [],
			bufferedBytes: 0,
			nextSeq: 1,
			evictedUpToSeq: 0,
			done: false,
			aborted: false,
			createdAt: Date.now(),
			completedAt: null,
			graceTimer: null,
			ttlTimer: null,
			upstreamAbort: params.upstreamAbort,
			subscribers: new Map(),
			nextSubId: 1,
		}

		this.sessions.set(session.id, session)
		if (session.idempotencyHash) {
			this.idempotencyIndex.set(session.idempotencyHash, session.id)
		}
		return session
	}

	getSession(id: string, credentialHash: string): ResumableStreamSession | null {
		const session = this.sessions.get(id)
		if (!session) return null
		if (session.credentialHash !== credentialHash) return null
		return session
	}

	findByIdempotencyHash(idempotencyHash: string): ResumableStreamSession | null {
		const id = this.idempotencyIndex.get(idempotencyHash)
		if (!id) return null
		return this.sessions.get(id) ?? null
	}

	pushFrame(session: ResumableStreamSession, rawFrame: string) {
		const frameText = rawFrame.trimEnd()
		if (!frameText) return

		// Pure comment frames (e.g. ": keepalive") are forwarded live without consuming seq/buffer
		if (isCommentOnlyFrame(frameText)) {
			const commentBytes = encoder.encode(`${frameText}\n\n`)
			for (const sub of [...session.subscribers.values()]) {
				sub.enqueue(commentBytes)
			}
			return
		}

		const seq = session.nextSeq++
		const byteLength = Buffer.byteLength(frameText, "utf8")
		const frame: BufferedFrame = { seq, frameText, byteLength }

		const maxBytes = this.config.maxBytesPerSession
		if (maxBytes > 0) {
			session.frames.push(frame)
			session.bufferedBytes += byteLength
			while (session.bufferedBytes > maxBytes && session.frames.length > 0) {
				const dropped = session.frames.shift()!
				session.bufferedBytes -= dropped.byteLength
				session.evictedUpToSeq = dropped.seq
			}
		}

		const wireBytes = formatFrameWithId(frameText, seq, session.emitEventIds)
		for (const sub of [...session.subscribers.values()]) {
			sub.enqueue(wireBytes)
		}
	}

	completeSession(session: ResumableStreamSession) {
		if (session.done) return
		session.done = true
		session.completedAt = Date.now()

		if (session.graceTimer) {
			clearTimeout(session.graceTimer)
			session.graceTimer = null
		}

		for (const sub of [...session.subscribers.values()]) {
			sub.close()
		}

		if (!session.ttlTimer) {
			session.ttlTimer = setTimeout(() => {
				this.deleteSession(session)
			}, this.config.ttlMs)
			unrefTimer(session.ttlTimer)
		}
	}

	abortSession(id: string, credentialHash: string): boolean {
		const session = this.getSession(id, credentialHash)
		if (!session) return false

		session.aborted = true
		try {
			session.upstreamAbort()
		} catch {
			/* ignore */
		}
		for (const sub of [...session.subscribers.values()]) {
			sub.close()
		}
		this.deleteSession(session)
		return true
	}

	private armGraceIfIdle(session: ResumableStreamSession) {
		if (session.done || session.aborted || session.subscribers.size > 0) return
		if (session.graceTimer) return

		const graceMs = this.config.graceMs
		if (graceMs <= 0) {
			session.aborted = true
			try {
				session.upstreamAbort()
			} catch {
				/* ignore */
			}
			this.completeSession(session)
			return
		}

		session.graceTimer = setTimeout(() => {
			session.graceTimer = null
			if (session.subscribers.size === 0 && !session.done) {
				session.aborted = true
				try {
					session.upstreamAbort()
				} catch {
					/* ignore */
				}
				this.completeSession(session)
			}
		}, graceMs)
		unrefTimer(session.graceTimer)
	}

	/**
	 * Attach a downstream SSE ReadableStream to `session`, replaying any
	 * buffered frames with `seq > afterSeq` and then streaming live frames.
	 */
	createSubscriberStream(
		session: ResumableStreamSession,
		options: { afterSeq?: number; signal?: AbortSignal | null; isResume?: boolean } = {},
	): ReadableStream<Uint8Array> {
		const afterSeq = options.afterSeq ?? 0
		const isResume = Boolean(options.isResume)
		const signal = options.signal ?? null
		const subId = session.nextSubId++

		// Replace any stale previous subscriber so half-open sockets do not linger
		if (isResume && session.subscribers.size > 0) {
			for (const prev of [...session.subscribers.values()]) {
				prev.close()
			}
		}

		if (session.graceTimer) {
			clearTimeout(session.graceTimer)
			session.graceTimer = null
		}

		const cfg = this.config
		let closed = false
		let lastEmitAt = Date.now()
		let backpressureSince: number | null = null
		let heartbeatTimer: ReturnType<typeof setInterval> | null = null

		const cleanup = () => {
			if (closed) return
			closed = true
			if (heartbeatTimer) {
				clearInterval(heartbeatTimer)
				heartbeatTimer = null
			}
			if (signal) {
				signal.removeEventListener("abort", onAbort)
			}
			session.subscribers.delete(subId)
			this.armGraceIfIdle(session)
		}

		const onAbort = () => {
			cleanup()
		}

		return new ReadableStream<Uint8Array>({
			start: (controller) => {
				const sub: Subscriber = {
					id: subId,
					enqueue: (bytes) => {
						if (closed) return
						try {
							controller.enqueue(bytes)
							lastEmitAt = Date.now()
							backpressureSince = null
						} catch {
							cleanup()
						}
					},
					close: () => {
						if (closed) return
						cleanup()
						try {
							controller.close()
						} catch {
							/* already closed */
						}
					},
					cleanup,
				}

				if (signal?.aborted) {
					cleanup()
					try {
						controller.close()
					} catch {
						/* already closed */
					}
					return
				}
				signal?.addEventListener("abort", onAbort, { once: true })

				if (isResume) {
					try {
						controller.enqueue(RETRY_PRELUDE_BYTES)
						lastEmitAt = Date.now()
					} catch {
						cleanup()
						return
					}
				}

				// Replay buffered frames newer than afterSeq
				for (const frame of session.frames) {
					if (frame.seq > afterSeq) {
						try {
							controller.enqueue(
								formatFrameWithId(frame.frameText, frame.seq, session.emitEventIds || isResume),
							)
							lastEmitAt = Date.now()
						} catch {
							cleanup()
							return
						}
					}
				}

				if (session.done) {
					closed = true
					if (signal) signal.removeEventListener("abort", onAbort)
					try {
						controller.close()
					} catch {
						/* already closed */
					}
					return
				}

				session.subscribers.set(subId, sub)

				if (cfg.heartbeatIntervalMs > 0) {
					const tickMs =
						cfg.heartbeatIntervalMs < 5000
							? cfg.heartbeatIntervalMs
							: Math.max(10, Math.min(cfg.heartbeatIntervalMs, 5000))
					heartbeatTimer = setInterval(() => {
						if (closed || session.done) {
							if (heartbeatTimer) {
								clearInterval(heartbeatTimer)
								heartbeatTimer = null
							}
							return
						}
						const desired = controller.desiredSize
						if (desired !== null && desired <= 0) {
							if (backpressureSince === null) backpressureSince = Date.now()
							if (
								cfg.clientWriteTimeoutMs > 0 &&
								Date.now() - backpressureSince >= cfg.clientWriteTimeoutMs
							) {
								sub.close()
							}
							return
						}
						backpressureSince = null
						if (Date.now() - lastEmitAt >= cfg.heartbeatIntervalMs) {
							sub.enqueue(HEARTBEAT_BYTES)
						}
					}, tickMs)
					unrefTimer(heartbeatTimer)
				}
			},
			cancel: () => {
				cleanup()
			},
		})
	}

	pumpUpstream(session: ResumableStreamSession, body: ReadableStream<Uint8Array>) {
		const reader = body.getReader()
		const streamDecoder = new TextDecoder("utf-8", { fatal: false })
		let buffer = ""

		const drainFrames = (flushAll = false) => {
			if (buffer.includes("\r")) buffer = buffer.replace(/\r\n/g, "\n")
			let idx = buffer.indexOf("\n\n")
			while (idx !== -1) {
				const frameText = buffer.slice(0, idx)
				buffer = buffer.slice(idx + 2)
				this.pushFrame(session, frameText)
				idx = buffer.indexOf("\n\n")
			}
			if (flushAll && buffer.trim()) {
				this.pushFrame(session, buffer)
				buffer = ""
			}
		}

		;(async () => {
			try {
				while (true) {
					const { done, value } = await reader.read()
					if (done) break
					buffer += streamDecoder.decode(value, { stream: true })
					drainFrames(false)
				}
				buffer += streamDecoder.decode()
				drainFrames(true)
			} catch {
				/* upstream errored or aborted */
			} finally {
				try {
					reader.releaseLock()
				} catch {
					/* already released */
				}
				this.completeSession(session)
			}
		})()
	}
}

const STORE_GLOBAL_KEY = "__ninerouterStreamResumeStore"

export function getStreamResumeStore(): StreamResumeStore {
	const g = globalThis as Record<string, unknown>
	if (!g[STORE_GLOBAL_KEY]) {
		g[STORE_GLOBAL_KEY] = new StreamResumeStore()
	}
	return g[STORE_GLOBAL_KEY] as StreamResumeStore
}

export function createSessionSubscriberResponse(
	session: ResumableStreamSession,
	afterSeq: number,
	signal: AbortSignal | null,
): Response {
	const store = getStreamResumeStore()
	const stream = store.createSubscriberStream(session, { afterSeq, signal, isResume: true })
	const headers = new Headers(SSE_HEADERS_CORS)
	headers.set("X-9Router-Stream-Id", session.id)
	headers.set("X-9Router-Stream-Resume", "resumed")
	return new Response(stream, { status: 200, headers })
}

function jsonError(status: number, message: string, type = "stream_resume_error") {
	return new Response(JSON.stringify({ error: { message, type } }), {
		status,
		headers: {
			"Content-Type": "application/json",
			"Access-Control-Allow-Origin": "*",
		},
	})
}

/**
 * Wrap a `/v1` streaming route so clients that opt in via
 * `X-9Router-Stream-Resume: 1` (or `Idempotency-Key`, or `STREAM_RESUME_ALWAYS=1`)
 * receive `X-9Router-Stream-Id` + `id: <seq>` frames and can reconnect via
 * `GET /v1/streams/:id` with `Last-Event-ID`.
 */
export async function withResumableStream(
	request: Request,
	handler: (signal: AbortSignal) => Promise<Response>,
): Promise<Response> {
	const explicitResume =
		isTruthyHeader(request.headers.get("x-9router-stream-resume")) || isAlwaysResumableStreamEnabled()
	const rawIdemKey = request.headers.get("idempotency-key")

	if (!explicitResume && rawIdemKey === null) {
		return handler(request.signal)
	}

	const credentialHash = computeStreamCredentialHash(request)
	const store = getStreamResumeStore()
	let idempotencyHash: string | null = null
	let bodyFingerprint: string | null = null

	if (rawIdemKey !== null) {
		const validated = resolveIdempotencyKey(rawIdemKey)
		if (isIdempotencyKeyRefused(validated)) {
			// Let withIdempotency return its standard 400 response
			return handler(request.signal)
		}
		try {
			const bodyText = await request.clone().text()
			bodyFingerprint = sha256(bodyText)
			idempotencyHash = sha256(
				`${credentialHash}\u0000${new URL(request.url).pathname}\u0000${validated.key}`,
			)
		} catch {
			// Unreadable body: fall through to handler
			return handler(request.signal)
		}

		const existing = store.findByIdempotencyHash(idempotencyHash)
		if (existing) {
			if (existing.bodyFingerprint !== bodyFingerprint) {
				return jsonError(
					409,
					"This Idempotency-Key was already used with a different request body",
					"idempotency_error",
				)
			}
			const afterSeq = parseStreamCursor(request.headers.get("last-event-id"))
			if (afterSeq > 0 && afterSeq < existing.evictedUpToSeq) {
				return jsonError(
					410,
					"Requested stream cursor was evicted from the replay buffer",
					"stream_buffer_evicted",
				)
			}
			return createSessionSubscriberResponse(existing, afterSeq, request.signal)
		}
	}

	const upstreamController = new AbortController()
	const onPreHeaderAbort = () => {
		upstreamController.abort(request.signal.reason || "client_closed")
	}

	// If the client disconnects before response headers are sent, they never
	// received X-9Router-Stream-Id, so abort upstream immediately (unless keyed).
	if (!idempotencyHash) {
		if (request.signal.aborted) {
			onPreHeaderAbort()
		} else {
			request.signal.addEventListener("abort", onPreHeaderAbort, { once: true })
		}
	}

	let response: Response
	try {
		response = await handler(upstreamController.signal)
	} finally {
		request.signal.removeEventListener("abort", onPreHeaderAbort)
	}

	const contentType = (response.headers.get("content-type") || "").toLowerCase()
	if (!response.ok || !contentType.includes("text/event-stream") || !response.body) {
		return response
	}

	const session = store.createSession({
		credentialHash,
		idempotencyHash,
		bodyFingerprint,
		status: response.status,
		headers: response.headers,
		emitEventIds: true,
		upstreamAbort: () => upstreamController.abort("client_disconnect_grace_expired"),
	})

	if (!session) {
		// Store at max capacity: fail open without buffering
		return response
	}

	store.pumpUpstream(session, response.body)

	const subscriberStream = store.createSubscriberStream(session, {
		afterSeq: 0,
		signal: request.signal,
		isResume: false,
	})

	const headers = new Headers(response.headers)
	headers.set("Cache-Control", "no-cache, no-transform")
	headers.set("X-Accel-Buffering", "no")
	headers.set("X-9Router-Stream-Id", session.id)
	headers.set("X-9Router-Stream-Resume", "active")
	headers.set("Access-Control-Expose-Headers", "X-9Router-Stream-Id, X-9Router-Stream-Resume")

	return new Response(subscriberStream, {
		status: response.status,
		statusText: response.statusText,
		headers,
	})
}
