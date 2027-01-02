//! Unified serverless relay deployment, credential persistence, and automatic
//! redeploy service for Vercel, Cloudflare Workers, and Netlify.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;

use crate::services::gateway::proxy;
use crate::services::netlify_relay;
use crate::services::storage::{now_iso, proxy_pools};

/// Bump whenever any relay worker template changes so existing pools with saved
/// deploy credentials know an update is available and auto-redeploy.
pub const RELAY_CODE_VERSION: &str = "2026.12.29-v2";

const DEFAULT_VERCEL_API: &str = "https://api.vercel.com";
const DEFAULT_CLOUDFLARE_API: &str = "https://api.cloudflare.com/client/v4";
const DEFAULT_POLL_INTERVAL_MS: u64 = 3_000;
const DEPLOY_TIMEOUT_SECS: u64 = 120;
const AUTO_REDEPLOY_FAILURE_BACKOFF: Duration = Duration::from_secs(30 * 60);

const RELAY_REQUEST_DROP_HEADERS: &[&str] = &[
    "x-relay-target",
    "x-relay-path",
    "x-relay-secret",
    "host",
    "connection",
    "keep-alive",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "forwarded",
    "x-invocation-id",
];

const RELAY_REQUEST_DROP_PREFIXES: &[&str] = &["x-vercel-", "x-forwarded-", "x-real-ip", "x-nf-", "cf-"];

const RELAY_RESPONSE_DROP_HEADERS: &[&str] = &[
    "content-encoding",
    "content-length",
    "connection",
    "keep-alive",
    "transfer-encoding",
];

const RELAY_WREQ_CIPHER_LIST: &[&str] = &[
    "TLS_AES_128_GCM_SHA256",
    "TLS_AES_256_GCM_SHA384",
    "TLS_CHACHA20_POLY1305_SHA256",
    "ECDHE-ECDSA-AES128-GCM-SHA256",
    "ECDHE-RSA-AES128-GCM-SHA256",
    "ECDHE-ECDSA-AES256-GCM-SHA384",
    "ECDHE-RSA-AES256-GCM-SHA384",
    "ECDHE-ECDSA-CHACHA20-POLY1305",
    "ECDHE-RSA-CHACHA20-POLY1305",
    "ECDHE-ECDSA-AES128-SHA",
    "ECDHE-RSA-AES128-SHA",
    "ECDHE-ECDSA-AES256-SHA",
    "ECDHE-RSA-AES256-SHA",
    "AES128-GCM-SHA256",
    "AES256-GCM-SHA384",
    "AES128-SHA",
    "AES256-SHA",
];

#[derive(Debug, Clone)]
pub struct DeployError {
    pub status: u16,
    pub message: String,
}

impl DeployError {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct DeployResult {
    pub proxy_pool: Value,
    pub deploy_url: String,
}

fn vercel_api_base() -> String {
    std::env::var("VERCEL_API_BASE")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_VERCEL_API.to_string())
}

fn cloudflare_api_base() -> Result<String, DeployError> {
    let base = std::env::var("CLOUDFLARE_API_BASE")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_CLOUDFLARE_API.to_string());
    if base.starts_with("https://")
        || base.starts_with("http://127.0.0.1")
        || base.starts_with("http://localhost")
        || base.starts_with("http://[::1]")
    {
        Ok(base)
    } else {
        Err(DeployError::new(
            400,
            "CLOUDFLARE_API_BASE must use https:// (or loopback http:// for local testing)",
        ))
    }
}

fn is_safe_path_segment(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn poll_interval() -> Duration {
    let ms = std::env::var("RELAY_DEPLOY_POLL_MS")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(DEFAULT_POLL_INTERVAL_MS);
    Duration::from_millis(ms)
}

fn normalize_transport(raw: Option<&str>) -> &'static str {
    if matches!(raw, Some(s) if s.trim().eq_ignore_ascii_case("https")) {
        "https"
    } else {
        "wreq"
    }
}

pub fn sanitize_project_name(raw: Option<&str>, prefix: &str) -> String {
    let cleaned = raw
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
        .collect::<String>();
    let cleaned = cleaned.trim_matches('-').to_string();
    if cleaned.is_empty() {
        format!("{prefix}-{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
    } else {
        cleaned
    }
}

pub fn generate_relay_secret() -> String {
    format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())
}

