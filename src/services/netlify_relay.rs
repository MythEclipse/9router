use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::services::storage::proxy_pools;

const DEFAULT_API: &str = "https://api.netlify.com/api/v1";
const FUNCTION_NAME: &str = "relay";

fn api_base() -> String {
    std::env::var("NETLIFY_API_BASE")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_API.to_string())
}

fn relay_code(secret: &str) -> String {
    format!(
        r##"const crypto = require("crypto");
const RELAY_SECRET = {secret_json};
const DROP_REQUEST = [
  "x-relay-target", "x-relay-path", "x-relay-secret", "host",
  "connection", "keep-alive", "proxy-connection", "te", "trailer",
  "transfer-encoding", "upgrade", "forwarded", "x-invocation-id"
];
const DROP_PREFIX = ["x-vercel-", "x-forwarded-", "x-real-ip", "x-nf-", "cf-"];
const DROP_RESPONSE = ["content-encoding", "content-length", "connection", "keep-alive", "transfer-encoding"];
exports.handler = async (event) => {{
  const headers = {{}};
  for (const [key, value] of Object.entries(event.headers || {{}})) headers[key.toLowerCase()] = value;
  const provided = String(headers["x-relay-secret"] || "");
  const a = Buffer.from(provided);
  const b = Buffer.from(RELAY_SECRET);
  if (RELAY_SECRET && (a.length !== b.length || !crypto.timingSafeEqual(a, b))) {{
    return {{ statusCode: 401, headers: {{ "content-type": "application/json" }}, body: JSON.stringify({{ error: "Unauthorized relay request" }}) }};
  }}
  const target = headers["x-relay-target"];
  const relayPath = headers["x-relay-path"] || "/";
  if (!target) return {{ statusCode: 400, headers: {{ "content-type": "application/json" }}, body: JSON.stringify({{ error: "Missing x-relay-target header" }}) }};
  if (!/^https?:\/\//i.test(target)) return {{ statusCode: 400, headers: {{ "content-type": "application/json" }}, body: JSON.stringify({{ error: "Invalid target scheme" }}) }};
  const targetUrl = target.replace(/\/$/, "") + relayPath;
  const forwardHeaders = {{}};
  for (const [key, value] of Object.entries(event.headers || {{}})) {{
    const lower = key.toLowerCase();
    if (DROP_REQUEST.includes(lower) || DROP_PREFIX.some((p) => lower.startsWith(p))) continue;
    forwardHeaders[key] = value;
  }}
  try {{
    const upstream = await fetch(targetUrl, {{
      method: event.httpMethod,
      headers: forwardHeaders,
      body: event.httpMethod !== "GET" && event.httpMethod !== "HEAD" && event.body
        ? event.isBase64Encoded ? Buffer.from(event.body, "base64") : event.body
        : undefined,
    }});
    const responseHeaders = {{}};
    upstream.headers.forEach((value, key) => {{
      if (!DROP_RESPONSE.includes(key.toLowerCase())) responseHeaders[key] = value;
    }});
    const contentType = upstream.headers.get("content-type") || "";
    const isText = /^(text\/|[^;]*json|[^;]*event-stream|[^;]*javascript|[^;]*xml|[^;]*urlencoded)/i.test(contentType);
    const rawBody = Buffer.from(await upstream.arrayBuffer());
    return {{
      statusCode: upstream.status,
      headers: responseHeaders,
      body: isText ? rawBody.toString("utf8") : rawBody.toString("base64"),
      isBase64Encoded: !isText,
    }};
  }} catch (error) {{
    return {{ statusCode: 502, headers: {{ "content-type": "application/json" }}, body: JSON.stringify({{ error: error.message || "Relay fetch failed" }}) }};
  }}
}};
"##,
        secret_json = serde_json::to_string(secret).unwrap_or_else(|_| "\"\"".to_string())
    )
}

#[derive(Debug)]
pub struct DeployError {
    pub status: u16,
    pub message: String,
}

pub struct DeployResult {
    pub proxy_pool: Value,
    pub deploy_url: String,
}

pub struct DeployedSite {
    pub site_id: String,
    pub deploy_url: String,
    pub relay_secret: String,
}

pub async fn deploy_with_options(
    token: &str,
    name: &str,
    existing_site_id: Option<&str>,
    existing_secret: Option<&str>,
) -> Result<DeployedSite, DeployError> {
    let api = api_base();
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(internal_error)?;
    let headers = |request: reqwest::RequestBuilder| {
        request
            .bearer_auth(token)
            .header("User-Agent", "9Router")
            .header("Content-Type", "application/json")
    };

    let (site_id, site_url) = if let Some(sid) = existing_site_id.map(str::trim).filter(|s| !s.is_empty()) {
        let site_response = headers(client.get(format!("{api}/sites/{sid}")))
            .send()
            .await
            .map_err(internal_error)?;
        if !site_response.status().is_success() {
            return Err(upstream_error(site_response, "Failed to fetch Netlify site").await);
        }
        let site: Value = site_response.json().await.map_err(internal_error)?;
        let url = site
            .get("ssl_url")
            .or_else(|| site.get("url"))
            .and_then(Value::as_str)
            .filter(|url| !url.is_empty())
            .ok_or_else(|| failure(502, "Netlify site has no URL"))?
            .to_string();
        (sid.to_string(), url)
    } else {
        let site_response = headers(client.post(format!("{api}/sites")))
            .json(&json!({ "name": name }))
            .send()
            .await
            .map_err(internal_error)?;
        if !site_response.status().is_success() {
            let mut error = upstream_error(site_response, "Failed to create Netlify site").await;
            if error.status == 422 {
                error.status = 409;
                error.message = format!(
                    "{} Site name \"{name}\" may already be taken; choose another name.",
                    error.message
                );
            }
            return Err(error);
        }
        let site: Value = site_response.json().await.map_err(internal_error)?;
        let sid = site
            .get("id")
            .or_else(|| site.get("site_id"))
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| failure(502, "Netlify did not return a site id"))?
            .to_string();
        let url = site
            .get("ssl_url")
            .or_else(|| site.get("url"))
            .and_then(Value::as_str)
            .filter(|url| !url.is_empty())
            .ok_or_else(|| failure(502, "Netlify created a site without returning its URL"))?
            .to_string();
        (sid, url)
    };

    let relay_secret = existing_secret
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple()));
    let zip = relay_zip(&relay_secret);
    let hash = hex::encode(Sha256::digest(&zip));
    let deploy_response = headers(client.post(format!("{api}/sites/{site_id}/deploys")))
        .json(&json!({ "functions": { FUNCTION_NAME: hash } }))
        .send()
        .await
        .map_err(internal_error)?;
    if !deploy_response.status().is_success() {
        return Err(upstream_error(deploy_response, "Failed to create Netlify deploy").await);
    }
    let deployment: Value = deploy_response.json().await.map_err(internal_error)?;
    let deploy_id = deployment
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| failure(502, "Netlify did not return a deploy id"))?;
    let required = deployment
        .get("required_functions")
        .and_then(Value::as_array)
        .is_some_and(|items| items.iter().any(|item| item.as_str() == Some(&hash)));
    if required {
        let upload_response = client
            .put(format!(
                "{api}/deploys/{deploy_id}/functions/{FUNCTION_NAME}?runtime=js"
            ))
            .bearer_auth(token)
            .header("User-Agent", "9Router")
            .header("Content-Type", "application/octet-stream")
            .body(zip)
            .send()
            .await
            .map_err(internal_error)?;
        if !upload_response.status().is_success() {
            return Err(upstream_error(upload_response, "Failed to upload the relay function").await);
        }
    }

    let interval = crate::services::relay_deploy::poll_interval();
    let started = tokio::time::Instant::now();
    loop {
        let response = client
            .get(format!("{api}/deploys/{deploy_id}"))
            .bearer_auth(token)
            .header("User-Agent", "9Router")
            .send()
            .await
            .map_err(internal_error)?;
        if !response.status().is_success() {
            return Err(upstream_error(response, "Failed to check Netlify deploy status").await);
        }
        let state: Value = response.json().await.map_err(internal_error)?;
        match state.get("state").and_then(Value::as_str) {
            Some("ready") => break,
            Some("error") => {
                let message = state
                    .get("error_message")
                    .and_then(Value::as_str)
                    .unwrap_or("Netlify deploy failed");
                return Err(failure(502, message));
            }
            _ if started.elapsed() < Duration::from_secs(120) => {
                tokio::time::sleep(interval).await;
            }
            _ => return Err(failure(504, "Netlify deploy timed out")),
        }
    }

    let deploy_url = format!("{}/.netlify/functions/relay", site_url.trim_end_matches('/'));
    Ok(DeployedSite {
        site_id,
        deploy_url,
        relay_secret,
    })
}

