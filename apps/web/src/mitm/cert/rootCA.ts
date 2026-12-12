import fs from "node:fs"
import path from "node:path"
import forge from "node-forge"
import { MITM_DIR } from "../paths.ts"

const ROOT_CA_KEY_PATH = path.join(MITM_DIR, "rootCA.key")
const ROOT_CA_CERT_PATH = path.join(MITM_DIR, "rootCA.crt")
const SERVER_KEY_PATH = path.join(MITM_DIR, "server.key")
const SERVER_CERT_PATH = path.join(MITM_DIR, "server.crt")

/**
 * Check if cert file is expired or expiring within 30 days
 */
function isCertExpired(certPath) {
	try {
		const cert = forge.pki.certificateFromPem(fs.readFileSync(certPath, "utf8"))
		const expiryThreshold = new Date(Date.now() + 30 * 24 * 60 * 60 * 1000)
		return cert.validity.notAfter < expiryThreshold
	} catch {
		return true // treat unreadable cert as expired
	}
}

/**
 * Generate Root CA certificate (only once, auto-regenerate if expired)
 * This Root CA will sign all dynamic leaf certificates
 */
function generateRootCA() {
	const exists = fs.existsSync(ROOT_CA_KEY_PATH) && fs.existsSync(ROOT_CA_CERT_PATH)
	if (exists && !isCertExpired(ROOT_CA_CERT_PATH)) {
		console.log("✅ Root CA already exists")
		return { key: ROOT_CA_KEY_PATH, cert: ROOT_CA_CERT_PATH }
	}
	if (exists) {
		console.log("🔐 Root CA expired or expiring soon - regenerating...")
		try {
			fs.unlinkSync(ROOT_CA_KEY_PATH)
		} catch {
			/* ignore */
		}
		try {
			fs.unlinkSync(ROOT_CA_CERT_PATH)
		} catch {
			/* ignore */
		}
	}

	if (!fs.existsSync(MITM_DIR)) {
		fs.mkdirSync(MITM_DIR, { recursive: true })
	}

	console.log("🔐 Generating Root CA certificate...")

	// Generate RSA key pair
	const keys = forge.pki.rsa.generateKeyPair(2048)

	// Create Root CA certificate
	const cert = forge.pki.createCertificate()
	cert.publicKey = keys.publicKey
	cert.serialNumber = "01"
	cert.validity.notBefore = new Date()
	cert.validity.notAfter = new Date()
	cert.validity.notAfter.setFullYear(cert.validity.notBefore.getFullYear() + 10)

	const attrs = [
		{ name: "commonName", value: "9Router MITM Root CA" },
		{ name: "organizationName", value: "9Router" },
		{ name: "countryName", value: "US" },
	]

	cert.setSubject(attrs)
	cert.setIssuer(attrs) // Self-signed

	cert.setExtensions([
		{
			name: "basicConstraints",
			cA: true,
			critical: true,
		},
		{
			name: "keyUsage",
			keyCertSign: true,
			cRLSign: true,
			critical: true,
		},
		{
			name: "subjectKeyIdentifier",
		},
	])

	// Self-sign the certificate
	cert.sign(keys.privateKey, forge.md.sha256.create())

	// Save to disk
	const privateKeyPem = forge.pki.privateKeyToPem(keys.privateKey)
	const certPem = forge.pki.certificateToPem(cert)

	fs.writeFileSync(ROOT_CA_KEY_PATH, privateKeyPem)
	fs.writeFileSync(ROOT_CA_CERT_PATH, certPem)

	console.log("✅ Root CA generated successfully")
	return { key: ROOT_CA_KEY_PATH, cert: ROOT_CA_CERT_PATH }
}

/**
 * Load Root CA from disk
 */
function loadRootCA() {
	if (!fs.existsSync(ROOT_CA_KEY_PATH) || !fs.existsSync(ROOT_CA_CERT_PATH)) {
		throw new Error("Root CA not found. Generate it first.")
	}

	const keyPem = fs.readFileSync(ROOT_CA_KEY_PATH, "utf8")
	const certPem = fs.readFileSync(ROOT_CA_CERT_PATH, "utf8")

	return {
		key: forge.pki.privateKeyFromPem(keyPem),
		cert: forge.pki.certificateFromPem(certPem),
	}
}

/**
 * Generate leaf certificate for a specific domain, signed by Root CA
 */
function generateLeafCert(domain, rootCA) {
	// Generate key pair for leaf cert
	const keys = forge.pki.rsa.generateKeyPair(2048)

	// Create leaf certificate
	const cert = forge.pki.createCertificate()
	cert.publicKey = keys.publicKey
	cert.serialNumber = Math.floor(Math.random() * 1000000).toString()
	cert.validity.notBefore = new Date()
	cert.validity.notAfter = new Date()
	cert.validity.notAfter.setFullYear(cert.validity.notBefore.getFullYear() + 1)

	cert.setSubject([{ name: "commonName", value: domain }])

	cert.setIssuer(rootCA.cert.subject.attributes)

	cert.setExtensions([
		{
			name: "basicConstraints",
			cA: false,
		},
		{
			name: "keyUsage",
			digitalSignature: true,
			keyEncipherment: true,
		},
		{
			name: "extKeyUsage",
			serverAuth: true,
			clientAuth: true,
		},
		{
			name: "subjectAltName",
			altNames: [
				{ type: 2, value: domain }, // DNS
				{ type: 2, value: `*.${domain}` }, // Wildcard
			],
		},
	])

	// Sign with Root CA
	cert.sign(rootCA.key, forge.md.sha256.create())

	return {
		key: forge.pki.privateKeyToPem(keys.privateKey),
		cert: forge.pki.certificateToPem(cert),
	}
}