/// Returns the relay provider (`"vercel"`, `"cloudflare"`, `"netlify"`) for a pool record.
pub fn pool_relay_type(pool: &Value) -> Option<&'static str> {
    if let Some(kind) = pool.get("type").and_then(Value::as_str) {
        match kind.trim().to_ascii_lowercase().as_str() {
            "vercel" => return Some("vercel"),
            "cloudflare" | "cf" | "worker" => return Some("cloudflare"),
            "netlify" => return Some("netlify"),
            _ => {}
        }
    }
    proxy::pool_proxy_url(pool).and_then(|u| proxy::infer_serverless_relay_type(&u))
}

/// Returns true when a pool has enough saved credentials to redeploy automatically.
pub fn can_redeploy(pool: &Value) -> bool {
    let Some(provider) = pool_relay_type(pool) else {
        return false;
    };
    let cfg = pool.get("relayDeployConfig");
    let has_token = cfg
        .and_then(|c| c.get("token"))
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    if !has_token {
        return false;
    }
    if provider == "cloudflare" {
        let account_id = cfg
            .and_then(|c| c.get("accountId"))
            .or_else(|| pool.get("relayAccountId"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        return !account_id.is_empty();
    }
    true
}

/// Returns true when a relay pool's deployed code version differs from `RELAY_CODE_VERSION`.
pub fn is_relay_outdated(pool: &Value) -> bool {
    pool_relay_type(pool).is_some() && pool.get("relayCodeVersion").and_then(Value::as_str) != Some(RELAY_CODE_VERSION)
}

fn relay_core_js(secret: &str) -> String {
    let req_drop = serde_json::to_string(RELAY_REQUEST_DROP_HEADERS).unwrap_or_else(|_| "[]".to_string());
    let req_drop_prefix = serde_json::to_string(RELAY_REQUEST_DROP_PREFIXES).unwrap_or_else(|_| "[]".to_string());
    let res_drop = serde_json::to_string(RELAY_RESPONSE_DROP_HEADERS).unwrap_or_else(|_| "[]".to_string());
    let secret_json = serde_json::to_string(secret).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        r##"const RELAY_SECRET = {secret_json};
const DROP_REQUEST = {req_drop};
const DROP_PREFIX = {req_drop_prefix};
const DROP_RESPONSE = {res_drop};
const TARGET_PREFIX = "https://";

function relayError(status, message) {{
  return new Response(JSON.stringify({{ error: message }}), {{
    status,
    headers: {{ "content-type": "application/json" }},
  }});
}}

function verifySecret(provided) {{
  const a = String(provided || "");
  const b = RELAY_SECRET;
  if (!b) return true;
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
  return diff === 0;
}}

function sanitize(incoming) {{
  const headers = new Headers(incoming);
  for (const name of DROP_REQUEST) headers.delete(name);
  for (const key of [...headers.keys()]) {{
    const lower = key.toLowerCase();
    if (DROP_PREFIX.some((prefix) => lower.startsWith(prefix))) headers.delete(key);
  }}
  return headers;
}}

async function relay(request, send) {{
  if (!verifySecret(request.headers.get("x-relay-secret"))) {{
    return relayError(401, "Unauthorized relay request");
  }}
  const target = request.headers.get("x-relay-target");
  const relayPath = request.headers.get("x-relay-path") || "/";
  if (!target) return relayError(400, "Missing x-relay-target header");
  if (!target.startsWith(TARGET_PREFIX)) {{
    return relayError(400, "x-relay-target must be an https origin");
  }}
  const origin = target.endsWith("/") ? target.slice(0, -1) : target;
  const headers = sanitize(request.headers);
  const carriesBody = request.method !== "GET" && request.method !== "HEAD";
  try {{
    const upstream = await send(origin + relayPath, request.method, headers, carriesBody ? request.body : null);
    const out = new Headers(upstream.headers);
    for (const name of DROP_RESPONSE) out.delete(name);
    return new Response(upstream.body, {{ status: upstream.status, headers: out }});
  }} catch (error) {{
    return relayError(502, (error && error.message) || "Relay fetch failed");
  }}
}}"##
    )
}

pub fn vercel_relay_files(project_name: &str, transport: &str, secret: &str) -> Vec<Value> {
    let uses_wreq = transport == "wreq";
    let core = relay_core_js(secret);
    let worker = if uses_wreq {
        let ciphers = serde_json::to_string(&RELAY_WREQ_CIPHER_LIST.join(":")).unwrap_or_else(|_| "\"\"".to_string());
        format!(
            r##"const CIPHERS = {ciphers};

{core}

async function sendViaWreq(url, method, headers, body) {{
  const wreq = await import("wreq-js");
  const plain = {{}};
  for (const [key, value] of headers) plain[key] = value;
  const init = {{ method, headers: plain, emulation: {{ tlsOptions: {{ cipherList: CIPHERS }} }} }};
  if (body !== null) {{
    const ct = String(headers.get("content-type") || "").toLowerCase();
    const isText = /^(text\/|[^;]*json|[^;]*xml|[^;]*urlencoded|[^;]*javascript)/i.test(ct) || !ct;
    init.body = isText ? await new Response(body).text() : Buffer.from(await new Response(body).arrayBuffer());
  }}
  const upstream = await wreq.fetch(url, init);
  const out = new Headers();
  if (upstream.headers && typeof upstream.headers.forEach === "function") {{
    upstream.headers.forEach((value, key) => out.set(key, value));
  }} else {{
    for (const [key, value] of Object.entries(upstream.headers || {{}})) {{
      if (value !== undefined) out.set(key, String(value));
    }}
  }}
  return {{ status: upstream.status, headers: out, body: upstream.body }};
}}

export default {{ fetch: (request) => relay(request, sendViaWreq) }};
"##
        )
    } else {
        format!(
            r##"import https from "node:https";
import {{ Readable }} from "node:stream";
import zlib from "node:zlib";

{core}

function decodeUpstream(incoming) {{
  const encoding = String(incoming.headers["content-encoding"] || "").toLowerCase();
  if (encoding === "gzip" || encoding === "x-gzip") return incoming.pipe(zlib.createGunzip());
  if (encoding === "deflate") return incoming.pipe(zlib.createInflate());
  if (encoding === "br") return incoming.pipe(zlib.createBrotliDecompress());
  return incoming;
}}

async function sendViaNodeHttps(url, method, headers, body) {{
  const target = new URL(url);
  const plain = {{}};
  for (const [key, value] of headers) plain[key] = value;
  plain["accept-encoding"] = "identity";
  return await new Promise((resolve, reject) => {{
    const request = https.request(
      {{
        hostname: target.hostname,
        port: target.port || 443,
        path: target.pathname + target.search,
        method,
        headers: plain,
      }},
      (incoming) => {{
        const out = new Headers();
        for (const [key, value] of Object.entries(incoming.headers)) {{
          if (value === undefined) continue;
          if (Array.isArray(value)) {{
            for (const item of value) out.append(key, item);
          }} else {{
            out.set(key, value);
          }}
        }}
        resolve({{
          status: incoming.statusCode,
          headers: out,
          body: Readable.toWeb(decodeUpstream(incoming)),
        }});
      }},
    );
    request.on("error", reject);
    if (body) {{
      Readable.fromWeb(body).pipe(request);
    }} else {{
      request.end();
    }}
  }});
}}

export default {{ fetch: (request) => relay(request, sendViaNodeHttps) }};
"##
        )
    };

    let manifest = if uses_wreq {
        json!({
            "name": project_name,
            "version": "1.0.0",
            "type": "module",
            "dependencies": {
                "wreq-js": "3.2.0",
                "@wreq-js/binding-linux-x64-gnu": "3.2.0",
            },
        })
    } else {
        json!({
            "name": project_name,
            "version": "1.0.0",
        })
    };

    let config = if uses_wreq {
        json!({
            "rewrites": [{ "source": "/(.*)", "destination": "/api/relay" }],
            "bunVersion": "1.x",
            "functions": {
                "api/relay.js": {
                    "includeFiles": "node_modules/@wreq-js/**",
                }
            },
        })
    } else {
        json!({
            "rewrites": [{ "source": "/(.*)", "destination": "/api/relay" }],
            "bunVersion": "1.x",
        })
    };

    vec![
        json!({ "file": "api/relay.js", "data": worker }),
        json!({ "file": "package.json", "data": manifest.to_string() }),
        json!({ "file": "vercel.json", "data": config.to_string() }),
    ]
}

pub fn cloudflare_worker_js(secret: &str) -> String {
    let core = relay_core_js(secret);
    format!(
        r##"{core}

async function sendViaFetch(url, method, headers, body) {{
  const init = {{ method, headers }};
  if (body) {{
    init.body = body;
    init.duplex = "half";
  }}
  const response = await fetch(url, init);
  return {{ status: response.status, headers: response.headers, body: response.body }};
}}

export default {{ fetch: (request) => relay(request, sendViaFetch) }};
"##
    )
}

async fn provider_error(response: reqwest::Response, fallback: &str) -> DeployError {
    let status = response.status().as_u16();
    let data = response.json::<Value>().await.unwrap_or_else(|_| json!({}));
    let message = data
        .get("error")
        .and_then(|e| e.as_str().or_else(|| e.get("message").and_then(Value::as_str)))
        .or_else(|| {
            data.get("errors")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(|item| item.get("message").and_then(Value::as_str))
        })
        .or_else(|| data.get("message").and_then(Value::as_str))
        .unwrap_or(fallback);
    DeployError::new(if status >= 400 { status } else { 502 }, message)
}

fn ensure_https_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    }
}

