//! Extended quota fetchers for DeepSeek, CodeBuddy, Kimi, Qoder, Cursor, GLM,
//! MiniMax, Grok CLI, Ollama, ClinePass, Zed, Vercel AI Gateway, Groq, and
//! compatible nodes (`customCredits`).

use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderName, HeaderValue};
use serde_json::{Value, json};

use crate::services::gateway::providers as registry;
use crate::services::quota::{parse_reset_time, parse_timestamp_ms};

pub async fn fetch_deepseek(
    client: &crate::services::gateway::proxy::RelayClient,
    connection: &Value,
) -> Result<(u16, Value), String> {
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

const CODEBUDDY_REFILL_GAP_MS: i64 = 2 * 24 * 60 * 60 * 1000;

fn codebuddy_label(provider: &str) -> &'static str {
    if provider == "codebuddy-cn" {
        "CodeBuddy CN"
    } else {
        "CodeBuddy"
    }
}

fn codebuddy_num(precise: Option<&Value>, plain: Option<&Value>) -> f64 {
    let val = precise.filter(|v| !v.is_null()).or(plain);
    let Some(v) = val else {
        return 0.0;
    };
    let parsed = v
        .as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        .unwrap_or(0.0);
    if parsed.is_finite() { parsed } else { 0.0 }
}

fn codebuddy_cycle_end_ms(acc: &Value) -> i64 {
    acc.get("CycleEndTime").and_then(parse_timestamp_ms).unwrap_or(i64::MAX)
}

fn codebuddy_is_refill(acc: &Value) -> bool {
    let Some(ce) = acc.get("CycleEndTime").and_then(parse_timestamp_ms) else {
        return false;
    };
    let Some(de) = acc.get("DeductionEndTime").and_then(parse_timestamp_ms) else {
        return false;
    };
    de - ce > CODEBUDDY_REFILL_GAP_MS
}

fn codebuddy_refill_cadence(acc: &Value) -> &'static str {
    if let (Some(start), Some(end)) = (
        acc.get("CycleStartTime").and_then(parse_timestamp_ms),
        acc.get("CycleEndTime").and_then(parse_timestamp_ms),
    ) {
        let days = (end - start) as f64 / 86_400_000.0;
        if days <= 1.5 {
            return "Daily";
        }
        if days <= 10.0 {
            return "Weekly";
        }
    }
    "Monthly"
}

