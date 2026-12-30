//! Quota Tracker service: reads per-connection usage/quota from upstream
//! provider APIs with TTL caching, proactive OAuth refresh, and 401 retry.

pub mod claude;
pub mod codex;
pub mod github;
pub mod google;
pub mod kiro;
pub mod providers_ext;

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::gateway::{oauth_refresh, providers as registry};
use crate::services::storage::{provider_nodes, providers as provider_store};

const DEFAULT_CACHE_TTL: Duration = Duration::from_secs(60);
const CLAUDE_CACHE_TTL: Duration = Duration::from_secs(300);

struct CacheEntry {
    payload: Value,
    expires_at: Instant,
}

fn cache() -> &'static Mutex<HashMap<String, CacheEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<String, CacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn get_cached(connection_id: &str) -> Option<Value> {
    let guard = cache().lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.get(connection_id)?;
    if entry.expires_at > Instant::now() {
        Some(entry.payload.clone())
    } else {
        None
    }
}

fn set_cached(connection_id: &str, provider: &str, payload: &Value) {
    if payload.get("quotas").is_none() {
        return;
    }
    let ttl = if provider == "claude" {
        CLAUDE_CACHE_TTL
    } else {
        DEFAULT_CACHE_TTL
    };
    let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.insert(
        connection_id.to_string(),
        CacheEntry {
            payload: payload.clone(),
            expires_at: Instant::now() + ttl,
        },
    );
}

/// Parse ISO/RFC3339 strings, `"%Y-%m-%d %H:%M:%S"` UTC strings, unix seconds,
/// and unix milliseconds into unix epoch milliseconds.
pub fn parse_timestamp_ms(val: &Value) -> Option<i64> {
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(trimmed) {
            return Some(dt.timestamp_millis());
        }
        if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S") {
            return Some(naive.and_utc().timestamp_millis());
        }
        if let Ok(num) = trimmed.parse::<i64>() {
            if num <= 0 {
                return None;
            }
            return Some(if num < 1_000_000_000_000 { num * 1000 } else { num });
        }
        return None;
    }
    if let Some(num) = val.as_i64() {
        if num <= 0 {
            return None;
        }
        return Some(if num < 1_000_000_000_000 { num * 1000 } else { num });
    }
    if let Some(num) = val.as_f64() {
        if !num.is_finite() || num <= 0.0 {
            return None;
        }
        let n = num as i64;
        return Some(if n < 1_000_000_000_000 { n * 1000 } else { n });
    }
    None
}

