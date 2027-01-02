//! Google quota fetchers: Gemini CLI & Antigravity.

use reqwest::header::CONTENT_TYPE;
use serde_json::{Value, json};

use crate::services::quota::parse_reset_time;

const LOAD_CODE_ASSIST_URL: &str = "https://cloudcode-pa.googleapis.com/v1internal:loadCodeAssist";
const RETRIEVE_QUOTA_URL: &str = "https://cloudcode-pa.googleapis.com/v1internal:retrieveUserQuota";
const FETCH_MODELS_URL: &str = "https://cloudcode-pa.googleapis.com/v1internal:fetchAvailableModels";

fn normalize_project_id(val: Option<&Value>) -> Option<String> {
    let v = val?;
    if let Some(s) = v.as_str()
        && !s.trim().is_empty()
    {
        return Some(s.trim().to_string());
    }
    v.get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_string())
}

async fn load_code_assist(client: &crate::services::gateway::proxy::RelayClient, token: &str) -> Option<Value> {
    let resp = client
        .post(LOAD_CODE_ASSIST_URL)
        .bearer_auth(token)
        .header(CONTENT_TYPE, "application/json")
        .json(&json!({ "metadata": { "ideType": 9, "platform": 3, "pluginType": 2 } }))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json().await.ok()
}

pub async fn fetch_gemini(
    client: &crate::services::gateway::proxy::RelayClient,
    connection: &Value,
) -> Result<(u16, Value), String> {
    let token = connection.get("accessToken").and_then(Value::as_str).unwrap_or("");
    if token.is_empty() {
        return Ok((
            200,
            json!({ "plan": "Free", "message": "Gemini CLI access token not available." }),
        ));
    }
    let mut project_id = normalize_project_id(connection.get("projectId"))
        .or_else(|| normalize_project_id(connection.get("providerSpecificData").and_then(|d| d.get("projectId"))));
    let mut plan = "Free".to_string();
    if project_id.is_none()
        && let Some(sub) = load_code_assist(client, token).await
    {
        project_id = normalize_project_id(sub.get("cloudaicompanionProject"));
        if let Some(name) = sub
            .get("currentTier")
            .and_then(|t| t.get("name"))
            .and_then(Value::as_str)
        {
            plan = name.to_string();
        }
    }
    let Some(pid) = project_id else {
        return Ok((
            200,
            json!({
                "plan": plan,
                "message": "Gemini CLI project ID not available. Reconnect Gemini CLI to inspect quota.",
            }),
        ));
    };
    let resp = client
        .post(RETRIEVE_QUOTA_URL)
        .bearer_auth(token)
        .header(CONTENT_TYPE, "application/json")
        .json(&json!({ "project": pid }))
        .send()
        .await
        .map_err(|e| format!("Gemini CLI error: {e}"))?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        return Ok((
            200,
            json!({ "plan": plan, "message": format!("Gemini CLI quota error ({status}).") }),
        ));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    let mut quotas = serde_json::Map::new();
    if let Some(buckets) = data.get("buckets").and_then(Value::as_array) {
        for bucket in buckets {
            let Some(model_id) = bucket.get("modelId").and_then(Value::as_str) else {
                continue;
            };
            let Some(frac) = bucket.get("remainingFraction").and_then(Value::as_f64) else {
                continue;
            };
            let total = 1000.0;
            let remaining = (total * frac).round();
            let used = (total - remaining).max(0.0);
            quotas.insert(
                model_id.to_string(),
                json!({
                    "used": used,
                    "total": total,
                    "resetAt": bucket.get("resetTime").and_then(parse_reset_time),
                    "remainingPercentage": frac * 100.0,
                    "unlimited": false,
                }),
            );
        }
    }
    Ok((200, json!({ "plan": plan, "quotas": Value::Object(quotas) })))
}

pub async fn fetch_antigravity(
    client: &crate::services::gateway::proxy::RelayClient,
    connection: &Value,
) -> Result<(u16, Value), String> {
    let token = connection.get("accessToken").and_then(Value::as_str).unwrap_or("");
    if token.is_empty() {
        return Ok((401, json!({ "error": "Missing Antigravity access token" })));
    }
    let sub = load_code_assist(client, token).await;
    let project_id = sub
        .as_ref()
        .and_then(|s| normalize_project_id(s.get("cloudaicompanionProject")))
        .unwrap_or_default();
    let plan = sub
        .as_ref()
        .and_then(|s| s.get("currentTier"))
        .and_then(|t| t.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("Standard")
        .to_string();

    let resp = client
        .post(FETCH_MODELS_URL)
        .bearer_auth(token)
        .header(CONTENT_TYPE, "application/json")
        .json(&json!({ "project": project_id }))
        .send()
        .await
        .map_err(|e| format!("Antigravity quota error: {e}"))?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        return Ok((status, json!({ "error": format!("Antigravity API returned {status}") })));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    let mut quotas = serde_json::Map::new();
    if let Some(models) = data.get("models").and_then(Value::as_object) {
        for (model_id, info) in models {
            let Some(qi) = info.get("quotaInfo") else {
                continue;
            };
            let frac = qi.get("remainingFraction").and_then(Value::as_f64).unwrap_or(1.0);
            let total = 1000.0;
            let remaining = (total * frac).round();
            let used = (total - remaining).max(0.0);
            quotas.insert(
                model_id.clone(),
                json!({
                    "displayName": info.get("displayName").and_then(Value::as_str).unwrap_or(model_id),
                    "used": used,
                    "total": total,
                    "remainingPercentage": frac * 100.0,
                    "resetAt": qi.get("resetTime").and_then(parse_reset_time),
                    "unlimited": false,
                }),
            );
        }
    }
    Ok((200, json!({ "plan": plan, "quotas": Value::Object(quotas) })))
}
