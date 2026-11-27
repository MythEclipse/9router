/**
 * Build a Cloudflare Worker upload body by hand.
 *
 * The patched global `fetch` (undici) cannot serialize a native `FormData`: the body goes
 * out as `"[object FormData]"` with a `text/plain` Content-Type, and Cloudflare answers
 * every upload with 415. So the multipart payload is assembled here as a byte buffer with
 * an explicit boundary, and the caller sets Content-Type from the returned value.
 */
export function buildCloudflareWorkerUploadRequest({
	scriptName,
	scriptContent,
	bindings = [],
	metadata = {},
}: {
	scriptName: string
	scriptContent: string
	bindings?: unknown[]
	metadata?: Record<string, unknown>
}): { body: Uint8Array<ArrayBuffer>; contentType: string } {
	const boundary = `----9routerBoundary${Date.now()}${Math.random().toString(16).slice(2)}`
	const CRLF = "\r\n"

	const metaValue = JSON.stringify({
		main_module: scriptName,
		bindings,
		...metadata,
	})

	const parts: string[] = []

	parts.push(
		`--${boundary}${CRLF}`,
		`Content-Disposition: form-data; name="metadata"${CRLF}`,
		`Content-Type: application/json${CRLF}`,
		`${CRLF}`,
		`${metaValue}${CRLF}`,
	)

	parts.push(
		`--${boundary}${CRLF}`,
		`Content-Disposition: form-data; name="${scriptName}"; filename="${scriptName}"${CRLF}`,
		`Content-Type: application/javascript+module${CRLF}`,
		`${CRLF}`,
		`${scriptContent}${CRLF}`,
	)

	parts.push(`--${boundary}--${CRLF}`)

	// A plain Uint8Array rather than the Buffer it was built from: Node's Buffer type does
	// not satisfy the DOM `BodyInit` this fetch is typed against.
	return {
		body: new Uint8Array(new TextEncoder().encode(parts.join(""))),
		contentType: `multipart/form-data; boundary=${boundary}`,
	}
}