pub async fn deploy(token: &str, name: &str) -> Result<DeployResult, DeployError> {
    let deployed = deploy_with_options(token, name, None, None).await?;
    let proxy_pool = proxy_pools::create(&json!({
        "name": name,
        "proxyUrl": deployed.deploy_url,
        "relaySecret": deployed.relay_secret,
        "relayProjectName": name,
        "relaySiteId": deployed.site_id,
        "type": "netlify",
        "noProxy": crate::services::gateway::proxy::DEFAULT_NO_PROXY,
        "isActive": true,
        "strictProxy": false,
        "relayCodeVersion": crate::services::relay_deploy::RELAY_CODE_VERSION,
        "relayDeployConfig": {
            "provider": "netlify",
            "token": token,
            "projectName": name,
            "siteId": deployed.site_id,
        },
    }))
    .await
    .map_err(|error| failure(500, &error.to_string()))?;
    Ok(DeployResult {
        proxy_pool,
        deploy_url: deployed.deploy_url,
    })
}

fn relay_zip(secret: &str) -> Vec<u8> {
    let name = b"relay.js";
    let script = relay_code(secret);
    let content = script.as_bytes();
    let checksum = crc32(content);
    let mut local = Vec::new();
    push_u32(&mut local, 0x0403_4b50);
    push_u16(&mut local, 20);
    push_u16(&mut local, 0x0800);
    push_u16(&mut local, 0);
    push_u16(&mut local, 0);
    push_u16(&mut local, 0);
    push_u32(&mut local, checksum);
    push_u32(&mut local, content.len() as u32);
    push_u32(&mut local, content.len() as u32);
    push_u16(&mut local, name.len() as u16);
    push_u16(&mut local, 0);
    local.extend_from_slice(name);
    local.extend_from_slice(content);

    let mut central = Vec::new();
    push_u32(&mut central, 0x0201_4b50);
    push_u16(&mut central, 20);
    push_u16(&mut central, 20);
    push_u16(&mut central, 0x0800);
    push_u16(&mut central, 0);
    push_u16(&mut central, 0);
    push_u16(&mut central, 0);
    push_u32(&mut central, checksum);
    push_u32(&mut central, content.len() as u32);
    push_u32(&mut central, content.len() as u32);
    push_u16(&mut central, name.len() as u16);
    push_u16(&mut central, 0);
    push_u16(&mut central, 0);
    push_u16(&mut central, 0);
    push_u16(&mut central, 0);
    push_u32(&mut central, 0);
    push_u32(&mut central, 0);
    central.extend_from_slice(name);

    let mut zip = local;
    let central_offset = zip.len() as u32;
    zip.extend_from_slice(&central);
    push_u32(&mut zip, 0x0605_4b50);
    push_u16(&mut zip, 0);
    push_u16(&mut zip, 0);
    push_u16(&mut zip, 1);
    push_u16(&mut zip, 1);
    push_u32(&mut zip, central.len() as u32);
    push_u32(&mut zip, central_offset);
    push_u16(&mut zip, 0);
    zip
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffff;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                0xedb8_8320 ^ (crc >> 1)
            } else {
                crc >> 1
            };
        }
    }
    crc ^ 0xffff_ffff
}

fn push_u16(target: &mut Vec<u8>, value: u16) {
    target.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(target: &mut Vec<u8>, value: u32) {
    target.extend_from_slice(&value.to_le_bytes());
}

async fn upstream_error(response: reqwest::Response, fallback: &str) -> DeployError {
    let status = response.status().as_u16();
    let data = response.json::<Value>().await.unwrap_or_else(|_| json!({}));
    let message = data
        .get("message")
        .or_else(|| data.get("error"))
        .and_then(Value::as_str)
        .unwrap_or(fallback);
    failure(status, message)
}

fn internal_error(error: impl std::fmt::Display) -> DeployError {
    failure(502, &error.to_string())
}

fn failure(status: u16, message: &str) -> DeployError {
    DeployError {
        status,
        message: message.to_string(),
    }
}
