use laravel::http::Request;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::gateway::{proxy, vpn_rotation};
use crate::services::storage::{now_iso, providers as provider_store, proxy_pools as store};

fn redact_pool(mut pool: Value) -> Value {
    if let Some(map) = pool.as_object_mut() {
        map.remove("relaySecret");
        for field in ["proxyUrl", "url", "proxy"] {
            if let Some(raw) = map.get(field).and_then(Value::as_str).map(str::to_string) {
                let redacted = proxy::redact_proxy_url(&raw);
                map.insert(field.to_string(), json!(redacted));
            }
        }
    }
    pool
}

fn count_bound_connections(connections: &[Value], pool_id: &str) -> usize {
    connections
        .iter()
        .filter(|c| {
            let pid = c
                .get("providerSpecificData")
                .and_then(|d| d.get("proxyPoolId"))
                .or_else(|| c.get("proxyPoolId"))
                .and_then(Value::as_str);
            pid == Some(pool_id)
        })
        .count()
}

pub async fn index(request: Request) -> laravel::Result<Json<Value>> {
    let q: std::collections::HashMap<String, String> = request
        .uri()
        .query()
        .map(|s| {
            url::form_urlencoded::parse(s.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect()
        })
        .unwrap_or_default();
    let is_active_filter = q.get("isActive").map(String::as_str);
    let connections = provider_store::list().await.unwrap_or_default();

    let mut pools: Vec<Value> = store::list()
        .await?
        .into_iter()
        .filter(|p| match is_active_filter {
            Some("true") => p.get("isActive").and_then(Value::as_bool) != Some(false),
            Some("false") => p.get("isActive").and_then(Value::as_bool) == Some(false),
            _ => true,
        })
        .map(|mut p| {
            let id = p.get("id").and_then(Value::as_str).unwrap_or("").to_string();
            let count = count_bound_connections(&connections, &id);
            if let Some(map) = p.as_object_mut() {
                map.insert("boundConnectionCount".into(), json!(count));
            }
            p
        })
        .map(redact_pool)
        .collect();
    let _ = &mut pools;
    Ok(Json(json!({ "proxyPools": pools })))
}

pub async fn store(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    if let Some(id) = body.get("id").and_then(Value::as_str)
        && let Some(updated) = store::update(id, &body).await?
    {
        return Ok(Response::new(Json(json!({ "proxyPool": redact_pool(updated) }))));
    }
    let created = store::create(&body).await?;
    Ok(Response::new(Json(json!({ "proxyPool": redact_pool(created) }))).with_status(201))
}

pub async fn show(Params(id): Params<String>) -> laravel::Result<Response> {
    match store::get(&id).await? {
        Some(pool) => Ok(Response::new(Json(redact_pool(pool)))),
        None => Ok(Response::new(Json(json!({ "error": "Proxy pool not found" }))).with_status(404)),
    }
}

pub async fn update(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    match store::update(&id, &body).await? {
        Some(pool) => Ok(Response::new(Json(redact_pool(pool)))),
        None => Ok(Response::new(Json(json!({ "error": "Proxy pool not found" }))).with_status(404)),
    }
}

pub async fn destroy(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let force = request
        .uri()
        .query()
        .is_some_and(|q| q.split('&').any(|kv| kv == "force=true" || kv == "force=1"));
    if !force {
        let connections = provider_store::list().await.unwrap_or_default();
        let bound = count_bound_connections(&connections, &id);
        if bound > 0 {
            return Ok(Response::new(Json(json!({
                "error": "Proxy pool is still bound to connections",
                "boundConnectionCount": bound,
            })))
            .with_status(409));
        }
    }
    if store::delete(&id).await? {
        Ok(Response::new(Json(json!({ "ok": true }))))
    } else {
        Ok(Response::new(Json(json!({ "error": "Proxy pool not found" }))).with_status(404))
    }
}

/// `POST /api/proxy-pools/bulk` — create multiple proxy pools at once.
pub async fn bulk(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let items = body
        .get("pools")
        .and_then(Value::as_array)
        .cloned()
        .or_else(|| body.as_array().cloned())
        .unwrap_or_default();
    let mut created = Vec::new();
    for item in items {
        if let Ok(record) = store::create(&item).await {
            created.push(record);
        }
    }
    Ok(Response::new(Json(json!({ "created": created, "count": created.len() }))).with_status(201))
}

pub async fn bulk_destroy(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let pools = store::list().await?;
    let ids: Vec<String> = if body.get("all").and_then(Value::as_bool) == Some(true) {
        pools
            .iter()
            .filter_map(|pool| pool.get("id").and_then(Value::as_str).map(str::to_string))
            .collect()
    } else {
        body.get("ids")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect()
    };
    if ids.is_empty() {
        return Ok(Response::new(Json(json!({ "error": "No proxy pools selected" }))).with_status(400));
    }
    let mut deleted_count = 0;
    for id in ids {
        if store::delete(&id).await? {
            deleted_count += 1;
        }
    }
    Ok(Response::new(Json(json!({ "deletedCount": deleted_count }))))
}

pub async fn netlify_deploy(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let token = body.get("netlifyToken").and_then(Value::as_str).unwrap_or("").trim();
    if token.is_empty() {
        return Ok(Response::new(Json(json!({ "error": "Netlify API token is required" }))).with_status(400));
    }
    let requested_name = body
        .get("projectName")
        .or_else(|| body.get("siteName"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let name = sanitize_netlify_name(requested_name);
    match crate::services::netlify_relay::deploy(token, &name).await {
        Ok(deployment) => Ok(Response::new(Json(json!({
            "proxyPool": deployment.proxy_pool,
            "deployUrl": deployment.deploy_url,
        })))
        .with_status(201)),
        Err(error) => Ok(Response::new(Json(json!({ "error": error.message }))).with_status(error.status)),
    }
}

fn sanitize_netlify_name(raw: &str) -> String {
    let cleaned = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' {
                character
            } else {
                '-'
            }
        })
        .collect::<String>();
    let cleaned = cleaned.trim_matches('-').to_string();
    if cleaned.is_empty() {
        format!("relay-{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
    } else {
        cleaned
    }
}

/// `POST /api/proxy-pools/{id}/test` — test a stored proxy pool URL against an
/// upstream endpoint, verify its egress IP, and persist the test result.
pub async fn test(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let Some(pool) = store::get(&id).await? else {
        return Ok(Response::new(Json(json!({ "ok": false, "error": "Proxy pool not found" }))).with_status(404));
    };
    let Some(url) = proxy::pool_proxy_url(&pool) else {
        return Ok(Response::new(Json(
            json!({ "ok": false, "error": "Proxy pool has no proxyUrl" }),
        )));
    };
    let target = body
        .get("targetUrl")
        .or_else(|| body.get("testUrl"))
        .or_else(|| body.get("target"))
        .and_then(Value::as_str)
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
        .map(str::to_string)
        .or_else(|| {
            body.get("provider")
                .and_then(Value::as_str)
                .and_then(crate::services::gateway::providers::find)
                .and_then(crate::services::gateway::providers::base_url)
                .map(str::to_string)
        })
        .unwrap_or_else(|| {
            std::env::var("PROXY_TEST_URL")
                .ok()
                .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
                .unwrap_or_else(|| "https://google.com/".to_string())
        });
    let host_ip_hint = body.get("hostIp").and_then(Value::as_str);
    if let Err(error) = proxy::validate_public_url(&target).await {
        return Ok(Response::new(Json(json!({ "ok": false, "error": error }))).with_status(400));
    }

    let outcome = proxy::probe_relay_pool(&pool, &url, &target, host_ip_hint, None).await;
    let tested_at = now_iso();
    let patch = json!({
        "testStatus": if outcome.ok { "active" } else { "error" },
        "lastTestedAt": tested_at,
        "lastError": if outcome.ok { Value::Null } else { json!(outcome.error.clone().unwrap_or_else(|| "Proxy test failed".to_string())) },
        "egressIp": outcome.egress_ip,
        "egressChanged": outcome.egress_changed,
        "lastLatencyMs": outcome.elapsed_ms,
        "latencyMs": outcome.elapsed_ms,
        "isActive": outcome.ok,
    });
    if outcome.ok {
        proxy::record_proxy_latency(&id, outcome.elapsed_ms);
    }
    let _ = store::update(&id, &patch).await;

    let pool_name = pool.get("name").and_then(Value::as_str).unwrap_or(&id);
    let level = if outcome.ok { "INFO" } else { "WARN" };
    crate::services::console_log::push(format!(
        "[{level}] [PROXY] TEST {pool_name} ({}) -> {} ({}ms) egress={} changed={}",
        proxy::redact_proxy_url(&url),
        outcome
            .status
            .map(|s| s.to_string())
            .unwrap_or_else(|| "ERR".to_string()),
        outcome.elapsed_ms,
        outcome.egress_ip.as_deref().unwrap_or("unknown"),
        outcome
            .egress_changed
            .map(|b| b.to_string())
            .unwrap_or_else(|| "null".to_string()),
    ));

    Ok(Response::new(Json(json!({
        "ok": outcome.ok,
        "target": target,
        "status": outcome.status,
        "statusText": outcome.status_text,
        "elapsedMs": outcome.elapsed_ms,
        "latencyMs": outcome.elapsed_ms,
        "egressIp": outcome.egress_ip,
        "egressIpError": outcome.egress_ip_error,
        "hostIp": outcome.host_ip,
        "egressChanged": outcome.egress_changed,
        "testedAt": tested_at,
        "error": outcome.error,
    }))))
}

/// `POST /api/proxy-pools/{id}/rotate` — manually trigger VPN exit rotation via `vpnRotateUrl`.
pub async fn rotate(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let Some(pool) = store::get(&id).await? else {
        return Ok(Response::new(Json(json!({ "ok": false, "error": "Proxy pool not found" }))).with_status(404));
    };
    if !vpn_rotation::is_rotatable_pool(&pool) {
        return Ok(Response::new(Json(json!({
            "ok": false,
            "error": "Proxy pool has no vpnRotateUrl configured",
        })))
        .with_status(400));
    }
    let reason = body
        .get("reason")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("manual");
    let result = vpn_rotation::rotate_vpn_exit(&pool, reason).await;
    let pool_name = pool.get("name").and_then(Value::as_str).unwrap_or(&id);
    let level = if result.ok { "INFO" } else { "WARN" };
    crate::services::console_log::push(format!(
        "[{level}] [PROXY] VPN ROTATE {pool_name} -> ok={} oldIp={} newIp={} profile={}",
        result.ok,
        result.old_ip.as_deref().unwrap_or("-"),
        result.new_ip.as_deref().unwrap_or("-"),
        result.profile.as_deref().unwrap_or("-"),
    ));
    if result.ok {
        let mut patch = serde_json::Map::new();
        if let Some(ref ip) = result.new_ip {
            patch.insert("egressIp".into(), json!(ip));
        }
        if let Some(ref prof) = result.profile {
            patch.insert("vpnProfile".into(), json!(prof));
        }
        if let Some(ms) = result.latency_ms {
            patch.insert("lastLatencyMs".into(), json!(ms));
            patch.insert("latencyMs".into(), json!(ms));
            proxy::record_proxy_latency(&id, ms);
        }
        if !patch.is_empty() {
            let _ = store::update(&id, &Value::Object(patch)).await;
        }
    }
    let status = if result.ok { 200 } else { 502 };
    Ok(Response::new(Json(json!({
        "ok": result.ok,
        "fromCooldown": result.from_cooldown,
        "oldIp": result.old_ip,
        "newIp": result.new_ip,
        "profile": result.profile,
        "latencyMs": result.latency_ms,
        "error": result.error,
    })))
    .with_status(status))
}