/** SANs the server certificate must carry, in a stable order for cache comparison. */
function serverCertHosts(hosts) {
	return [...new Set(hosts.filter(Boolean))].sort()
}

/** True when a cached server cert covers exactly `hosts` and is not near expiry. */
function isServerCertUsable(certPath, hosts) {
	try {
		const pem = fs.readFileSync(certPath, "utf8")
		const cert = forge.pki.certificateFromPem(pem)
		const expiryThreshold = new Date(Date.now() + 30 * 24 * 60 * 60 * 1000)
		if (cert.validity.notAfter < expiryThreshold) return false

		const san = cert.getExtension("subjectAltName")
		if (!san || !Array.isArray(san.altNames)) return false
		const covered = san.altNames
			.filter((a) => a.type === 2)
			.map((a) => a.value)
			.sort()
		const wanted = serverCertHosts(hosts)
		if (covered.length !== wanted.length) return false
		return covered.every((v, i) => v === wanted[i])
	} catch {
		return false
	}
}

/**
 * Server certificate for the TLS listener itself.
 *
 * Bun's `https.createServer` never invokes SNICallback (verified against Bun
 * 1.4.5: the callback count stays 0 and the handshake fails with
 * KEY_USAGE_BIT_INCORRECT), so the default certificate is the only one the
 * client ever sees. Handing it the Root CA cannot work: that cert is
 * keyCertSign/cRLSign only and every client rejects it as an end-entity cert.
 * This issues a real leaf carrying one SAN per intercepted host, cached on disk
 * and regenerated when the host set changes.
 */
function generateServerCert(hosts, rootCA) {
	const names = serverCertHosts(hosts)
	if (names.length === 0) throw new Error("No hosts supplied for MITM server certificate")

	const keys = forge.pki.rsa.generateKeyPair(2048)
	const cert = forge.pki.createCertificate()
	cert.publicKey = keys.publicKey
	cert.serialNumber = `01${Date.now().toString(16)}`
	cert.validity.notBefore = new Date(Date.now() - 60 * 1000)
	cert.validity.notAfter = new Date()
	cert.validity.notAfter.setFullYear(cert.validity.notBefore.getFullYear() + 1)

	cert.setSubject([{ name: "commonName", value: "9router-mitm" }])
	cert.setIssuer(rootCA.cert.subject.attributes)

	cert.setExtensions([
		{ name: "basicConstraints", cA: false, critical: true },
		{
			name: "keyUsage",
			digitalSignature: true,
			keyEncipherment: true,
			critical: true,
		},
		{ name: "extKeyUsage", serverAuth: true },
		{
			name: "subjectAltName",
			altNames: [...names.map((value) => ({ type: 2, value })), { type: 7, ip: "127.0.0.1" }],
		},
	])

	cert.sign(rootCA.key, forge.md.sha256.create())

	return {
		key: forge.pki.privateKeyToPem(keys.privateKey),
		cert: forge.pki.certificateToPem(cert),
	}
}

/**
 * Read the cached server cert, or issue and persist a new one when it is
 * missing, expiring, or does not cover `hosts`.
 *
 * The listener runs as root on Linux (port 443) but as the plain user on
 * Windows/Docker, so a cert cached by one can be read by the other while
 * neither can necessarily overwrite it. Persistence is best-effort: a failed
 * write still returns a usable in-memory cert for this run.
 */
function loadServerCert(hosts) {
	if (
		fs.existsSync(SERVER_KEY_PATH) &&
		fs.existsSync(SERVER_CERT_PATH) &&
		isServerCertUsable(SERVER_CERT_PATH, hosts)
	) {
		try {
			return {
				key: fs.readFileSync(SERVER_KEY_PATH, "utf8"),
				cert: fs.readFileSync(SERVER_CERT_PATH, "utf8"),
			}
		} catch (e) {
			// The listener is root on Linux and the plain user elsewhere, so a cert
			// written by one is not necessarily readable by the other. Fall through
			// and issue a fresh cert for this process rather than failing startup.
			console.warn(`[mitm] cached server cert unreadable (${e.message}); reissuing`)
		}
	}

	const rootCA = loadRootCA()
	const generated = generateServerCert(hosts, rootCA)
	try {
		if (!fs.existsSync(MITM_DIR)) fs.mkdirSync(MITM_DIR, { recursive: true })
		// 0600: this is the listener's private key, unlike the Root CA file it
		// must not be world-readable.
		fs.writeFileSync(SERVER_KEY_PATH, generated.key, { mode: 0o600 })
		fs.writeFileSync(SERVER_CERT_PATH, generated.cert)
	} catch (e) {
		console.warn(`[mitm] could not persist server cert: ${e.message}`)
	}
	return generated
}

export {
	generateLeafCert,
	generateRootCA,
	generateServerCert,
	isCertExpired,
	isServerCertUsable,
	loadRootCA,
	loadServerCert,
	ROOT_CA_CERT_PATH,
	ROOT_CA_KEY_PATH,
	SERVER_CERT_PATH,
	SERVER_KEY_PATH,
}