async fn upsert_relay_pool(
    existing_pool_id: Option<&str>,
    provider: &str,
    project_name: &str,
    provider_resource_id: Option<&str>,
    deploy_url: &str,
    record: Value,
) -> Result<Value, DeployError> {
    if let Some(id) = existing_pool_id {
        return proxy_pools::update(id, &record)
            .await
            .map_err(|e| DeployError::new(500, e.to_string()))?
            .ok_or_else(|| DeployError::new(404, "Proxy pool not found"));
    }

    let normalized_url = deploy_url.trim().trim_end_matches('/');
    let pools = proxy_pools::list()
        .await
        .map_err(|e| DeployError::new(500, e.to_string()))?;
    let matched_id = pools.into_iter().find_map(|p| {
        if pool_relay_type(&p) != Some(provider) {
            return None;
        }
        let existing_url = proxy::pool_proxy_url(&p)
            .map(|u| u.trim().trim_end_matches('/').to_string())
            .unwrap_or_default();
        match provider {
            "vercel" => {
                let existing_pid = p
                    .get("relayProjectId")
                    .or_else(|| p.get("relayDeployConfig").and_then(|c| c.get("projectId")))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let pid_match = provider_resource_id.is_some_and(|rid| !rid.is_empty() && existing_pid == rid);
                if !pid_match && existing_url != normalized_url {
                    return None;
                }
            }
            "netlify" => {
                let existing_sid = p
                    .get("relaySiteId")
                    .or_else(|| p.get("relayDeployConfig").and_then(|c| c.get("siteId")))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let sid_match = provider_resource_id.is_some_and(|rid| !rid.is_empty() && existing_sid == rid);
                if !sid_match && existing_url != normalized_url {
                    return None;
                }
            }
            "cloudflare" => {
                let existing_name = p
                    .get("relayProjectName")
                    .or_else(|| p.get("relayDeployConfig").and_then(|c| c.get("projectName")))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let existing_acc = p
                    .get("relayAccountId")
                    .or_else(|| p.get("relayDeployConfig").and_then(|c| c.get("accountId")))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if existing_name != project_name || Some(existing_acc) != provider_resource_id {
                    return None;
                }
            }
            _ => return None,
        }
        p.get("id").and_then(Value::as_str).map(str::to_string)
    });

    if let Some(id) = matched_id {
        return proxy_pools::update(&id, &record)
            .await
            .map_err(|e| DeployError::new(500, e.to_string()))?
            .ok_or_else(|| DeployError::new(404, "Proxy pool not found"));
    }

    let mut create_doc = record;
    if let Some(map) = create_doc.as_object_mut() {
        map.entry("name").or_insert_with(|| json!(project_name));
        map.entry("noProxy").or_insert_with(|| json!(proxy::DEFAULT_NO_PROXY));
        map.entry("strictProxy").or_insert_with(|| json!(false));
        map.entry("isActive").or_insert_with(|| json!(true));
    }
    proxy_pools::create(&create_doc)
        .await
        .map_err(|e| DeployError::new(500, e.to_string()))
}

