# FastVPN egress (Namecheap, via Gluetun)

The deployment can send upstream traffic out through a Namecheap FastVPN exit instead of
the host's own address. It exists for the same reason it exists in `artex`: some upstreams
refuse the datacenter IP, and the gateway needs an exit those upstreams will talk to.

This is **not** part of the gateway process. It is a sidecar the gateway dials as an ordinary
HTTP proxy, so nothing in `apps/web` knows a VPN is involved.

## What runs

| Piece | What it does | Address |
| --- | --- | --- |
| `9router-vpn-proxy` (container) | Gluetun + OpenVPN (Namecheap TCP profiles) | bridge IP, e.g. `172.17.0.2:8888` |
| `9router-vpn-forward.service` | socat: loopback → container HTTP proxy | `127.0.0.1:18888` |
| `9router-vpn-control.service` | socat: loopback → Gluetun control API | `127.0.0.1:18000` |
| `9router-vpn-watchdog.service` | health check + profile rotation | `127.0.0.1:18889` (status/rotate API) |
| proxy pool `fastvpn-namecheap-sg` | how the gateway selects it | row in `proxyPools` |

Files live in `/opt/9router/vpn/`: `profiles/` (151 `.ovpn`), `active/active.ovpn` (the one
in use), `gluetun.env`, `vpn-watchdog.py`, `switch-vpn.sh`, and the two `forward-*.sh`
helpers. All root-owned; `gluetun.env` is `0600` because it carries the VPN credentials.

## Why socat instead of `-p`

Docker's port publishing is broken on this host: every `-p` publish fails with
`accept4: bad file descriptor`, from both the 27.3.1 binary in `/usr/local/bin` and the
29.1.3 one in `/usr/bin`. That is a host defect, not a gateway one, and repairing Docker
under a live gateway is not worth the risk. socat forwards the two ports instead.

The helpers resolve the container address **per connection**, not once at unit start. A
recreated container gets a new bridge address; a forwarder holding the old one keeps
accepting connections and then failing them — a proxy that answers but carries nothing,
which is exactly the failure this subsystem exists to make visible.

## Operating it

```bash
# what is the current exit, and is it healthy?
curl -s http://127.0.0.1:18889/status

# rotate to a region (pattern matches the profile filename)
sudo /opt/9router/vpn/switch-vpn.sh JP-Tokyo
sudo /opt/9router/vpn/switch-vpn.sh SG-Singapore

# prove the exit really moved, through the gateway's own probe
curl -s -x http://127.0.0.1:18888 https://httpbin.org/ip
```

`/status` reports `healthy` only when the exit address **differs from the host's own**. A
tunnel that is up but leaking is worse than one that is down: requests keep succeeding from
the address the VPN was configured to avoid. The watchdog rotates after two consecutive
failed checks, and each rotation records the old and new profile and IP.

## Gotcha: OpenVPN can wedge in `stopping`

If `PUT /v1/openvpn/status {"status":"stopping"}` is issued and the process does not finish
stopping, the control API stays wedged and the next `running` PUT hangs. The watchdog treats
that as "control API unreachable" and falls back to `docker restart 9router-vpn-proxy`, which
recovers it — so the fallback is load-bearing, not defensive decoration. Do not remove it.

## Wiring it into the gateway

Create a proxy pool of type `http` pointing at `http://127.0.0.1:18888`, then bind provider
connections to it. The gateway's proxy test reports the egress address and whether it
differs from the host's, so `egressChanged: true` is the proof the VPN is actually carrying
the traffic.

For a no-auth free provider (`opencode` is one), set its rotation strategy so the pool is
actually selected:

```json
{"providerStrategies": {"opencode": {"rotateStrategy": "smart"}}}
```

Write it through the settings API or with `json_set(..., json('...'))` — `json_set` with a
bare string stores a JSON *string*, not an object, and the reader then sees `undefined` for
every field.

## Auto-rotating the exit on a rate limit

Add `vpnRotateUrl` to the pool and the gateway re-dials the exit when that pool comes back
rate-limited:

```json
{"vpnRotateUrl": "http://127.0.0.1:18889/rotate"}
```

This is a second axis the pool list cannot express. `excludePoolIds` and
`markProxyUnhealthy` both assume the pool is what is spent: exclude it, and the next pool
gets a clean IP. That is right for a list of independent proxies and wrong for one VPN with
many servers — with a single pool the exclusion leaves nothing to retry, and the request
dies while a fresh exit was one re-dial away. So on a limit the exit is re-dialled and the
**same** pool is retried. The connection is still excluded (its session/credential state is
what the limit attached to); only the pool is spared.

Three properties of `vpnRotation.ts` are deliberate:

- **Concurrent 429s share one dial.** A burst is the normal case, not the exception. Each
  request dialling its own tunnel would leave the last one to arrive invalidating the exit
  the earlier ones already validated.
- **A 20 s cooldown, and inside it the answer is `true`.** True on purpose: the caller then
  retries on the exit that was just dialled instead of excluding the pool over a limit the
  new exit may not share. Returning false would make a healthy rotation look like a failure.
- **Fail-open.** An unreachable rotator returns `false` and the caller falls back to
  excluding the pool, as before. A broken rotator must not turn a rate limit into a hang,
  and must not report success — the caller uses `true` to decide the pool is worth retrying,
  and a false success retries an exit that never changed.

