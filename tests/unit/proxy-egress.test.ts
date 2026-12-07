import { describe, expect, test } from "vitest"
import {
	EGRESS_PROBE_FALLBACK_URL,
	EGRESS_PROBE_URL,
	egressChanged,
	egressIpFrom,
	isIpAddress,
	proxyProbeVerdict,
	sameAddress,
} from "../../apps/api/src/domain/proxy-egress"

describe("egressIpFrom", () => {
	test("reads httpbin's origin field", () => {
		expect(egressIpFrom('{"origin":"203.0.113.7"}')).toBe("203.0.113.7")
	})

	test("reads ipify's ip field", () => {
		expect(egressIpFrom('{"ip":"198.51.100.4"}')).toBe("198.51.100.4")
	})

	test("takes the first address when a chain reports several", () => {
		// httpbin answers "client, proxy1, proxy2" when the request went through hops.
		// The first entry is the address the target saw first — the client's egress.
		expect(egressIpFrom('{"origin":"203.0.113.7, 10.0.0.1, 10.0.0.2"}')).toBe("203.0.113.7")
	})

	test("accepts a bracketed IPv6 address", () => {
		expect(egressIpFrom('{"origin":"[2001:db8::1]"}')).toBe("2001:db8::1")
	})

	test("refuses a body that is not JSON", () => {
		// A captive portal serves HTML; that must never become an "egress IP".
		expect(egressIpFrom("<html>login</html>")).toBeNull()
	})

	test("refuses JSON without an address", () => {
		expect(egressIpFrom('{"origin":""}')).toBeNull()
		expect(egressIpFrom('{"origin":42}')).toBeNull()
		expect(egressIpFrom("{}")).toBeNull()
	})

	test("refuses a field that is not an address", () => {
		expect(egressIpFrom('{"origin":"not-an-ip"}')).toBeNull()
		expect(egressIpFrom('{"ip":"example.com"}')).toBeNull()
	})

	test("refuses an empty body", () => {
		expect(egressIpFrom("")).toBeNull()
	})
})

describe("isIpAddress", () => {
	test("accepts dotted-quad IPv4", () => {
		expect(isIpAddress("203.0.113.7")).toBe(true)
		expect(isIpAddress("0.0.0.0")).toBe(true)
		expect(isIpAddress("255.255.255.255")).toBe(true)
	})

	test("refuses an octet above 255", () => {
		expect(isIpAddress("203.0.113.256")).toBe(false)
	})

	test("refuses an IPv4 with the wrong part count", () => {
		expect(isIpAddress("203.0.113")).toBe(false)
		expect(isIpAddress("203.0.113.7.1")).toBe(false)
	})

	test("accepts full and compressed IPv6", () => {
		expect(isIpAddress("2001:0db8:0000:0000:0000:0000:0000:0001")).toBe(true)
		expect(isIpAddress("2001:db8::1")).toBe(true)
		expect(isIpAddress("::1")).toBe(true)
	})

	test("accepts a bracketed IPv6", () => {
		expect(isIpAddress("[2001:db8::1]")).toBe(true)
	})

	test("refuses two separate '::' runs", () => {
		expect(isIpAddress("2001::db8::1")).toBe(false)
	})

	test("refuses more than eight groups", () => {
		expect(isIpAddress("1:2:3:4:5:6:7:8:9")).toBe(false)
	})

	test("refuses a non-hex group", () => {
		expect(isIpAddress("2001:db8::zzzz")).toBe(false)
	})

	test("refuses an empty string", () => {
		expect(isIpAddress("")).toBe(false)
	})
})

describe("sameAddress", () => {
	test("compares IPv4 literally", () => {
		expect(sameAddress("203.0.113.7", "203.0.113.7")).toBe(true)
		expect(sameAddress("203.0.113.7", "203.0.113.8")).toBe(false)
	})

	test("ignores IPv6 brackets", () => {
		expect(sameAddress("[2001:db8::1]", "2001:db8::1")).toBe(true)
	})

	test("is case-insensitive for IPv6 hex", () => {
		expect(sameAddress("2001:DB8::1", "2001:db8::1")).toBe(true)
	})

	test("is false when either side is unknown", () => {
		expect(sameAddress(null, "203.0.113.7")).toBe(false)
		expect(sameAddress("203.0.113.7", undefined)).toBe(false)
	})
})

describe("proxyProbeVerdict", () => {
	test("carries the egress address through on success", () => {
		const verdict = proxyProbeVerdict({
			ok: true,
			status: 200,
			statusText: "OK",
			url: "https://google.com/",
			elapsedMs: 123.6,
			egressIp: "203.0.113.7",
		})
		expect(verdict).toEqual({
			ok: true,
			status: 200,
			statusText: "OK",
			url: "https://google.com/",
			elapsedMs: 124,
			egressIp: "203.0.113.7",
			egressIpError: null,
		})
	})

	test("reports why the address is missing instead of omitting the field", () => {
		// A test that silently omits the address looks identical to one that reported
		// it, so the operator cannot tell whether the proxy changed their egress.
		const verdict = proxyProbeVerdict({
			ok: true,
			status: 200,
			url: "https://google.com/",
			elapsedMs: 50,
			egressIp: null,
			egressIpError: "httpbin.org answered 503",
		})
		expect(verdict.egressIp).toBeNull()
		expect(verdict.egressIpError).toBe("httpbin.org answered 503")
	})

	test("normalises absent numeric fields to null", () => {
		const verdict = proxyProbeVerdict({ ok: false, url: "https://x/", elapsedMs: 0 })
		expect(verdict.status).toBeNull()
		expect(verdict.statusText).toBeNull()
	})

	test("never reports a negative elapsed time", () => {
		const verdict = proxyProbeVerdict({ ok: true, url: "https://x/", elapsedMs: -5 })
		expect(verdict.elapsedMs).toBe(0)
	})
})

describe("egressChanged", () => {
	test("true when the address differs from the host's", () => {
		expect(egressChanged("203.0.113.7", "198.51.100.4")).toBe(true)
	})

	test("false when the proxy did not change the address", () => {
		// This is the failure a status code cannot see: 200, from our own IP.
		expect(egressChanged("198.51.100.4", "198.51.100.4")).toBe(false)
	})

	test("null when either side is unknown", () => {
		expect(egressChanged(null, "198.51.100.4")).toBeNull()
		expect(egressChanged("203.0.113.7", null)).toBeNull()
	})
})

describe("probe endpoints", () => {
	test("the primary probe answers a JSON body with the caller's address", () => {
		expect(EGRESS_PROBE_URL).toBe("https://httpbin.org/ip")
	})

	test("a fallback exists so one third-party host being down is not a broken proxy", () => {
		expect(EGRESS_PROBE_FALLBACK_URL).toBe("https://api.ipify.org?format=json")
		expect(EGRESS_PROBE_FALLBACK_URL).not.toBe(EGRESS_PROBE_URL)
	})
})