/// Normalize ISO strings, unix seconds, and unix milliseconds into RFC3339 strings.
pub fn parse_reset_time(val: &Value) -> Option<String> {
    if let Some(ms) = parse_timestamp_ms(val) {
        return chrono::DateTime::from_timestamp_millis(ms).map(|dt| dt.to_rfc3339());
    }
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

pub fn is_compatible_provider(provider: &str) -> bool {
    provider.starts_with("openai-compatible-") || provider.starts_with("anthropic-compatible-")
}

/// Eligibility check matching `domain/client-listing.ts::isUsageEligible`.
pub fn is_usage_eligible(provider: &str, auth_type: &str, node: Option<&Value>) -> bool {
    if is_compatible_provider(provider) {
        return node
            .and_then(|n| n.get("quotaEnabled"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
    }
    let Some(entry) = registry::find(provider) else {
        return false;
    };
    let supports_usage = entry
        .get("features")
        .and_then(|f| f.get("usage"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let supports_apikey = entry
        .get("features")
        .and_then(|f| f.get("usageApikey"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    supports_usage && (auth_type == "oauth" || supports_apikey)
}

pub fn build_client(
    proxy: Option<&crate::services::gateway::proxy::ProxyResolution>,
) -> crate::services::gateway::proxy::RelayClient {
    crate::services::gateway::proxy::RelayClient::new(proxy, Some(Duration::from_secs(25))).unwrap_or_default()
}

async fn dispatch_fetch(
    provider: &str,
    connection: &Value,
    node: Option<&Value>,
    client: &crate::services::gateway::proxy::RelayClient,
) -> Result<(u16, Value), String> {
    if is_compatible_provider(provider) {
        return providers_ext::fetch_custom_credits(client, connection, node).await;
    }
    match provider {
        "claude" => claude::fetch(client, connection).await,
        "codex" => codex::fetch(client, connection).await,
        "antigravity" => google::fetch_antigravity(client, connection).await,
        "gemini" | "gemini-cli" => google::fetch_gemini(client, connection).await,
        "github" => github::fetch(client, connection).await,
        "kiro" => kiro::fetch(client, connection).await,
        "deepseek" => providers_ext::fetch_deepseek(client, connection).await,
        "deepai-code" => providers_ext::fetch_deepai_code(client, connection).await,
        "codebuddy-cn" | "codebuddy-intl" => providers_ext::fetch_codebuddy(client, provider, connection).await,
        "kimi" => providers_ext::fetch_kimi(client, connection).await,
        "qoder" | "qoder-cn" => providers_ext::fetch_qoder(client, provider, connection).await,
        "cursor" => providers_ext::fetch_cursor(client, connection).await,
        "glm" | "glm-cn" => providers_ext::fetch_glm(client, provider, connection).await,
        "minimax" | "minimax-cn" | "minimax-code" | "minimax-code-global" => {
            providers_ext::fetch_minimax(client, provider, connection).await
        }
        "grok-cli" => providers_ext::fetch_grok_cli(client, connection).await,
        "ollama" => providers_ext::fetch_ollama(client, connection).await,
        "clinepass" => providers_ext::fetch_clinepass(client, connection).await,
        "zed" => providers_ext::fetch_zed(client, connection).await,
        "vercel-ai-gateway" => providers_ext::fetch_vercel(client, connection).await,
        "groq" => providers_ext::fetch_groq(client, connection).await,
        _ => Ok((
            200,
            json!({ "message": format!("Usage API not implemented for {provider}") }),
        )),
    }
}

/// Fetch live quota data for a stored provider connection.
pub async fn fetch_connection_quota(connection_id: &str, force: bool) -> laravel::Result<Response> {
    let Some(mut connection) = provider_store::get(connection_id).await? else {
        return Ok(Response::new(Json(json!({ "error": "Connection not found" }))).with_status(404));
    };

    let provider = connection
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let auth_type = connection
        .get("authType")
        .and_then(Value::as_str)
        .unwrap_or("oauth")
        .to_string();

    let node = if is_compatible_provider(&provider) {
        provider_nodes::list()
            .await?
            .into_iter()
            .find(|n| n.get("id").and_then(Value::as_str) == Some(provider.as_str()))
    } else {
        None
    };

    if !is_usage_eligible(&provider, &auth_type, node.as_ref()) {
        return Ok(Response::new(Json(
            json!({ "message": "Usage not available for this provider" }),
        )));
    }

    if !force && let Some(cached) = get_cached(connection_id) {
        return Ok(Response::new(Json(cached)));
    }

    let entry = registry::find(&provider);
    let target_hint = node
        .as_ref()
        .and_then(|n| n.get("baseUrl").and_then(Value::as_str))
        .or_else(|| {
            connection.get("baseUrl").and_then(Value::as_str).or_else(|| {
                connection
                    .get("providerSpecificData")
                    .and_then(|d| d.get("baseUrl"))
                    .and_then(Value::as_str)
            })
        })
        .or_else(|| entry.and_then(registry::base_url));
    let proxy =
        crate::services::gateway::proxy::resolve_proxy_for_request(&provider, Some(&connection), target_hint, &[])
            .await;
    if auth_type == "oauth"
        && let Some(refreshed) =
            oauth_refresh::refresh_if_needed(&provider, entry, &connection, false, proxy.as_ref()).await
    {
        connection = refreshed;
    }

    let client = build_client(proxy.as_ref());
    let (mut status, mut payload) = match dispatch_fetch(&provider, &connection, node.as_ref(), &client).await {
        Ok(res) => res,
        Err(err) => {
            return Ok(Response::new(Json(json!({ "message": err }))).with_status(200));
        }
    };

    // Retry once after force-refresh if upstream returned 401 for an OAuth connection with a refresh token.
    if status == 401
        && auth_type == "oauth"
        && connection
            .get("refreshToken")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
        && let Some(refreshed) =
            oauth_refresh::refresh_if_needed(&provider, entry, &connection, true, proxy.as_ref()).await
        && let Ok(retry_res) = dispatch_fetch(&provider, &refreshed, node.as_ref(), &client).await
    {
        status = retry_res.0;
        payload = retry_res.1;
    }

    if status == 200 {
        set_cached(connection_id, &provider, &payload);
        if let Some(quotas) = payload.get("quotas") {
            crate::services::gateway::account_rotation::prime_quota_observation(connection_id, &provider, quotas);
            crate::services::gateway::account_rotation::sync_codebuddy_paid_lock(connection_id, &provider).await;
        }
    }

    Ok(Response::new(Json(payload)).with_status(status))
}

/// Best-effort background refresh to prime the pooled quota cache after a 429.
pub async fn observe_connection_quota(connection_id: &str) {
    let _ = fetch_connection_quota(connection_id, true).await;
}

const PROACTIVE_QUOTA_MAX_AGE_MS: i64 = 5 * 60 * 1000;
const PROACTIVE_ATTEMPT_COOLDOWN: Duration = Duration::from_secs(60);
const COLD_PRIME_TIMEOUT: Duration = Duration::from_millis(2000);

fn proactive_attempts() -> &'static Mutex<HashMap<String, Instant>> {
    static ATTEMPTS: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    ATTEMPTS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Prime or refresh cached quota observations for usage-eligible connections.
///
/// On a cold cache (no eligible connection has an observation yet), awaits up
/// to `COLD_PRIME_TIMEOUT` in parallel so the first request already skips `<5%`
/// accounts; otherwise refreshes stale (>5m) observations in the background.
pub async fn prime_connections_if_needed(connections: &[Value], provider_id: &str) {
    if cfg!(test) || std::env::var("APP_ENV").as_deref() == Ok("testing") {
        return;
    }
    let node = if is_compatible_provider(provider_id) {
        provider_nodes::list()
            .await
            .ok()
            .and_then(|list| {
                list.into_iter()
                    .find(|n| n.get("id").and_then(Value::as_str) == Some(provider_id))
            })
    } else {
        None
    };

    let now = Instant::now();
    let mut to_refresh: Vec<String> = Vec::new();
    let mut any_warm = false;

    for conn in connections {
        let Some(conn_id) = conn.get("id").and_then(Value::as_str) else {
            continue;
        };
        let auth_type = conn.get("authType").and_then(Value::as_str).unwrap_or("oauth");
        if !is_usage_eligible(provider_id, auth_type, node.as_ref()) {
            continue;
        }
        if crate::services::gateway::account_rotation::has_fresh_quota_observation(
            conn_id,
            PROACTIVE_QUOTA_MAX_AGE_MS,
        ) {
            any_warm = true;
            continue;
        }
        if crate::services::gateway::account_rotation::has_fresh_quota_observation(conn_id, i64::MAX) {
            any_warm = true;
        }
        let mut guard = proactive_attempts().lock().unwrap_or_else(|e| e.into_inner());
        if guard
            .get(conn_id)
            .is_some_and(|last| now.duration_since(*last) < PROACTIVE_ATTEMPT_COOLDOWN)
        {
            continue;
        }
        guard.insert(conn_id.to_string(), now);
        to_refresh.push(conn_id.to_string());
    }

    if to_refresh.is_empty() {
        return;
    }

    if any_warm {
        for cid in to_refresh {
            laravel::task::spawn(async move {
                let _ = fetch_connection_quota(&cid, false).await;
            });
        }
    } else {
        let futs = to_refresh
            .into_iter()
            .map(|cid| async move {
                let _ = fetch_connection_quota(&cid, false).await;
            });
        let _ = tokio::time::timeout(COLD_PRIME_TIMEOUT, futures::future::join_all(futs)).await;
    }
}