**Not every 429 is an address limit — and the error text cannot tell you which is which.**
Three different causes all answer the same `FreeUsageLimitError`, so a 429 says nothing on its
own:

1. **`stream: false` in the body.** Measured on the running lane, 3/3 rounds each way, with the
   executor's own payload and every other variable held fixed: `stream:false` gave 429 whether
   `Accept` was `*/*` or `text/event-stream`, and `stream:true` gave 200 either way. The body
   field is the signal, not `Accept`. `transformRequest` forces `stream: true` and the handler
   aggregates for non-streaming clients; `tests/unit/opencode-stream-gate.test.ts` pins it.

2. **A tool name matching `/terminal/i`.** This is the one the codebase already documents —
   `GATED_TOOL_NAME_RE` in `opencodeFingerprint.ts`, citing decolua/9router#5319. Measured with
   quota healthy: `oc12 + hermes 37 raw` (49 tools) is 429, while the same 49 tools with the
   terminal names renamed to `run_command` is 200, and restoring a single gated name into that
   passing payload returns it to 429. It needs a large manifest to bite — `oc12 + one tool named
   terminal` is 200 — and it is not a size or count limit: 20 synthetic tools plus one
   `terminal` is also 200.

3. **Claude Code's manifest, which trips two further gates.** Driving the real CLI (2.1.337) at
   the lane answered 429 with nothing matching `/terminal/i`, so rule 2 never fired. Capturing
   the body, replaying it through the deployed translator + executor to reproduce the 429, then
   bisecting found two independent triggers, and Claude Code's 12 tools carry both:

   **A named pair**, measured with empty schemas so the names alone are the cause:

   | tools | result |
   | --- | --- |
   | `ReportFindings` + `ScheduleWakeup` | 429 |
   | `ReportFindings` + `DeferredToolPlaceholder` | 429 |
   | `ReportFindings` + `Skill` | 200 |
   | `ScheduleWakeup` + `Skill` | 200 |
   | `report_findings` + `schedule_wakeup` | 200 (case-sensitive) |
   | `ReportFindings` + 10 unrelated tools | 200 |

   All 12 pass individually and every other pair passes, so neither name is enough alone.

   **A tool named `edit`/`read` carrying the snake_case property**, which fires on its own:

   | tool + property | result |
   | --- | --- |
   | `Edit` + `old_string` | 429 |
   | `Edit` + `new_string` | 429 |
   | `Read` + `file_path` | 429 |
   | `edit` + `old_string` | 429 |
   | `Edit` + `file_path` | 200 |
   | `Edit` + `oldString` | 200 |
   | `Read` + `offset` | 200 |
   | `Probe` + `old_string` | 200 |

   `concealFingerprintToolNames` handles both — the pair once per set, the schema rule per tool —
   and the response side restores caller spellings through the same map. Verified end to end:
   the captured 83,283-byte Claude Code body answers 200, and `claude -p` through the gateway
   completes a real `Read` and a real `Edit` against a file.

4. **A genuinely spent address.** Observed once: exit `103.209.252.86` answered 429 for a
   payload that answered 200 from exit `36.255.206.88` and 200 direct from the host. Sampling
   afterwards gave 200 from five distinct exits, so per-exit blocking is intermittent rather
   than stable — which is exactly the case rotation exists for, and why it must not be gated
   off.

The preamble is a fifth axis. It needs an `<env>` block containing a `Working directory:` line;
the values are not checked and the other fields are optional. Pure filler of any length fails, so
this is a content requirement, not a size one.

**A methodological trap worth recording.** Two attempts at rule 3 were wrong before the third was
right, and both failed the same way: a rule was tested while another trigger was still active in
the same payload, so the surviving 429 looked like proof that the rule under test was the cause.
The first blamed a `ReportFindings`/`ScheduleWakeup` pair found with empty schemas — correct but
incomplete. The second replaced it with the `Edit`/`Read` schema rule tested against the full
captured body, which still contained the pair, so the schema rule appeared sufficient alone. Both
are real. Isolate one trigger at a time, with a passing control in the same batch.

An earlier version of this code concluded the limit followed the *session id* and gated rotation
off for opencode. That inference came from rotating the exit with an identical payload and
reading the identical 429 as proof the address was irrelevant — invalid, because a rejected
payload and a spent session predict the same result. Cause 2 was the real explanation in that
experiment, and the gate has been removed.

A request-scoped 400 still does not rotate — `shouldRotateProxy` decides, so a client asking
for a model that does not exist cannot burn the pool over a typo.

**A third-party harness works through the gateway but not direct.** A Hermes client sending its
own 37 tools (including `terminal`, `close_terminal`, `read_terminal`) to `oc/big-pickle` gets
200 through 9router and 429 straight to opencode.ai. `mergeManifest` renames the gated names,
keeps the 34 non-gated Hermes tools, and adds the 15 opencode ones — 49 total. Tool calls come
back under the caller's spelling (verified 5/5 prompts: `terminal`, `read_file`, `search_files`,
never the alias), so the client can dispatch them.

**Measurement warning.** Probing this gate for long enough exhausts the lane's real quota, after
which *every* payload returns 429 — including controls that passed minutes earlier. Several
intermediate readings during this work were quota artifacts, not gate behaviour. Re-run a
known-good control in the same batch before trusting a 429.

