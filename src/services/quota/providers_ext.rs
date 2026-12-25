//! Extended quota fetchers for DeepSeek, CodeBuddy, Kimi, Qoder, Cursor, GLM,
//! MiniMax, Grok CLI, Ollama, ClinePass, Zed, Vercel AI Gateway, Groq, and
//! compatible nodes (`customCredits`).

use reqwest::header::ACCEPT;
use serde_json::{Value, json};

use crate::services::quota::parse_reset_time;

pub async fn fetch_deepseek(client: &reqwest::Client, connection: &Value) -> Result<(u16, Value), String> {
    let key = connection.get("apiKey").and_then(Value::as_str).unwrap_or("");
    if key.is_empty() {
        return Ok((401, json!({ "error": "Missing DeepSeek API key" })));
    }
    let resp = client
        .get("https://api.deepseek.com/user/balance")
        .bearer_auth(key)
        .header(ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| format!("DeepSeek usage error: {e}"))?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        return Ok((status, json!({ "error": format!("DeepSeek API returned {status}") })));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    let mut quotas = serde_json::Map::new();
    if let Some(infos) = data.get("balance_infos").and_then(Value::as_array) {
        for info in infos {
            let currency = info.get("currency").and_then(Value::as_str).unwrap_or("USD");
            let total: f64 = info
                .get("total_balance")
                .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
                .unwrap_or(0.0);
            quotas.insert(
                format!("Balance ({currency})"),
                json!({
                    "used": 0,
                    "total": total,
                    "remainingPercentage": if total > 0.0 { 100.0 } else { 0.0 },
                    "isCreditBalance": true,
                    "currency": currency,
                    "resetAt": Value::Null,
                }),
            );
        }
    }
    Ok((200, json!({ "quotas": Value::Object(quotas) })))
}