/// Parse Tencent billing `POST /v2/billing/meter/get-user-resource` payload
/// into `{ plan, quotas }` with recurring refill packs ordered before bonus packs.
pub fn parse_codebuddy_usage_response(provider: &str, data: &Value) -> Value {
    let label = codebuddy_label(provider);
    if data.get("code").and_then(Value::as_i64) != Some(0) {
        let msg = data.get("msg").and_then(Value::as_str).unwrap_or("unknown");
        return json!({ "message": format!("{label} quota error: {msg}") });
    }

    let accounts = data
        .get("data")
        .and_then(|d| d.get("Response"))
        .and_then(|r| r.get("Data"))
        .and_then(|d| d.get("Accounts"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    if accounts.is_empty() {
        return json!({ "message": format!("{label} connected. No credit package found.") });
    }

    let mut refills: Vec<&Value> = accounts.iter().filter(|a| codebuddy_is_refill(a)).collect();
    let mut bonuses: Vec<&Value> = accounts.iter().filter(|a| !codebuddy_is_refill(a)).collect();
    refills.sort_by_key(|a| codebuddy_cycle_end_ms(a));
    bonuses.sort_by_key(|a| codebuddy_cycle_end_ms(a));

    let mut quotas = serde_json::Map::new();
    let mut seen_refill: std::collections::HashMap<&'static str, usize> = std::collections::HashMap::new();
    for acc in &refills {
        let base = codebuddy_refill_cadence(acc);
        let count = seen_refill.entry(base).or_insert(0);
        *count += 1;
        let name = if *count > 1 {
            format!("{base} {}", *count)
        } else {
            base.to_string()
        };
        quotas.insert(
            name,
            json!({
                "used": codebuddy_num(acc.get("CycleCapacityUsedPrecise"), acc.get("CycleCapacityUsed")),
                "total": codebuddy_num(acc.get("CycleCapacitySizePrecise"), acc.get("CycleCapacitySize")),
                "resetAt": acc.get("CycleEndTime").and_then(parse_reset_time),
                "unlimited": false,
                "pooled": true,
                "recurring": true,
            }),
        );
    }

    for (i, acc) in bonuses.iter().enumerate() {
        quotas.insert(
            format!("Bonus Pack {}", i + 1),
            json!({
                "used": codebuddy_num(acc.get("CapacityUsedPrecise"), acc.get("CapacityUsed")),
                "total": codebuddy_num(acc.get("CapacitySizePrecise"), acc.get("CapacitySize")),
                "resetAt": acc.get("CycleEndTime").and_then(parse_reset_time),
                "unlimited": false,
                "pooled": true,
                "recurring": false,
            }),
        );
    }

    let base_pkg = refills.first().copied().or_else(|| accounts.first());
    let plan = base_pkg
        .and_then(|pkg| {
            pkg.get("PackageName")
                .or_else(|| pkg.get("SubProductName"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("CodeBuddy");

    json!({
        "plan": plan,
        "quotas": Value::Object(quotas),
    })
}

pub async fn fetch_codebuddy_from_url(
    client: &crate::services::gateway::proxy::RelayClient,
    provider: &str,
    url: &str,
    connection: &Value,
) -> Result<(u16, Value), String> {
    let label = codebuddy_label(provider);
    let token = connection
        .get("accessToken")
        .or_else(|| connection.get("apiKey"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if token.is_empty() {
        return Ok((401, json!({ "error": format!("Missing {label} credentials") })));
    }

    let mut req = client.post(url);
    if let Some(headers) = registry::find(provider)
        .and_then(|e| e.get("transport"))
        .and_then(|t| t.get("headers"))
        .and_then(Value::as_object)
    {
        for (k, v) in headers {
            if let (Some(vs), Ok(hn), Ok(hv)) = (
                v.as_str(),
                HeaderName::from_bytes(k.as_bytes()),
                HeaderValue::from_str(v.as_str().unwrap_or("")),
            ) && !vs.is_empty()
            {
                req = req.header(hn, hv);
            }
        }
    }

    let resp = req
        .bearer_auth(token)
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json")
        .body("{}")
        .send()
        .await
        .map_err(|e| format!("{label} usage error: {e}"))?;

    let status = resp.status().as_u16();
    if status == 401 || status == 403 {
        return Ok((
            401,
            json!({ "error": format!("{label} credential invalid or expired.") }),
        ));
    }
    if !resp.status().is_success() {
        return Ok((
            status,
            json!({ "error": format!("{label} quota API error ({status}).") }),
        ));
    }

    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok((200, parse_codebuddy_usage_response(provider, &data)))
}

pub async fn fetch_codebuddy(
    client: &crate::services::gateway::proxy::RelayClient,
    provider: &str,
    connection: &Value,
) -> Result<(u16, Value), String> {
    let default_url = if provider == "codebuddy-cn" {
        "https://copilot.tencent.com/v2/billing/meter/get-user-resource"
    } else {
        "https://www.codebuddy.ai/v2/billing/meter/get-user-resource"
    };
    let url = registry::find(provider)
        .and_then(|e| e.get("transport"))
        .and_then(|t| t.get("usage"))
        .and_then(|u| u.get("url"))
        .and_then(Value::as_str)
        .unwrap_or(default_url);
    fetch_codebuddy_from_url(client, provider, url, connection).await
}

pub async fn fetch_kimi(
    client: &crate::services::gateway::proxy::RelayClient,
    connection: &Value,
) -> Result<(u16, Value), String> {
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
    client: &crate::services::gateway::proxy::RelayClient,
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

pub async fn fetch_cursor(
    client: &crate::services::gateway::proxy::RelayClient,
    connection: &Value,
) -> Result<(u16, Value), String> {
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
    client: &crate::services::gateway::proxy::RelayClient,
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
    client: &crate::services::gateway::proxy::RelayClient,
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

pub async fn fetch_grok_cli(
    client: &crate::services::gateway::proxy::RelayClient,
    connection: &Value,
) -> Result<(u16, Value), String> {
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

pub async fn fetch_ollama(
    client: &crate::services::gateway::proxy::RelayClient,
    connection: &Value,
) -> Result<(u16, Value), String> {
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

pub async fn fetch_clinepass(
    client: &crate::services::gateway::proxy::RelayClient,
    connection: &Value,
) -> Result<(u16, Value), String> {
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

pub async fn fetch_zed(
    client: &crate::services::gateway::proxy::RelayClient,
    connection: &Value,
) -> Result<(u16, Value), String> {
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

pub async fn fetch_vercel(
    client: &crate::services::gateway::proxy::RelayClient,
    connection: &Value,
) -> Result<(u16, Value), String> {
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

pub async fn fetch_groq(
    client: &crate::services::gateway::proxy::RelayClient,
    connection: &Value,
) -> Result<(u16, Value), String> {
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
    Ok((
        200,
        json!({
            "quotas": {
                "requests": {
                    "used": (req_limit - req_rem).max(0.0),
                    "total": req_limit,
                    "resetAt": Value::Null,
                }
            }
        }),
    ))
}

/// Custom credits endpoint for OpenAI/Anthropic compatible provider nodes with `quotaEnabled: true`.
pub async fn fetch_custom_credits(
    client: &crate::services::gateway::proxy::RelayClient,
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
    if path.starts_with("//") {
        return Ok((400, json!({ "error": "Invalid quotaPath" })));
    }
    let full_url = format!("{base_url}{path}");
    let allow_test_loopback = std::env::var("APP_ENV").as_deref() == Ok("testing")
        && (full_url.starts_with("http://127.0.0.1:") || full_url.starts_with("http://localhost:"));
    if !allow_test_loopback && let Err(err) = crate::services::gateway::proxy::validate_public_url(&full_url).await {
        return Ok((400, json!({ "error": err })));
    }
    let key = connection
        .get("apiKey")
        .or_else(|| connection.get("accessToken"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let resp = client
        .get(&full_url)
        .bearer_auth(key)
        .header(ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| format!("Custom credits error: {e}"))?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        return Ok((
            status,
            json!({ "error": format!("Credits endpoint returned {status}") }),
        ));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok((200, data))
}

/// Parse DeepAI Code `GET /deepai_code/theos` response into `{ plan, quotas }` or a status message.
pub fn parse_deepai_code_usage_response(data: &Value) -> Value {
    let parse_num = |v: Option<&Value>| -> f64 {
        v.and_then(|val| {
            val.as_f64()
                .or_else(|| val.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        })
        .filter(|n| n.is_finite())
        .unwrap_or(0.0)
    };
    if data.get("enabled").and_then(Value::as_bool) == Some(false) {
        return json!({
            "plan": "DeepAI Code",
            "message": "DeepAI Code is not enabled on this account.",
        });
    }
    let granted = parse_num(data.get("granted"));
    let balance = parse_num(data.get("balance"));
    if granted <= 0.0 {
        return json!({
            "plan": "DeepAI Code",
            "message": format!(
                "DeepAI Code connected. Balance {balance:.5} Theos, no daily allowance allocated yet."
            ),
        });
    }
    let used = (granted - balance).max(0.0);
    let remaining_pct = ((balance / granted) * 100.0).round() as i64;
    json!({
        "plan": "DeepAI Code",
        "quotas": {
            "Daily Theos": {
                "used": used,
                "total": granted,
                "remainingPercentage": remaining_pct,
                "remaining": balance,
                "resetAt": data.get("refresh_at").and_then(parse_reset_time),
                "unlimited": false,
                "unit": "Theos",
            }
        }
    })
}

pub async fn fetch_deepai_code_from_url(
    client: &crate::services::gateway::proxy::RelayClient,
    url: &str,
    connection: &Value,
) -> Result<(u16, Value), String> {
    let key = connection
        .get("apiKey")
        .or_else(|| connection.get("accessToken"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if key.is_empty() {
        return Ok((
            200,
            json!({ "message": "DeepAI Code API key not available. Add a key to view usage." }),
        ));
    }

    let mut headers = reqwest::header::HeaderMap::new();
    crate::services::gateway::chat::apply_deepai_code_headers(&mut headers);
    if let Ok(val) = HeaderValue::from_str(key) {
        headers.insert(HeaderName::from_static("api-key"), val);
    }
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));

    let resp = client
        .get(url)
        .headers(headers)
        .send()
        .await
        .map_err(|e| format!("DeepAI Code error: {e}"))?;
    let status = resp.status().as_u16();
    if status == 401 {
        return Ok((
            200,
            json!({
                "plan": "DeepAI Code",
                "message": "DeepAI Code authentication failed. Check the API key.",
            }),
        ));
    }
    if status == 403 {
        let body = resp.text().await.unwrap_or_default();
        let snippet: String = body.chars().take(120).collect();
        let suffix = if snippet.is_empty() {
            String::new()
        } else {
            format!(" ({snippet})")
        };
        return Ok((
            200,
            json!({
                "plan": "DeepAI Code",
                "message": format!("DeepAI Code has no Theos allowance available right now{suffix}."),
            }),
        ));
    }
    if status == 426 {
        return Ok((
            200,
            json!({
                "plan": "DeepAI Code",
                "message": "DeepAI Code rejected the lane version. Update 9router.",
            }),
        ));
    }
    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        let snippet: String = body.chars().take(120).collect();
        let suffix = if snippet.is_empty() {
            String::new()
        } else {
            format!(": {snippet}")
        };
        return Ok((
            200,
            json!({
                "message": format!("DeepAI Code usage API error ({status}){suffix}"),
            }),
        ));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok((200, parse_deepai_code_usage_response(&data)))
}

pub async fn fetch_deepai_code(
    client: &crate::services::gateway::proxy::RelayClient,
    connection: &Value,
) -> Result<(u16, Value), String> {
    let url = registry::find("deepai-code")
        .and_then(|e| e.get("transport"))
        .and_then(|t| t.get("usage"))
        .and_then(|u| u.get("url"))
        .and_then(Value::as_str)
        .unwrap_or("https://api.deepai.org/deepai_code/theos");
    fetch_deepai_code_from_url(client, url, connection).await
}