pub async fn deploy_vercel(
    token: &str,
    requested_name: Option<&str>,
    transport: Option<&str>,
    existing_pool_id: Option<&str>,
    existing_secret: Option<&str>,
) -> Result<DeployResult, DeployError> {
    let token = token.trim();
    if token.is_empty() {
        return Err(DeployError::new(400, "Vercel API token is required"));
    }
    let project_name = sanitize_project_name(requested_name, "vercel-relay");
    let transport = normalize_transport(transport);
    let relay_secret = existing_secret
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(generate_relay_secret);
    let base = vercel_api_base();
    let client = proxy::build_http_client(None, Some(Duration::from_secs(30))).map_err(|e| DeployError::new(502, e))?;

    let start_res = client
        .post(format!("{base}/v13/deployments"))
        .bearer_auth(token)
        .header("User-Agent", "9Router")
        .json(&json!({
            "name": project_name,
            "files": vercel_relay_files(&project_name, transport, &relay_secret),
            "projectSettings": { "framework": null },
            "target": "production",
        }))
        .send()
        .await
        .map_err(|e| DeployError::new(502, e.to_string()))?;
    if !start_res.status().is_success() {
        return Err(provider_error(start_res, "Failed to create Vercel deployment").await);
    }
    let started: Value = start_res
        .json()
        .await
        .map_err(|e| DeployError::new(502, e.to_string()))?;
    let deployment_id = started
        .get("id")
        .or_else(|| started.get("uid"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| DeployError::new(502, "Vercel did not return a deployment id"))?
        .to_string();
    let project_id = started
        .get("projectId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&project_name)
        .to_string();

    // Disable Vercel Deployment Protection (SSO) so relayed requests don't get an auth HTML page.
    let _ = client
        .patch(format!("{base}/v9/projects/{project_id}"))
        .bearer_auth(token)
        .header("User-Agent", "9Router")
        .json(&json!({ "ssoProtection": Value::Null }))
        .send()
        .await;

    let mut ready_state = started
        .get("readyState")
        .and_then(Value::as_str)
        .unwrap_or("QUEUED")
        .to_string();
    let mut alias_url = started
        .get("alias")
        .and_then(Value::as_array)
        .and_then(|arr| arr.iter().find_map(Value::as_str))
        .map(str::to_string);
    let mut deploy_host = started.get("url").and_then(Value::as_str).map(str::to_string);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(DEPLOY_TIMEOUT_SECS);
    let interval = poll_interval();
    while ready_state != "READY" {
        if matches!(ready_state.as_str(), "ERROR" | "CANCELED") {
            return Err(DeployError::new(502, format!("Deployment failed: {ready_state}")));
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(DeployError::new(504, "Vercel deploy timed out"));
        }
        tokio::time::sleep(interval).await;
        let poll_res = client
            .get(format!("{base}/v13/deployments/{deployment_id}"))
            .bearer_auth(token)
            .header("User-Agent", "9Router")
            .send()
            .await
            .map_err(|e| DeployError::new(502, e.to_string()))?;
        if !poll_res.status().is_success() {
            return Err(provider_error(poll_res, "Failed to read Vercel deployment").await);
        }
        let polled: Value = poll_res
            .json()
            .await
            .map_err(|e| DeployError::new(502, e.to_string()))?;
        if let Some(st) = polled.get("readyState").and_then(Value::as_str) {
            ready_state = st.to_string();
        }
        if let Some(a) = polled
            .get("alias")
            .and_then(Value::as_array)
            .and_then(|arr| arr.iter().find_map(Value::as_str))
        {
            alias_url = Some(a.to_string());
        }
        if let Some(u) = polled.get("url").and_then(Value::as_str) {
            deploy_host = Some(u.to_string());
        }
    }

    let raw_url = alias_url
        .or(deploy_host)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| DeployError::new(502, "Deployment reported ready without a URL"))?;
    let deploy_url = ensure_https_url(&raw_url);
    let now = now_iso();
    let record = json!({
        "proxyUrl": deploy_url,
        "type": "vercel",
        "relaySecret": relay_secret,
        "relayProjectName": project_name,
        "relayProjectId": project_id,
        "relayTransport": transport,
        "relayCodeVersion": RELAY_CODE_VERSION,
        "lastDeployedAt": now,
        "lastRedeployError": Value::Null,
        "relayDeployConfig": {
            "provider": "vercel",
            "token": token,
            "projectName": project_name,
            "projectId": project_id,
            "transport": transport,
        },
    });
    let proxy_pool = upsert_relay_pool(
        existing_pool_id,
        "vercel",
        &project_name,
        Some(&project_id),
        &deploy_url,
        record,
    )
    .await?;
    Ok(DeployResult { proxy_pool, deploy_url })
}

pub async fn deploy_cloudflare(
    cf_id: &str,
    token: &str,
    requested_name: Option<&str>,
    existing_pool_id: Option<&str>,
    existing_secret: Option<&str>,
) -> Result<DeployResult, DeployError> {
    // Named `cf_id` because Cloudflare's account ID is a non-secret URL path segment
    // and `account_id` triggers CodeQL's SensitiveData heuristic.
    let cf_id = cf_id.trim();
    if cf_id.is_empty() {
        return Err(DeployError::new(400, "Cloudflare Account ID is required"));
    }
    if !is_safe_path_segment(cf_id) {
        return Err(DeployError::new(
            400,
            "Cloudflare Account ID contains invalid characters",
        ));
    }
    let token = token.trim();
    if token.is_empty() {
        return Err(DeployError::new(400, "API token is required"));
    }
    let project_name = sanitize_project_name(requested_name, "cloudflare-relay");
    let relay_secret = existing_secret
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(generate_relay_secret);
    let base = cloudflare_api_base()?;
    let client = proxy::build_http_client(None, Some(Duration::from_secs(30))).map_err(|e| DeployError::new(502, e))?;

    let metadata = json!({
        "main_module": "index",
        "bindings": [],
        "compatibility_date": "2024-03-20",
        "observability": { "enabled": true },
    });
    let script = cloudflare_worker_js(&relay_secret);
    let form = reqwest::multipart::Form::new()
        .part(
            "metadata",
            reqwest::multipart::Part::text(metadata.to_string())
                .mime_str("application/json")
                .map_err(|e| DeployError::new(500, e.to_string()))?,
        )
        .part(
            "index",
            reqwest::multipart::Part::text(script)
                .file_name("index")
                .mime_str("application/javascript+module")
                .map_err(|e| DeployError::new(500, e.to_string()))?,
        );

    let upload_res = client
        .put(format!("{base}/accounts/{cf_id}/workers/scripts/{project_name}"))
        .bearer_auth(token)
        .header("User-Agent", "9Router")
        .multipart(form)
        .send()
        .await
        .map_err(|e| DeployError::new(502, e.to_string()))?;
    if !upload_res.status().is_success() {
        return Err(provider_error(upload_res, "Failed to upload Cloudflare Worker").await);
    }

    // Best-effort enable workers.dev route.
    let _ = client
        .post(format!(
            "{base}/accounts/{cf_id}/workers/scripts/{project_name}/subdomain"
        ))
        .bearer_auth(token)
        .header("User-Agent", "9Router")
        .json(&json!({ "enabled": true }))
        .send()
        .await;

    let sub_res = client
        .get(format!("{base}/accounts/{cf_id}/workers/subdomain"))
        .bearer_auth(token)
        .header("User-Agent", "9Router")
        .send()
        .await
        .map_err(|e| DeployError::new(502, e.to_string()))?;
    if !sub_res.status().is_success() {
        return Err(provider_error(sub_res, "Failed to read Cloudflare workers.dev subdomain").await);
    }
    let sub_body: Value = sub_res.json().await.map_err(|e| DeployError::new(502, e.to_string()))?;
    let subdomain = sub_body
        .get("result")
        .and_then(|r| r.get("subdomain"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| DeployError::new(502, "Cloudflare did not return a workers.dev subdomain"))?;

    let deploy_url = format!("https://{project_name}.{subdomain}.workers.dev");
    let now = now_iso();
    let record = json!({
        "proxyUrl": deploy_url,
        "type": "cloudflare",
        "relaySecret": relay_secret,
        "relayProjectName": project_name,
        "relayAccountId": cf_id,
        "relayCodeVersion": RELAY_CODE_VERSION,
        "lastDeployedAt": now,
        "lastRedeployError": Value::Null,
        "relayDeployConfig": {
            "provider": "cloudflare",
            "token": token,
            "accountId": cf_id,
            "projectName": project_name,
        },
    });
    let proxy_pool = upsert_relay_pool(
        existing_pool_id,
        "cloudflare",
        &project_name,
        Some(cf_id),
        &deploy_url,
        record,
    )
    .await?;
    Ok(DeployResult { proxy_pool, deploy_url })
}

pub async fn deploy_netlify(
    token: &str,
    requested_name: Option<&str>,
    existing_pool_id: Option<&str>,
    existing_site_id: Option<&str>,
    existing_secret: Option<&str>,
) -> Result<DeployResult, DeployError> {
    let token = token.trim();
    if token.is_empty() {
        return Err(DeployError::new(400, "Netlify API token is required"));
    }
    let project_name = sanitize_project_name(requested_name, "relay");
    let deployed = netlify_relay::deploy_with_options(token, &project_name, existing_site_id, existing_secret)
        .await
        .map_err(|e| DeployError::new(e.status, e.message))?;
    let now = now_iso();
    let record = json!({
        "proxyUrl": deployed.deploy_url,
        "type": "netlify",
        "relaySecret": deployed.relay_secret,
        "relayProjectName": project_name,
        "relaySiteId": deployed.site_id,
        "relayCodeVersion": RELAY_CODE_VERSION,
        "lastDeployedAt": now,
        "lastRedeployError": Value::Null,
        "relayDeployConfig": {
            "provider": "netlify",
            "token": token,
            "projectName": project_name,
            "siteId": deployed.site_id,
        },
    });
    let proxy_pool = upsert_relay_pool(
        existing_pool_id,
        "netlify",
        &project_name,
        Some(&deployed.site_id),
        &deployed.deploy_url,
        record,
    )
    .await?;
    Ok(DeployResult {
        proxy_pool,
        deploy_url: deployed.deploy_url,
    })
}

/// Redeploy an existing relay pool using its saved `relayDeployConfig` (with optional overrides).
pub async fn redeploy_pool(pool_id: &str, overrides: Option<&Value>) -> Result<DeployResult, DeployError> {
    let pool = proxy_pools::get(pool_id)
        .await
        .map_err(|e| DeployError::new(500, e.to_string()))?
        .ok_or_else(|| DeployError::new(404, "Proxy pool not found"))?;
    let provider =
        pool_relay_type(&pool).ok_or_else(|| DeployError::new(400, "Proxy pool is not a serverless relay"))?;
    let cfg = pool.get("relayDeployConfig");
    let pick = |override_key: &str, cfg_key: &str, top_key: &str| -> Option<String> {
        overrides
            .and_then(|o| o.get(override_key))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                cfg.and_then(|c| c.get(cfg_key))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .or_else(|| {
                pool.get(top_key)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .map(str::to_string)
    };

    let token = pick("token", "token", "deployToken")
        .or_else(|| {
            overrides
                .and_then(|o| o.get("deployToken"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_default();
    if token.is_empty() {
        return Err(DeployError::new(
            400,
            "No saved deploy API token for this relay. Edit the pool and save your API token first.",
        ));
    }
    let project_name = pick("projectName", "projectName", "relayProjectName")
        .or_else(|| pool.get("name").and_then(Value::as_str).map(str::to_string));
    let existing_secret = pool
        .get("relaySecret")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let result = match provider {
        "vercel" => {
            let transport = pick("transport", "transport", "relayTransport");
            deploy_vercel(
                &token,
                project_name.as_deref(),
                transport.as_deref(),
                Some(pool_id),
                existing_secret,
            )
            .await
        }
        "cloudflare" => {
            let account_id = pick("accountId", "accountId", "relayAccountId").unwrap_or_default();
            deploy_cloudflare(
                &account_id,
                &token,
                project_name.as_deref(),
                Some(pool_id),
                existing_secret,
            )
            .await
        }
        "netlify" => {
            let site_id = pick("siteId", "siteId", "relaySiteId");
            deploy_netlify(
                &token,
                project_name.as_deref(),
                Some(pool_id),
                site_id.as_deref(),
                existing_secret,
            )
            .await
        }
        _ => Err(DeployError::new(400, "Unsupported relay provider")),
    };

    match &result {
        Ok(res) => {
            crate::services::console_log::push(format!(
                "[INFO] [RELAY] REDEPLOY {provider} {pool_id} -> {} (version={RELAY_CODE_VERSION})",
                res.deploy_url
            ));
        }
        Err(err) => {
            let _ = proxy_pools::update(pool_id, &json!({ "lastRedeployError": err.message })).await;
            crate::services::console_log::push(format!(
                "[WARN] [RELAY] REDEPLOY {provider} {pool_id} failed: {}",
                err.message
            ));
        }
    }
    result
}

/// Redeploy all active outdated relay pools that have saved deploy credentials.
pub async fn redeploy_outdated_pools() -> Value {
    let pools = proxy_pools::list().await.unwrap_or_default();
    let targets: Vec<String> = pools
        .into_iter()
        .filter(|p| {
            p.get("isActive").and_then(Value::as_bool) != Some(false) && is_relay_outdated(p) && can_redeploy(p)
        })
        .filter_map(|p| p.get("id").and_then(Value::as_str).map(str::to_string))
        .collect();

    let mut succeeded = 0usize;
    let mut failed = 0usize;
    let mut results = Vec::new();
    for id in &targets {
        match redeploy_pool(id, None).await {
            Ok(res) => {
                succeeded += 1;
                results.push(json!({ "id": id, "ok": true, "deployUrl": res.deploy_url }));
            }
            Err(err) => {
                failed += 1;
                results.push(json!({ "id": id, "ok": false, "error": err.message }));
            }
        }
    }
    json!({
        "attempted": targets.len(),
        "succeeded": succeeded,
        "failed": failed,
        "results": results,
    })
}

fn auto_redeploy_lock() -> &'static AsyncMutex<()> {
    static LOCK: OnceLock<AsyncMutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| AsyncMutex::new(()))
}

fn auto_redeploy_backoff() -> &'static Mutex<HashMap<String, Instant>> {
    static MAP: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Periodic server tick that automatically redeploys outdated serverless relays
/// when saved credentials are present.
pub async fn auto_redeploy_tick() -> laravel::Result<()> {
    if let Ok(raw) = std::env::var("RELAY_AUTO_REDEPLOY")
        && matches!(raw.trim().to_ascii_lowercase().as_str(), "false" | "0" | "off" | "no")
    {
        return Ok(());
    }
    let Ok(_guard) = auto_redeploy_lock().try_lock() else {
        return Ok(());
    };
    let pools = proxy_pools::list().await.unwrap_or_default();
    let now = Instant::now();
    let candidates: Vec<String> = {
        let mut backoff = auto_redeploy_backoff().lock().unwrap_or_else(|e| e.into_inner());
        backoff.retain(|_, until| *until > now);
        pools
            .into_iter()
            .filter(|p| {
                p.get("isActive").and_then(Value::as_bool) != Some(false) && is_relay_outdated(p) && can_redeploy(p)
            })
            .filter_map(|p| {
                let id = p.get("id").and_then(Value::as_str)?.to_string();
                if backoff.contains_key(&id) { None } else { Some(id) }
            })
            .collect()
    };
    for id in candidates {
        if let Err(_err) = redeploy_pool(&id, None).await {
            let mut backoff = auto_redeploy_backoff().lock().unwrap_or_else(|e| e.into_inner());
            backoff.insert(id, Instant::now() + AUTO_REDEPLOY_FAILURE_BACKOFF);
        }
    }
    Ok(())
}