pub async fn fetch_codebuddy(
    client: &reqwest::Client,
    provider: &str,
    connection: &Value,
) -> Result<(u16, Value), String> {
    let token = connection
        .get("accessToken")
        .or_else(|| connection.get("apiKey"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if token.is_empty() {
        return Ok((401, json!({ "error": "Missing CodeBuddy credentials" })));
    }
    let domain = if provider == "codebuddy-cn" {
        "copilot.tencent.com"
    } else {
        "www.codebuddy.ai"
    };
    let resp = client
        .get(format!("https://{domain}/v2/plugin/auth/usage"))
        .bearer_auth(token)
        .header(ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| format!("CodeBuddy usage error: {e}"))?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        return Ok((status, json!({ "error": format!("CodeBuddy API returned {status}") })));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    let mut quotas = serde_json::Map::new();
    if let Some(packs) = data
        .get("data")
        .and_then(|d| d.get("packs").or_else(|| d.get("quotas")))
        .and_then(Value::as_array)
    {
        for (i, p) in packs.iter().enumerate() {
            let name = p
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("Pack {}", i + 1));
            let recurring = p.get("recurring").and_then(Value::as_bool).unwrap_or(true);
            quotas.insert(
                name,
                json!({
                    "used": p.get("used").and_then(Value::as_f64).unwrap_or(0.0),
                    "total": p.get("total").and_then(Value::as_f64).unwrap_or(0.0),
                    "resetAt": p.get("resetAt").or_else(|| p.get("expiresAt")).and_then(parse_reset_time),
                    "recurring": recurring,
                }),
            );
        }
    }
    Ok((200, json!({ "quotas": Value::Object(quotas) })))
}

pub async fn fetch_kimi(client: &reqwest::Client, connection: &Value) -> Result<(u16, Value), String> {
    let token = connection
        .get("accessToken")
        .or_else(|| connection.get("apiKey"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if token.is_empty() {
        return Ok((401, json!({ "error": "Missing Kimi credentials" })));
    }
    let resp = client
        .get("https://api.kimi.com/coding/v1/usages")
        .bearer_auth(token)
        .header(ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| format!("Kimi usage error: {e}"))?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        return Ok((status, json!({ "error": format!("Kimi API returned {status}") })));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok((200, data))
}

pub async fn fetch_qoder(
    client: &reqwest::Client,
    provider: &str,
    connection: &Value,
) -> Result<(u16, Value), String> {
    let token = connection.get("accessToken").and_then(Value::as_str).unwrap_or("");
    if token.is_empty() {
        return Ok((401, json!({ "error": "Missing Qoder access token" })));
    }
    let base = if provider == "qoder-cn" {
        "https://openapi.qoder.com.cn"
    } else {
        "https://openapi.qoder.sh"
    };
    let resp = client
        .get(format!("{base}/api/v2/quota/usage"))
        .bearer_auth(token)
        .header(ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| format!("Qoder usage error: {e}"))?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        return Ok((status, json!({ "error": format!("Qoder API returned {status}") })));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok((200, data))
}

pub async fn fetch_cursor(client: &reqwest::Client, connection: &Value) -> Result<(u16, Value), String> {
    let token = connection.get("accessToken").and_then(Value::as_str).unwrap_or("");
    if token.is_empty() {
        return Ok((401, json!({ "error": "Missing Cursor access token" })));
    }
    let resp = client
        .post("https://api2.cursor.sh/aiserver.v1.DashboardService/GetCurrentPeriodUsage")
        .bearer_auth(token)
        .header("content-type", "application/json")
        .json(&json!({}))
        .send()
        .await
        .map_err(|e| format!("Cursor usage error: {e}"))?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        return Ok((status, json!({ "error": format!("Cursor API returned {status}") })));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok((200, data))
}

pub async fn fetch_glm(
    client: &reqwest::Client,
    provider: &str,
    connection: &Value,
) -> Result<(u16, Value), String> {
    let token = connection
        .get("apiKey")
        .or_else(|| connection.get("accessToken"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if token.is_empty() {
        return Ok((401, json!({ "error": "Missing GLM credentials" })));
    }
    let url = if provider == "glm-cn" {
        "https://open.bigmodel.cn/api/monitor/usage/quota/limit"
    } else {
        "https://api.z.ai/api/monitor/usage/quota/limit"
    };
    let resp = client
        .get(url)
        .bearer_auth(token)
        .header(ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| format!("GLM usage error: {e}"))?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        return Ok((status, json!({ "error": format!("GLM API returned {status}") })));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok((200, data))
}

pub async fn fetch_minimax(
    client: &reqwest::Client,
    provider: &str,
    connection: &Value,
) -> Result<(u16, Value), String> {
    let token = connection
        .get("apiKey")
        .or_else(|| connection.get("accessToken"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if token.is_empty() {
        return Ok((401, json!({ "error": "Missing MiniMax credentials" })));
    }
    let url = if provider.ends_with("-cn") || provider == "minimax-code" {
        "https://www.minimaxi.com/v1/api/openplatform/coding_plan/remains"
    } else {
        "https://www.minimax.io/v1/api/openplatform/coding_plan/remains"
    };
    let resp = client
        .get(url)
        .bearer_auth(token)
        .header(ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| format!("MiniMax usage error: {e}"))?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        return Ok((status, json!({ "error": format!("MiniMax API returned {status}") })));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok((200, data))
}

pub async fn fetch_grok_cli(client: &reqwest::Client, connection: &Value) -> Result<(u16, Value), String> {
    let token = connection.get("accessToken").and_then(Value::as_str).unwrap_or("");
    if token.is_empty() {
        return Ok((401, json!({ "error": "Missing Grok CLI access token" })));
    }
    let resp = client
        .get("https://api.x.ai/v1/billing/quota")
        .bearer_auth(token)
        .header(ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| format!("Grok CLI usage error: {e}"))?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        return Ok((status, json!({ "error": format!("Grok CLI API returned {status}") })));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok((200, data))
}

pub async fn fetch_ollama(client: &reqwest::Client, connection: &Value) -> Result<(u16, Value), String> {
    let key = connection.get("apiKey").and_then(Value::as_str).unwrap_or("");
    if key.is_empty() {
        return Ok((401, json!({ "error": "Missing Ollama API key" })));
    }
    let resp = client
        .get("https://ollama.com/api/balance")
        .bearer_auth(key)
        .header(ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| format!("Ollama usage error: {e}"))?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        return Ok((status, json!({ "error": format!("Ollama API returned {status}") })));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok((200, data))
}

pub async fn fetch_clinepass(client: &reqwest::Client, connection: &Value) -> Result<(u16, Value), String> {
    let token = connection
        .get("accessToken")
        .or_else(|| connection.get("apiKey"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if token.is_empty() {
        return Ok((401, json!({ "error": "Missing ClinePass credentials" })));
    }
    let resp = client
        .get("https://api.cline.bot/api/v1/users/me/plan/usage-limits")
        .bearer_auth(token)
        .header(ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| format!("ClinePass usage error: {e}"))?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        return Ok((status, json!({ "error": format!("ClinePass API returned {status}") })));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok((200, data))
}

pub async fn fetch_zed(client: &reqwest::Client, connection: &Value) -> Result<(u16, Value), String> {
    let token = connection.get("accessToken").and_then(Value::as_str).unwrap_or("");
    if token.is_empty() {
        return Ok((401, json!({ "error": "Missing Zed access token" })));
    }
    let resp = client
        .get("https://cloud.zed.dev/client/users/me")
        .bearer_auth(token)
        .header(ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| format!("Zed usage error: {e}"))?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        return Ok((status, json!({ "error": format!("Zed API returned {status}") })));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok((200, data))
}

pub async fn fetch_vercel(client: &reqwest::Client, connection: &Value) -> Result<(u16, Value), String> {
    let key = connection.get("apiKey").and_then(Value::as_str).unwrap_or("");
    if key.is_empty() {
        return Ok((401, json!({ "error": "Missing Vercel AI Gateway API key" })));
    }
    let resp = client
        .get("https://ai-gateway.vercel.sh/v1/credits")
        .bearer_auth(key)
        .header(ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| format!("Vercel usage error: {e}"))?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        return Ok((status, json!({ "error": format!("Vercel API returned {status}") })));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok((200, data))
}

pub async fn fetch_groq(client: &reqwest::Client, connection: &Value) -> Result<(u16, Value), String> {
    let key = connection.get("apiKey").and_then(Value::as_str).unwrap_or("");
    if key.is_empty() {
        return Ok((401, json!({ "error": "Missing Groq API key" })));
    }
    let resp = client
        .get("https://api.groq.com/openai/v1/models")
        .bearer_auth(key)
        .send()
        .await
        .map_err(|e| format!("Groq usage error: {e}"))?;
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let req_limit = headers
        .get("x-ratelimit-limit-requests")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    let req_rem = headers
        .get("x-ratelimit-remaining-requests")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    if !resp.status().is_success() {
        return Ok((status, json!({ "error": format!("Groq API returned {status}") })));
    }
    Ok((200, json!({
        "quotas": {
            "requests": {
                "used": (req_limit - req_rem).max(0.0),
                "total": req_limit,
                "resetAt": Value::Null,
            }
        }
    })))
}

/// Custom credits endpoint for OpenAI/Anthropic compatible provider nodes with `quotaEnabled: true`.
pub async fn fetch_custom_credits(
    client: &reqwest::Client,
    connection: &Value,
    node: Option<&Value>,
) -> Result<(u16, Value), String> {
    let base_url = node
        .and_then(|n| n.get("baseUrl"))
        .or_else(|| connection.get("providerSpecificData").and_then(|d| d.get("baseUrl")))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_end_matches('/');
    let quota_path = node
        .and_then(|n| n.get("quotaPath"))
        .or_else(|| connection.get("providerSpecificData").and_then(|d| d.get("quotaPath")))
        .and_then(Value::as_str)
        .unwrap_or("/credits");
    if base_url.is_empty() {
        return Ok((200, json!({ "message": "Missing compatible node baseUrl" })));
    }
    let path = if quota_path.starts_with('/') {
        quota_path.to_string()
    } else {
        format!("/{quota_path}")
    };
    let key = connection
        .get("apiKey")
        .or_else(|| connection.get("accessToken"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let resp = client
        .get(format!("{base_url}{path}"))
        .bearer_auth(key)
        .header(ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| format!("Custom credits error: {e}"))?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        return Ok((status, json!({ "error": format!("Credits endpoint returned {status}") })));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok((200, data))
}
