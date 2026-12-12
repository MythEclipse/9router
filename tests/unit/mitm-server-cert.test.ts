import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { describe, expect, it, vi } from "vitest"

const HOSTS = [
	"daily-cloudcode-pa.googleapis.com",
	"cloudcode-pa.googleapis.com",
	"api.individual.githubcopilot.com",
	"q.us-east-1.amazonaws.com",
	"codewhisperer.us-east-1.amazonaws.com",
	"runtime.us-east-1.kiro.dev",
	"api2.cursor.sh",
]

async function loadCertModule(dataDir) {
	const oldDataDir = process.env.DATA_DIR
	process.env.DATA_DIR = dataDir
	vi.resetModules()
	try {
		return await import("../../apps/web/src/mitm/cert/rootCA.ts")
	} finally {
		if (oldDataDir === undefined) delete process.env.DATA_DIR
		else process.env.DATA_DIR = oldDataDir
	}
}

function newDataDir() {
	return fs.mkdtempSync(path.join(os.tmpdir(), "9router-mitm-leaf-"))
}

describe("MITM server certificate", () => {
	it("issues a real leaf, not the Root CA, as the listener certificate", async () => {
		const dataDir = newDataDir()
		const mod = await loadCertModule(dataDir)
		mod.generateRootCA()

		const server = mod.loadServerCert(HOSTS)
		const rootPem = fs.readFileSync(path.join(dataDir, "mitm", "rootCA.crt"), "utf8")

		// The defect: the Root CA was handed to https.createServer, so every
		// client rejected it as an end-entity cert (KEY_USAGE_BIT_INCORRECT).
		expect(server.cert).not.toBe(rootPem)

		// A leaf is issued by the Root CA, not self-signed like it.
		const { default: forge } = await import("node-forge")
		const leaf = forge.pki.certificateFromPem(server.cert)
		const root = forge.pki.certificateFromPem(rootPem)
		expect(leaf.issuer.attributes).toEqual(root.subject.attributes)
		expect(leaf.subject.attributes).not.toEqual(root.subject.attributes)

		// keyCertSign is what made the Root CA unusable as a server cert; a leaf
		// signs nothing and must present digitalSignature + serverAuth instead.
		const keyUsage = leaf.getExtension("keyUsage")
		expect(keyUsage.keyCertSign).toBeFalsy()
		expect(keyUsage.digitalSignature).toBe(true)
		expect(leaf.getExtension("extKeyUsage").serverAuth).toBe(true)
	})

	it("carries one SAN per intercepted host plus loopback", async () => {
		const dataDir = newDataDir()
		const mod = await loadCertModule(dataDir)
		mod.generateRootCA()

		const { cert } = mod.loadServerCert(HOSTS)
		const { default: forge } = await import("node-forge")
		const leaf = forge.pki.certificateFromPem(cert)
		const san = leaf.getExtension("subjectAltName")

		const dnsNames = san.altNames.filter((a) => a.type === 2).map((a) => a.value)
		// forge returns an iPAddress SAN as its four raw octets, not dotted text.
		const ips = san.altNames
			.filter((a) => a.type === 7)
			.map((a) => Array.from(a.value, (c) => c.charCodeAt(0)).join("."))

		// Bun never calls SNICallback on https.createServer, so the default cert
		// is the only one a client sees: every host must be in it, or that host
		// gets a name-mismatch instead of the MITM response.
		for (const host of HOSTS) expect(dnsNames).toContain(host)
		expect(ips).toContain("127.0.0.1")
	})

	it("reuses the cached cert and reissues only when the host set changes", async () => {
		const dataDir = newDataDir()
		const mod = await loadCertModule(dataDir)
		mod.generateRootCA()

		const first = mod.loadServerCert(HOSTS)
		const again = mod.loadServerCert(HOSTS)
		expect(again.key).toBe(first.key)

		const widened = mod.loadServerCert([...HOSTS, "extra.example.com"])
		expect(widened.key).not.toBe(first.key)

		// Shrinking must also reissue: a stale superset would keep vouching for a
		// host that is no longer intercepted.
		const shrunk = mod.loadServerCert(HOSTS)
		expect(shrunk.key).not.toBe(widened.key)
	})

	it("writes the listener key unreadable to other users", async () => {
		const dataDir = newDataDir()
		const mod = await loadCertModule(dataDir)
		mod.generateRootCA()
		mod.loadServerCert(HOSTS)

		const keyPath = path.join(dataDir, "mitm", "server.key")
		const mode = fs.statSync(keyPath).mode & 0o777
		expect(mode).toBe(0o600)
	})

	it("rejects an empty host list instead of issuing a cert that matches nothing", async () => {
		const dataDir = newDataDir()
		const mod = await loadCertModule(dataDir)
		mod.generateRootCA()

		expect(() => mod.loadServerCert([])).toThrow(/No hosts supplied/)
	})
})

describe("MITM server certificate resilience", () => {
	it("reissues when the cached key is unreadable by this user", async () => {
		// The listener is root on Linux (:443) and the plain user on Windows/Docker.
		// A cert written by root with 0600 must not brick the other path.
		if (process.getuid?.() === 0) return
		const dataDir = newDataDir()
		const mod = await loadCertModule(dataDir)
		mod.generateRootCA()

		const first = mod.loadServerCert(HOSTS)
		const keyPath = path.join(dataDir, "mitm", "server.key")
		fs.chmodSync(keyPath, 0o000)

		try {
			const reissued = mod.loadServerCert(HOSTS)
			expect(reissued.key).toBeTruthy()
			expect(reissued.key).not.toBe(first.key)
		} finally {
			fs.chmodSync(keyPath, 0o600)
		}
	})
})
