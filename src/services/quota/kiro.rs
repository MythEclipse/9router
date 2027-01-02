//! Kiro (AWS CodeWhisperer) quota fetcher.

use reqwest::header::{ACCEPT, CONTENT_TYPE, USER_AGENT};
use serde_json::{Value, json};

use crate::services::quota::parse_reset_time;

const CW_HOST: &str = "https://codewhisperer.us-east-1.amazonaws.com";

fn parse_kiro_payload(data: &Value) -> Value {
    let mut quotas = serde_json::Map::new();
    let reset_at = data
        .get("nextDateReset")
        .or_else(|| data.get("resetDate"))
        .and_then(parse_reset_time);
    if let Some(list) = data.get("usageBreakdownList").and_then(Value::as_array) {
        for b in list {
            let rt = b
                .get("resourceType")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_lowercase();
            let used = b
                .get("currentUsageWithPrecision")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let total = b.get("usageLimitWithPrecision").and_then(Value::as_f64).unwrap_or(0.0);
            quotas.insert(
                rt.clone(),
                json!({
                    "used": used,
                    "total": total,
                    "remaining": (total - used).max(0.0),
                    "resetAt": reset_at,
                    "unlimited": false,
                    "pooled": true,
                }),
            );
            if let Some(ft) = b.get("freeTrialInfo") {
                let ft_status = ft
                    .get("freeTrialStatus")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_ascii_uppercase();
                let exp = ft
                    .get("freeTrialExpiry")
                    .and_then(parse_reset_time)
                    .or_else(|| reset_at.clone());
                let exp_ms = ft
                    .get("freeTrialExpiry")
                    .and_then(crate::services::quota::parse_timestamp_ms);
                let is_expired =
                    ft_status == "EXPIRED" || exp_ms.is_some_and(|ms| ms <= chrono::Utc::now().timestamp_millis());
                let fu = ft
                    .get("currentUsageWithPrecision")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                let ftot = ft.get("usageLimitWithPrecision").and_then(Value::as_f64).unwrap_or(0.0);
                if !is_expired && ftot > 0.0 {
                    quotas.insert(
                        format!("{rt}_freetrial"),
                        json!({
                            "used": fu,
                            "total": ftot,
                            "remaining": (ftot - fu).max(0.0),
                            "resetAt": exp,
                            "unlimited": false,
                            "pooled": true,
                        }),
                    );
                }
            }
        }
    }
    json!({
        "plan": data
            .get("subscriptionInfo")
            .and_then(|s| s.get("subscriptionTitle"))
            .and_then(Value::as_str)
            .unwrap_or("Kiro"),
        "quotas": Value::Object(quotas),
    })
}

pub async fn fetch(
    client: &crate::services::gateway::proxy::RelayClient,
    connection: &Value,
) -> Result<(u16, Value), String> {
    let token = connection
        .get("accessToken")
        .or_else(|| connection.get("apiKey"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if token.is_empty() {
        return Ok((401, json!({ "error": "Missing Kiro credentials" })));
    }
    let psd = connection.get("providerSpecificData");
    let auth_method = psd
        .and_then(|d| d.get("authMethod"))
        .and_then(Value::as_str)
        .unwrap_or("builder-id");
    let mut req = client
        .get(format!(
            "{CW_HOST}/getUsageLimits?isEmailRequired=true&origin=AI_EDITOR&resourceType=AGENTIC_REQUEST"
        ))
        .bearer_auth(token)
        .header(ACCEPT, "application/json")
        .header("x-amz-user-agent", "aws-sdk-js/1.0.0 KiroIDE")
        .header(USER_AGENT, "aws-sdk-js/1.0.0 KiroIDE");
    if auth_method == "api_key" {
        req = req.header("tokentype", "API_KEY");
    } else if auth_method == "external_idp" {
        req = req.header("TokenType", "EXTERNAL_IDP");
    }
    if let Ok(resp) = req.send().await
        && resp.status().is_success()
        && let Ok(data) = resp.json::<Value>().await
    {
        return Ok((200, parse_kiro_payload(&data)));
    }

    // Fallback: POST AmazonCodeWhispererService.GetUsageLimits
    let mut body = json!({ "origin": "AI_EDITOR", "resourceType": "AGENTIC_REQUEST" });
    if let Some(arn) = psd
        .and_then(|d| d.get("profileArn"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        body["profileArn"] = json!(arn);
    }
    let mut post_req = client
        .post(CW_HOST)
        .bearer_auth(token)
        .header(CONTENT_TYPE, "application/x-amz-json-1.0")
        .header("x-amz-target", "AmazonCodeWhispererService.GetUsageLimits")
        .header(ACCEPT, "application/json")
        .json(&body);
    if auth_method == "api_key" {
        post_req = post_req.header("tokentype", "API_KEY");
    } else if auth_method == "external_idp" {
        post_req = post_req.header("TokenType", "EXTERNAL_IDP");
    }
    let resp = post_req.send().await.map_err(|e| format!("Kiro usage error: {e}"))?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        return Ok((status, json!({ "error": format!("Kiro API returned {status}") })));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok((200, parse_kiro_payload(&data)))
}
