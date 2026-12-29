//! Provider-aware OAuth token refresh for gateway connections.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, USER_AGENT};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::services::gateway::kiro;

const EXPIRY_LEAD_SECS: i64 = 300;
const CODEBUDDY_UA: &str = "CLI/2.192.0 CodeBuddy/2.192.0";

fn refresh_locks() -> &'static Mutex<HashMap<String, Arc<Mutex<()>>>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
    LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

async fn connection_refresh_lock(connection_id: &str) -> Arc<Mutex<()>> {
    let mut map = refresh_locks().lock().await;
    map.entry(connection_id.to_string())
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

fn parse_expiry(value: &Value) -> Option<chrono::DateTime<chrono::Utc>> {
    if let Some(raw) = value.as_str() {
        let trimmed = raw.trim();
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(trimmed) {
            return Some(dt.with_timezone(&chrono::Utc));
        }
        if let Ok(num) = trimmed.parse::<i64>() {
            let millis = if num > 100_000_000_000 { num } else { num * 1000 };
            return chrono::DateTime::from_timestamp_millis(millis);
        }
    } else if let Some(num) = value.as_i64() {
        let millis = if num > 100_000_000_000 { num } else { num * 1000 };
        return chrono::DateTime::from_timestamp_millis(millis);
    }
    None
}

fn is_expiring(connection: &Value) -> bool {
    let Some(expires_val) = connection.get("expiresAt") else {
        return false;
    };
    let Some(expires) = parse_expiry(expires_val) else {
        return false;
    };
    expires <= chrono::Utc::now() + chrono::Duration::seconds(EXPIRY_LEAD_SECS)
}

fn build_client(
    proxy: Option<&crate::services::gateway::proxy::ProxyResolution>,
) -> crate::services::gateway::proxy::RelayClient {
    crate::services::gateway::proxy::RelayClient::new(proxy, Some(std::time::Duration::from_secs(20)))
        .unwrap_or_default()
}

fn provider_env(provider_id: &str, suffix: &str) -> Option<String> {
    let normalized: String = provider_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    std::env::var(format!("{normalized}_OAUTH_{suffix}"))
        .ok()
        .filter(|value| !value.trim().is_empty())
}

fn patch_from_tokens(
    access_token: &str,
    refresh_token: Option<&str>,
    expires_in: Option<i64>,
    api_key: Option<&str>,
) -> Value {
    let mut patch = json!({
        "accessToken": access_token,
        "lastRefreshAt": chrono::Utc::now().to_rfc3339(),
    });
    if let Some(map) = patch.as_object_mut() {
        if let Some(rt) = refresh_token
            && !rt.is_empty()
        {
            map.insert("refreshToken".into(), json!(rt));
        }
        if let Some(secs) = expires_in
            && secs > 0
        {
            map.insert(
                "expiresAt".into(),
                json!((chrono::Utc::now() + chrono::Duration::seconds(secs)).to_rfc3339()),
            );
            map.insert("expiresIn".into(), json!(secs));
        }
        if let Some(key) = api_key
            && !key.is_empty()
        {
            map.insert("apiKey".into(), json!(key));
        }
    }
    patch
}

async fn refresh_kiro(
    client: &crate::services::gateway::proxy::RelayClient,
    connection: &Value,
    refresh_token: &str,
) -> Option<Value> {
    let psd = connection.get("providerSpecificData");
    let auth_method = psd
        .and_then(|d| d.get("authMethod"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let client_id = psd
        .and_then(|d| d.get("clientId"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let client_secret = psd
        .and_then(|d| d.get("clientSecret"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let region = psd
        .and_then(|d| d.get("region"))
        .and_then(Value::as_str)
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 32
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
        .unwrap_or("us-east-1");

    let response = if let (Some(cid), Some(csec)) = (client_id, client_secret) {
        let endpoint = if auth_method == "idc" {
            format!("https://oidc.{region}.amazonaws.com/token")
        } else {
            "https://oidc.us-east-1.amazonaws.com/token".to_string()
        };
        client
            .post(&endpoint)
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json")
            .json(&json!({
                "clientId": cid,
                "clientSecret": csec,
                "refreshToken": refresh_token,
                "grantType": "refresh_token",
            }))
            .send()
            .await
            .ok()?
    } else {
        let (ua, amz_ua) = kiro::build_kiro_identity_headers(connection, "runtime");
        let mut req = client
            .post("https://prod.us-east-1.auth.desktop.kiro.dev/refreshToken")
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json")
            .header(USER_AGENT, ua);
        if let Ok(v) = HeaderValue::from_str(&amz_ua) {
            req = req.header(HeaderName::from_static("x-amz-user-agent"), v);
        }
        req.json(&json!({ "refreshToken": refresh_token })).send().await.ok()?
    };

    if !response.status().is_success() {
        return None;
    }
    let payload: Value = response.json().await.ok()?;
    let access_token = payload
        .get("accessToken")
        .or_else(|| payload.get("access_token"))
        .and_then(Value::as_str)?;
    let new_refresh = payload
        .get("refreshToken")
        .or_else(|| payload.get("refresh_token"))
        .and_then(Value::as_str);
    let expires_in = payload
        .get("expiresIn")
        .or_else(|| payload.get("expires_in"))
        .and_then(Value::as_i64);
    Some(patch_from_tokens(access_token, new_refresh, expires_in, None))
}

async fn refresh_codex(
    client: &crate::services::gateway::proxy::RelayClient,
    entry: Option<&Value>,
    refresh_token: &str,
) -> Option<Value> {
    let client_id = entry
        .and_then(|e| e.get("oauth"))
        .and_then(|o| o.get("clientId"))
        .and_then(Value::as_str)
        .unwrap_or("app_EMoamEEZ73f0CkXaXp7hrann");
    let token_url = entry
        .and_then(|e| e.get("oauth"))
        .and_then(|o| o.get("tokenUrl"))
        .and_then(Value::as_str)
        .unwrap_or("https://auth.openai.com/oauth/token");

    let response = client
        .post(token_url)
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json")
        .json(&json!({
            "client_id": client_id,
            "grant_type": "refresh_token",
            "refresh_token": refresh_token,
        }))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let payload: Value = response.json().await.ok()?;
    let access_token = payload.get("access_token").and_then(Value::as_str)?;
    Some(patch_from_tokens(
        access_token,
        payload.get("refresh_token").and_then(Value::as_str),
        payload.get("expires_in").and_then(Value::as_i64),
        None,
    ))
}

async fn refresh_google(
    client: &crate::services::gateway::proxy::RelayClient,
    entry: Option<&Value>,
    refresh_token: &str,
) -> Option<Value> {
    let transport = entry.and_then(|e| e.get("transport"));
    let client_id = transport.and_then(|t| t.get("clientId")).and_then(Value::as_str)?;
    let client_secret = transport
        .and_then(|t| t.get("clientSecret"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let response = client
        .post("https://oauth2.googleapis.com/token")
        .header(ACCEPT, "application/json")
        .form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", client_id),
            ("client_secret", client_secret),
        ])
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let payload: Value = response.json().await.ok()?;
    let access_token = payload.get("access_token").and_then(Value::as_str)?;
    Some(patch_from_tokens(
        access_token,
        payload.get("refresh_token").and_then(Value::as_str),
        payload.get("expires_in").and_then(Value::as_i64),
        None,
    ))
}

async fn refresh_codebuddy(
    client: &crate::services::gateway::proxy::RelayClient,
    provider_id: &str,
    entry: Option<&Value>,
    refresh_token: &str,
) -> Option<Value> {
    let domain = if provider_id == "codebuddy-cn" {
        "copilot.tencent.com"
    } else {
        "www.codebuddy.ai"
    };
    let default_url = format!("https://{domain}/v2/plugin/auth/token/refresh");
    let refresh_url = entry
        .and_then(|e| e.get("oauth"))
        .and_then(|o| o.get("refreshUrl"))
        .and_then(Value::as_str)
        .unwrap_or(&default_url);

    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    headers.insert(USER_AGENT, HeaderValue::from_static(CODEBUDDY_UA));
    headers.insert(
        HeaderName::from_static("x-requested-with"),
        HeaderValue::from_static("XMLHttpRequest"),
    );
    if let Ok(v) = HeaderValue::from_str(domain) {
        headers.insert(HeaderName::from_static("x-domain"), v);
    }
    if let Ok(v) = HeaderValue::from_str(refresh_token) {
        headers.insert(HeaderName::from_static("x-refresh-token"), v);
    }
    headers.insert(
        HeaderName::from_static("x-auth-refresh-source"),
        HeaderValue::from_static("plugin"),
    );
    headers.insert(HeaderName::from_static("x-product"), HeaderValue::from_static("SaaS"));

    let response = client.post(refresh_url).headers(headers).body("{}").send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let payload: Value = response.json().await.ok()?;
    if payload.get("code").and_then(Value::as_i64) != Some(0) {
        return None;
    }
    let data = payload.get("data")?;
    let access_token = data.get("accessToken").and_then(Value::as_str)?;
    Some(patch_from_tokens(
        access_token,
        data.get("refreshToken").and_then(Value::as_str),
        data.get("expiresIn").and_then(Value::as_i64),
        None,
    ))
}

async fn refresh_claude(
    client: &crate::services::gateway::proxy::RelayClient,
    entry: Option<&Value>,
    refresh_token: &str,
) -> Option<Value> {
    let client_id = entry
        .and_then(|e| e.get("oauth"))
        .and_then(|o| o.get("clientId"))
        .and_then(Value::as_str)
        .unwrap_or("9d1c250a-e61b-44d9-88ed-5944d1962f5e");
    let token_url = entry
        .and_then(|e| e.get("oauth"))
        .and_then(|o| o.get("tokenUrl"))
        .and_then(Value::as_str)
        .unwrap_or("https://api.anthropic.com/v1/oauth/token");
    let response = client
        .post(token_url)
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json")
        .json(&json!({
            "grant_type": "refresh_token",
            "refresh_token": refresh_token,
            "client_id": client_id,
        }))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let payload: Value = response.json().await.ok()?;
    let access_token = payload.get("access_token").and_then(Value::as_str)?;
    Some(patch_from_tokens(
        access_token,
        payload.get("refresh_token").and_then(Value::as_str),
        payload.get("expires_in").and_then(Value::as_i64),
        None,
    ))
}

async fn refresh_nous(client: &crate::services::gateway::proxy::RelayClient, refresh_token: &str) -> Option<Value> {
    let response = client
        .post("https://portal.nousresearch.com/api/oauth/token")
        .header(ACCEPT, "application/json")
        .header(HeaderName::from_static("x-nous-refresh-token"), refresh_token)
        .form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", "hermes-cli"),
        ])
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let payload: Value = response.json().await.ok()?;
    let access_token = payload.get("access_token").and_then(Value::as_str)?;
    let mut agent_key: Option<String> = None;
    if let Ok(key_resp) = client
        .post("https://portal.nousresearch.com/api/oauth/agent-key")
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json")
        .bearer_auth(access_token)
        .json(&json!({ "min_ttl_seconds": 7200 }))
        .send()
        .await
        && key_resp.status().is_success()
        && let Ok(key_json) = key_resp.json::<Value>().await
    {
        agent_key = key_json.get("api_key").and_then(Value::as_str).map(str::to_string);
    }
    Some(patch_from_tokens(
        access_token,
        payload.get("refresh_token").and_then(Value::as_str),
        payload.get("expires_in").and_then(Value::as_i64),
        agent_key.as_deref().or(Some(access_token)),
    ))
}

async fn refresh_cline(client: &crate::services::gateway::proxy::RelayClient, refresh_token: &str) -> Option<Value> {
    let response = client
        .post("https://api.cline.bot/api/v1/auth/refresh")
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json")
        .json(&json!({
            "refreshToken": refresh_token,
            "grantType": "refresh_token",
            "clientType": "extension",
        }))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body: Value = response.json().await.ok()?;
    let tokens = body.get("data").unwrap_or(&body);
    let access_token = tokens.get("accessToken").and_then(Value::as_str)?;
    let expires_in = tokens
        .get("expiresIn")
        .or_else(|| tokens.get("expires_in"))
        .and_then(Value::as_i64);
    Some(patch_from_tokens(
        access_token,
        tokens.get("refreshToken").and_then(Value::as_str),
        expires_in,
        None,
    ))
}

async fn refresh_generic(
    client: &crate::services::gateway::proxy::RelayClient,
    provider_id: &str,
    entry: Option<&Value>,
    refresh_token: &str,
) -> Option<Value> {
    let oauth = entry.and_then(|e| e.get("oauth"));
    let (token_url, from_env) = match oauth
        .and_then(|o| o.get("tokenUrl").or_else(|| o.get("refreshUrl")))
        .and_then(Value::as_str)
        .map(str::to_string)
    {
        Some(url) => (url, false),
        None => (provider_env(provider_id, "TOKEN_URL")?, true),
    };
    let parsed_token_url = reqwest::Url::parse(&token_url).ok()?;
    let allow_http_loopback = (from_env || std::env::var("APP_ENV").as_deref() == Ok("testing"))
        && (token_url.starts_with("http://127.0.0.1:") || token_url.starts_with("http://localhost:"));
    if parsed_token_url.scheme() != "https" && !allow_http_loopback {
        return None;
    }
    let client_id = oauth
        .and_then(|o| o.get("clientId"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| provider_env(provider_id, "CLIENT_ID"))?;
    let client_secret = oauth
        .and_then(|o| o.get("clientSecret"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| provider_env(provider_id, "CLIENT_SECRET"))
        .unwrap_or_default();

    let response = client
        .post(parsed_token_url)
        .header(ACCEPT, "application/json")
        .form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", client_id.as_str()),
            ("client_secret", client_secret.as_str()),
        ])
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let payload: Value = response.json().await.ok()?;
    let access_token = payload
        .get("access_token")
        .or_else(|| payload.get("accessToken"))
        .and_then(Value::as_str)?;
    let new_refresh = payload
        .get("refresh_token")
        .or_else(|| payload.get("refreshToken"))
        .and_then(Value::as_str);
    let expires_in = payload
        .get("expires_in")
        .or_else(|| payload.get("expiresIn"))
        .and_then(Value::as_i64);
    Some(patch_from_tokens(access_token, new_refresh, expires_in, None))
}

/// Refresh an OAuth connection if expired (or when `force` is true after a 401),
/// persist the new tokens to SQLite, and return the updated connection object.
/// Uses a per-connection single-flight lock so concurrent requests never burn rotating refresh tokens.
pub async fn refresh_if_needed(
    provider_id: &str,
    entry: Option<&Value>,
    connection: &Value,
    force: bool,
    proxy: Option<&crate::services::gateway::proxy::ProxyResolution>,
) -> Option<Value> {
    if connection.get("authType").and_then(Value::as_str) != Some("oauth") {
        return None;
    }
    let connection_id = connection.get("id").and_then(Value::as_str)?;
    if !force && !is_expiring(connection) {
        return None;
    }

    let lock = connection_refresh_lock(connection_id).await;
    let _guard = lock.lock().await;

    let latest = crate::services::storage::providers::get(connection_id)
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| connection.clone());

    if !force && !is_expiring(&latest) {
        return Some(latest);
    }
    if force
        && latest.get("accessToken") != connection.get("accessToken")
        && latest
            .get("accessToken")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    {
        return Some(latest);
    }

    let refresh_token = latest
        .get("refreshToken")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;

    let client = build_client(proxy);
    let patch = match provider_id {
        "kiro" => refresh_kiro(&client, &latest, refresh_token).await,
        "codex" => refresh_codex(&client, entry, refresh_token).await,
        "antigravity" | "gemini" => refresh_google(&client, entry, refresh_token).await,
        "codebuddy-intl" | "codebuddy-cn" => refresh_codebuddy(&client, provider_id, entry, refresh_token).await,
        "claude" => refresh_claude(&client, entry, refresh_token).await,
        "nous" => refresh_nous(&client, refresh_token).await,
        "cline" => refresh_cline(&client, refresh_token).await,
        _ => refresh_generic(&client, provider_id, entry, refresh_token).await,
    }?;

    crate::services::storage::providers::update(connection_id, &patch)
        .await
        .ok()
        .flatten()
}
