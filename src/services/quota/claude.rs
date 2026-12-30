//! Claude (Anthropic) quota fetcher & limit-reset grant redemption.

use reqwest::header::{ACCEPT, USER_AGENT};
use serde_json::{Value, json};

use crate::services::quota::parse_reset_time;

const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage?cedar_ember=1";
const RESET_URL: &str = "https://api.anthropic.com/api/oauth/usage/reset";
const ANTHROPIC_VERSION: &str = "2023-06-01";
const CLAUDE_UA: &str = "claude-cli/2.1.358 (external, cli)";

fn parse_window(window: &Value) -> Option<Value> {
    let used = window.get("utilization").and_then(Value::as_f64)?;
    let remaining = (100.0 - used).max(0.0);
    Some(json!({
        "used": used,
        "total": 100,
        "remaining": remaining,
        "remainingPercentage": remaining,
        "resetAt": window.get("resets_at").and_then(parse_reset_time),
        "unlimited": false,
    }))
}

pub async fn fetch(client: &crate::services::gateway::proxy::RelayClient, connection: &Value) -> Result<(u16, Value), String> {
    let token = connection.get("accessToken").and_then(Value::as_str).unwrap_or("");
    if token.is_empty() {
        return Ok((401, json!({ "error": "Missing Claude access token" })));
    }
    let resp = client
        .get(USAGE_URL)
        .bearer_auth(token)
        .header("anthropic-beta", "oauth-2025-04-20")
        .header("anthropic-version", ANTHROPIC_VERSION)
        .header(USER_AGENT, CLAUDE_UA)
        .header(ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| format!("Claude usage error: {e}"))?;

    let status = resp.status().as_u16();
    if status == 429 {
        return Ok((
            200,
            json!({ "message": "Claude usage endpoint rate-limited (429). Try again shortly." }),
        ));
    }
    if !resp.status().is_success() {
        return Ok((status, json!({ "error": format!("Claude API returned {status}") })));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    let mut quotas = serde_json::Map::new();
    if let Some(w) = data.get("five_hour").and_then(parse_window) {
        quotas.insert("session (5h)".into(), w);
    }
    if let Some(w) = data.get("seven_day").and_then(parse_window) {
        quotas.insert("weekly (7d)".into(), w);
    }
    if let Some(obj) = data.as_object() {
        for (k, v) in obj {
            if let Some(suffix) = k.strip_prefix("seven_day_")
                && let Some(w) = parse_window(v)
            {
                let label = format!("weekly {} (7d)", suffix.replace('_', " "));
                quotas.insert(label, w);
            }
        }
    }
    Ok((
        200,
        json!({
            "quotas": Value::Object(quotas),
            "resetGrant": data.get("limit_reset_grant").cloned().unwrap_or(Value::Null),
        }),
    ))
}

pub async fn consume_reset_grant(connection: &Value, grant_id: Option<&str>) -> (u16, Value) {
    let token = connection.get("accessToken").and_then(Value::as_str).unwrap_or("");
    if token.is_empty() {
        return (401, json!({ "error": "Missing Claude access token" }));
    }
    let proxy = crate::services::gateway::proxy::resolve_proxy_for_request(
        "claude",
        Some(connection),
        Some(RESET_URL),
        &[],
    )
    .await;
    let client =
        crate::services::gateway::proxy::RelayClient::new(proxy.as_ref(), Some(std::time::Duration::from_secs(25)))
            .unwrap_or_default();
    let body = match grant_id {
        Some(id) if !id.is_empty() => json!({ "grant_id": id }),
        _ => json!({}),
    };
    let Ok(resp) = client
        .post(RESET_URL)
        .bearer_auth(token)
        .header("anthropic-beta", "oauth-2025-04-20")
        .header("anthropic-version", ANTHROPIC_VERSION)
        .header(USER_AGENT, CLAUDE_UA)
        .json(&body)
        .send()
        .await
    else {
        return (502, json!({ "error": "Failed to contact Claude reset endpoint" }));
    };
    let status = resp.status().as_u16();
    let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
    (status, data)
}
