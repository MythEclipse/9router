# Memory stage (Hindsight)

The gateway can recall from and retain to a [Hindsight](https://hindsight.vectorize.io)
memory service on every chat turn, so a client needs no memory integration of its
own: the context is already in the prompt and shared across a combo.

## Off by default, on per key or per combo

There is **no global switch**. The `memory` block in settings is connection
settings only — where Hindsight is, which bank, what budget:

```jsonc
{
  "memory": {
    "baseUrl": "http://localhost:8888",
    "apiKey": "<bearer token, if the deployment needs one>",
    "bankId": "9router",
    "recall": true,
    "retain": true,
    "includeShared": true,
    "sharedTags": [],
    "retainTags": [],
    "recallBudget": "mid",
    "recallMaxTokens": 1200,
    "timeoutMs": 800,
    "retainContext": "conversation between a caller of the 9router gateway and the model the gateway routed to",
    "retainLabels": { "user": "User", "assistant": "Assistant", "other": "Tool" },
    "observationScopes": [["principal:*"]]
  }
}
```

The last three shape what gets written, not where it goes; see
[What a retained document looks like](#what-a-retained-document-looks-like). All
three are optional in a stored row and fall back to the values above.

Turning it on is a per-scope decision, made in one of two places. Both are
switches on the dashboard page at **Workshop → Memory (Hindsight)**, which renders
one list per key and one per combo; the API calls below are the same verbs.

**1. One API key** — the default way. The opt-in is stored in `kv` scope
`memoryOptIn`, keyed by the key's id (never the secret, which can rotate and would
land in logs):

```bash
curl -X POST http://localhost:20128/api/memory \
  -H "Content-Type: application/json" \
  -d '{"action":"opt-in","keyId":"<api key id>"}'
```

**2. One combo** — for a combo that should always carry memory, whatever key calls
it. `enabled: true` inside the combo block is the switch:

```jsonc
{
  "comboStrategies": {
    "public": { "memory": { "enabled": true, "includeShared": false } }
  }
}
```

A key that opted in runs the stage even when no combo asks for it; a combo that
opted in runs it for every caller. Anything unnamed stays off, so enabling memory
for one caller can never enable it for every caller on the gateway — which is the
blast radius a global switch would create on a public combo.

A combo block may also retune any connection field for its own traffic, and it
applies only to requests routed through that combo.

## One bank, isolated by tag

There is one physical bank. Isolation comes from a tag the **gateway** stamps, not
from bank separation:

| Layer                   | Tag                               | Written by                             |
| ----------------------- | --------------------------------- | -------------------------------------- |
| A caller's own memories | `principal:<sha256(apiKey)[:32]>` | the chat stage, automatically          |
| Shared knowledge        | _(untagged)_                      | an admin, or a scheduled `reflect` job |

Recall filters with `tags: [<principal tag>]` and:

- `tags_match: "any"` when `includeShared` is true — this caller's memories **plus**
  untagged shared ones;
- `tags_match: "any_strict"` when false — this caller's memories only, so one bank
  behaves like one bank per caller.

The caller never chooses the tag: a client that could would write into another
principal's scope, which is the channel this design exists to close.

> **Do not rely on Hindsight Memory Defense for this.** In the open-source build the
> `prompt_injection` detector is a silent no-op — `memory_defense_regex.py` screens
> only `sensitive_data`, and any other `on:` name is accepted by the policy parser
> and then ignored. It is also write-side: it never touches what `recall` puts into a
> prompt. The isolation above is the actual boundary.

## Where it runs, and why

Recall and retain both run in `handleChat` (`apps/web/src/sse/handlers/chat.ts`),
once per client request, before `dispatchCombo`. Everything below that layer —
combo expansion, account fallback, retries, fusion panel legs — re-enters
`handleChatCore` per attempt, so a stage placed there would cost one Hindsight call
per attempt and inject one copy of the block per member.

- **Recall** mutates the shared `body` once via `injectSystemPrompt`, which is
  format-aware (OpenAI, Responses, Claude, Gemini, Kiro). The block is delimited and
  labelled reference-not-instruction, so the caller's own system prompt still wins.
- **Retain** sends only the delta — messages after the last retained index — under a
  stable `document_id` with `update_mode: "append"` and `async: true`. The index is a
  bookmark on the `kv` table (`memoryStateRepo`), advanced only on a 2xx, so a failed
  retain is retried by the next request rather than lost. A trailing user message is
  never retained: its answer does not exist yet.

## What a retained document looks like

The shape is chosen to match what a Hindsight-native writer (Hermes' plugin) puts in
the same bank, so one bank reads the same way whoever wrote it.

- **`content` is a JSON array of messages**, not prose lines:
  `[{"role":"user","content":"User: …","timestamp":"2026-11-29T04:44:53.734Z"}, …]`.
  Hindsight chunks a message list by turn and merges an `append` into the existing
  document; given one prose blob it treats the whole thing as a single chunk and the
  extractor has to re-infer who spoke from the text.
- **The role label is inside the content** (`User:`/`Assistant:`/`Tool:`), because
  the bare `role` field does not survive chunking. Labels are configurable
  (`retainLabels`) and default to Hermes' vocabulary.
- **`system` and `developer` messages are never retained.** They are the caller's
  setup, not conversation; retaining them extracts "facts" about how a tool is
  configured. One live document held nothing but a 900-character system prompt.
- **`context` is a sentence**, not the label `"chat turn"`. Hindsight feeds it to the
  extraction model as the frame the content is read in.
- **`metadata`** carries `session_id`, `chat_id`, `platform`, `chat_type`,
  `message_count`, `turn_index`, `retained_at` — the same field names Hermes stamps,
  so a shared bank is filterable by one vocabulary.
- **`operation_id`** is a UUID derived from `sha256(document_id:watermark)`, so a
  retry after a lost acknowledgement re-sends the same batch under the same id and
  the server deduplicates it instead of extracting the turn twice.
- **Tags** are `principal:<sha256(key)[:32]>` plus `session:<id>` (plus any operator
  `retainTags`). The `session:` tag makes one conversation listable.

### Consolidation scope

`observation_scopes` defaults to `[["principal:*"]]` — a glob over the memory's own
tags. Every one of a principal's sessions consolidates into one observation scope and
no other principal's does. This is the one setting that must not be copied from
Hermes: Hermes uses `"shared"`, which is safe in a bank with a single writer and
**not** safe here. Measured on the deployment:

- `"shared"` writes observations **untagged**; with `includeShared: true` (the prod
  setting) another principal's observation came back in a `tags_match: "any"` recall.
- The server default `combined` scopes each observation to its exact tag set, which
  includes `session:<id>` — so nothing ever merges across a principal's own
  conversations and recall returns the same fact once per session.
- `[["principal:*"]]` consolidates alpha's two sessions into one observation while
  beta's secret stayed out of alpha's recall, under both `any` and `any_strict`.

## Cost

- **Retain = one extraction LLM call per turn**, billed by the Hindsight deployment.
  `async: true` keeps it off the response path.
- **Recall = one retrieval call per turn**, bounded by `timeoutMs` (default 10 s)
  and `recallMaxTokens`.
- `reflect` is **not** per-turn. It is an agentic loop with its own multi-round tool
  calls and its own LLM; it lives on `POST /api/memory` (`action: "reflect"`) only.

## Fail-open

Every call has a deadline and a circuit breaker (3 consecutive failures → open for
30 s). A timeout, a non-2xx, a network error or an open breaker yields "no memory"
and the chat request continues. Nothing in this stage can fail a request.

The deadline is a bound on a _healthy_ call, not a latency target, so it sits above
the backend's own p99 — a reranked bank answers a recall in seconds, and a
sub-second bound times out on every call against a working service. The breaker
counts only evidence about the service: 5xx, 429, a timeout, a refused connection.
A 4xx is the caller's request being wrong and the service being up, and a caller
disconnect says nothing about the service at all, so neither counts.

`GET /api/memory` probes `/health` with `skipBreaker`, so its `reachable` field is
what the wire just answered rather than the chat path's stale verdict. The two
facts are reported separately on purpose: an open breaker means "recall is paused",
not "the service is down".

## Admin

`GET /api/memory` — reachability, connection config (token withheld), breaker
state, which key ids have opted in, and each combo's memory switch.
`POST /api/memory` with `{action:"opt-in"|"opt-out", keyId}` — the per-key switch.
`POST /api/memory` with `{action:"combo-opt-in"|"combo-opt-out", comboName}` — the
per-combo switch. Turning one off drops only `enabled`, so tuning the combo carries
is kept.
`POST /api/memory` with `{action:"save-config", config}` — connection and tuning.
A blank `apiKey` means "keep the stored token", since the form cannot read it back.
`POST /api/memory` with `{action:"purge", apiKey}` — delete one principal's retained
conversations, filtered server-side by that principal's tag.
`POST /api/memory` with `{action:"reflect", query}` — run reflect once.

All of them sit behind the dashboard auth gate.

## Local setup

```bash
docker run -it --pull always --name hindsight --restart unless-stopped \
  -p 8888:8888 -e HINDSIGHT_API_LLM_API_KEY=$OPENAI_API_KEY \
  -v $HOME/.hindsight-docker:/home/hindsight/.pg0 \
  ghcr.io/vectorize-io/hindsight:latest
```

`HINDSIGHT_URL` and `HINDSIGHT_API_KEY` seed the defaults on a fresh install.
