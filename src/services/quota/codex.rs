//! Codex (OpenAI) quota fetcher & reset-credits redemption.

use reqwest::header::ACCEPT;
use serde_json::{Value, json};

use crate::services::quota::parse_reset_time;

const USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";
const RESET_CREDITS_URL: &str = "https://chatgpt.com/backend-api/wham/usage/reset_credits";

fn format_window(window: &Value) -> Value {
    let used = window
        .get("used_percent")
        .or_else(|| window.get("percent_used"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 100.0);
    json!({
        "used": used,
        "total": 100,
        "remaining": (100.0 - used).max(0.0),
        "resetAt": window
            .get("reset_at")
            .or_else(|| window.get("resets_at"))
            .or_else(|| window.get("resetAt"))
            .and_then(parse_reset_time),
        "unlimited": false,
    })
}

fn append_windows(quotas: &mut serde_json::Map<String, Value>, prefix: &str, snapshot: &Value) {
    let rl = snapshot.get("rate_limit").unwrap_or(snapshot);
    let primary = rl
        .get("primary_window")
        .or_else(|| rl.get("primary"))
        .or_else(|| snapshot.get("primary_window"))
        .or_else(|| snapshot.get("primary"));
    let secondary = rl
        .get("secondary_window")
        .or_else(|| rl.get("secondary"))
        .or_else(|| snapshot.get("secondary_window"))
        .or_else(|| snapshot.get("secondary"));
    if let Some(p) = primary {
        let key = if prefix.is_empty() {
            "session".to_string()
        } else {
            format!("{prefix}_session")
        };
        quotas.insert(key, format_window(p));
    }
    if let Some(s) = secondary {
        let key = if prefix.is_empty() {
            "weekly".to_string()
        } else {
            format!("{prefix}_weekly")
        };
        quotas.insert(key, format_window(s));
    }
}

pub async fn fetch(
    client: &crate::services::gateway::proxy::RelayClient,
    connection: &Value,
) -> Result<(u16, Value), String> {
    let token = connection.get("accessToken").and_then(Value::as_str).unwrap_or("");
    if token.is_empty() {
        return Ok((401, json!({ "error": "Missing Codex access token" })));
    }
    let mut req = client
        .get(USAGE_URL)
        .bearer_auth(token)
        .header(ACCEPT, "application/json");
    if let Some(acct_id) = connection
        .get("providerSpecificData")
        .and_then(|d| d.get("chatgptAccountId").or_else(|| d.get("accountId")))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        req = req.header("ChatGPT-Account-Id", acct_id);
    }
    let resp = req.send().await.map_err(|e| format!("Codex usage error: {e}"))?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        return Ok((status, json!({ "error": format!("Codex API returned {status}") })));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    let mut quotas = serde_json::Map::new();
    append_windows(&mut quotas, "", &data);
    if let Some(review) = data
        .get("code_review_rate_limit")
        .or_else(|| data.get("review_rate_limit"))
    {
        append_windows(&mut quotas, "review", review);
    }
    if let Some(spark) = data
        .get("spark_rate_limit")
        .or_else(|| data.get("gpt_5_3_codex_spark_rate_limit"))
    {
        append_windows(&mut quotas, "spark", spark);
    }
    Ok((
        200,
        json!({
            "plan": data.get("plan_type").or_else(|| data.get("plan")),
            "quotas": Value::Object(quotas),
        }),
    ))
}

pub async fn reset_credits(connection: &Value, redeem: bool) -> (u16, Value) {
    let token = connection.get("accessToken").and_then(Value::as_str).unwrap_or("");
    if token.is_empty() {
        return (401, json!({ "error": "Missing Codex access token" }));
    }
    let proxy = crate::services::gateway::proxy::resolve_proxy_for_request(
        "codex",
        Some(connection),
        Some(RESET_CREDITS_URL),
        &[],
    )
    .await;
    let client =
        crate::services::gateway::proxy::RelayClient::new(proxy.as_ref(), Some(std::time::Duration::from_secs(25)))
            .unwrap_or_default();
    let req = if redeem {
        client.post(RESET_CREDITS_URL).bearer_auth(token).json(&json!({}))
    } else {
        client.get(RESET_CREDITS_URL).bearer_auth(token)
    };
    let Ok(resp) = req.header(ACCEPT, "application/json").send().await else {
        return (
            502,
            json!({ "error": "Failed to contact Codex reset credits endpoint" }),
        );
    };
    let status = resp.status().as_u16();
    let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
    (status, data)
}
