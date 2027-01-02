//! GitHub Copilot quota fetcher.

use reqwest::header::{ACCEPT, AUTHORIZATION, USER_AGENT};
use serde_json::{Value, json};

use crate::services::quota::parse_reset_time;

const USAGE_URL: &str = "https://api.github.com/copilot_internal/user";

fn format_snapshot(q: Option<&Value>) -> Value {
    let Some(q) = q else {
        return json!({ "used": 0, "total": 0, "unlimited": true });
    };
    let entitlement = q.get("entitlement").and_then(Value::as_f64).unwrap_or(0.0);
    let remaining = q.get("remaining").and_then(Value::as_f64).unwrap_or(0.0);
    json!({
        "used": (entitlement - remaining).max(0.0),
        "total": entitlement,
        "remaining": remaining,
        "unlimited": q.get("unlimited").and_then(Value::as_bool).unwrap_or(false),
    })
}

pub async fn fetch(
    client: &crate::services::gateway::proxy::RelayClient,
    connection: &Value,
) -> Result<(u16, Value), String> {
    let token = connection.get("accessToken").and_then(Value::as_str).unwrap_or("");
    if token.is_empty() {
        return Ok((
            401,
            json!({ "error": "No GitHub access token available. Please re-authorize." }),
        ));
    }
    let resp = client
        .get(USAGE_URL)
        .header(AUTHORIZATION, format!("token {token}"))
        .header(ACCEPT, "application/json")
        .header("X-GitHub-Api-Version", "2025-04-01")
        .header(USER_AGENT, "GitHubCopilotChat/0.26.7")
        .header("Editor-Version", "vscode/1.100.0")
        .header("Editor-Plugin-Version", "copilot-chat/0.26.7")
        .send()
        .await
        .map_err(|e| format!("GitHub usage error: {e}"))?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        return Ok((status, json!({ "error": format!("GitHub API error ({status})") })));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    if let Some(snaps) = data.get("quota_snapshots") {
        let reset_at = data.get("quota_reset_date").and_then(parse_reset_time);
        let mut chat = format_snapshot(snaps.get("chat"));
        let mut completions = format_snapshot(snaps.get("completions"));
        let mut premium = format_snapshot(snaps.get("premium_interactions"));
        for q in [&mut chat, &mut completions, &mut premium] {
            if let Some(m) = q.as_object_mut() {
                m.insert("resetAt".into(), json!(reset_at));
            }
        }
        return Ok((
            200,
            json!({
                "plan": data.get("copilot_plan"),
                "resetDate": data.get("quota_reset_date"),
                "quotas": {
                    "chat": chat,
                    "completions": completions,
                    "premium_interactions": premium,
                }
            }),
        ));
    }
    if data.get("monthly_quotas").is_some() || data.get("limited_user_quotas").is_some() {
        let monthly = data.get("monthly_quotas").cloned().unwrap_or_else(|| json!({}));
        let used = data.get("limited_user_quotas").cloned().unwrap_or_else(|| json!({}));
        let reset_at = data.get("limited_user_reset_date").and_then(parse_reset_time);
        return Ok((
            200,
            json!({
                "plan": data.get("copilot_plan").or_else(|| data.get("access_type_sku")),
                "resetDate": data.get("limited_user_reset_date"),
                "quotas": {
                    "chat": {
                        "used": used.get("chat").and_then(Value::as_f64).unwrap_or(0.0),
                        "total": monthly.get("chat").and_then(Value::as_f64).unwrap_or(0.0),
                        "unlimited": false,
                        "resetAt": reset_at,
                    },
                    "completions": {
                        "used": used.get("completions").and_then(Value::as_f64).unwrap_or(0.0),
                        "total": monthly.get("completions").and_then(Value::as_f64).unwrap_or(0.0),
                        "unlimited": false,
                        "resetAt": reset_at,
                    }
                }
            }),
        ));
    }
    Ok((
        200,
        json!({ "message": "GitHub Copilot connected. Unable to parse quota data." }),
    ))
}
