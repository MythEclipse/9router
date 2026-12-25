use laravel::db;
use serde_json::{Value, json};

use super::now_iso;

pub struct UsageEntry<'a> {
    pub provider: &'a str,
    pub model: &'a str,
    pub requested_model: Option<&'a str>,
    pub connection_id: Option<&'a str>,
    pub api_key: Option<&'a str>,
    pub endpoint: &'a str,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub cached_tokens: i64,
    pub cost: f64,
    pub status: &'a str,
    pub request_id: &'a str,
    pub latency_ms: Option<i64>,
    pub ttft_ms: Option<i64>,
    pub cached: bool,
    pub is_combo: bool,
    pub meta: Option<&'a str>,
}

pub async fn record(entry: &UsageEntry<'_>) -> laravel::Result<()> {
    let timestamp = now_iso();
    let tokens = json!({
        "prompt": entry.prompt_tokens,
        "completion": entry.completion_tokens,
        "cached": entry.cached_tokens,
    })
    .to_string();
    let cached = if entry.cached || entry.cached_tokens > 0 { 1 } else { 0 };
    let meta_owned = if entry.requested_model.is_some() || entry.is_combo {
        let mut obj = entry
            .meta
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .filter(|v| v.is_object())
            .unwrap_or_else(|| json!({}));
        if let Some(map) = obj.as_object_mut() {
            if let Some(req_model) = entry.requested_model {
                map.insert("requestedModel".into(), json!(req_model));
            }
            if entry.is_combo {
                map.insert("isCombo".into(), json!(true));
            }
        }
        Some(obj.to_string())
    } else {
        entry.meta.map(str::to_string)
    };
    let meta = meta_owned.as_deref();

    db::query!(
        "INSERT INTO usageHistory (timestamp, provider, model, connectionId, apiKey, endpoint, promptTokens, completionTokens, cost, status, tokens, meta, requestId, latencyMs, ttftMs, cached) VALUES ({timestamp}, {entry.provider}, {entry.model}, {entry.connection_id}, {entry.api_key}, {entry.endpoint}, {entry.prompt_tokens}, {entry.completion_tokens}, {entry.cost}, {entry.status}, {tokens}, {meta}, {entry.request_id}, {entry.latency_ms}, {entry.ttft_ms}, {cached})"
    )
    .insert()
    .await?;
    crate::services::console_log::notify_usage();
    Ok(())
}

/// Compute the UTC RFC3339 millisecond lower-bound timestamp for a usage period filter.
/// Returns `None` for `"all"`, empty strings, or unrecognized values (no lower bound).
pub fn period_cutoff(period: &str) -> Option<String> {
    let now = chrono::Utc::now();
    let cutoff = match period.trim().to_ascii_lowercase().as_str() {
        "today" => now.date_naive().and_hms_opt(0, 0, 0)?.and_utc(),
        "24h" => now - chrono::Duration::hours(24),
        "7d" => now - chrono::Duration::days(7),
        "30d" => now - chrono::Duration::days(30),
        "60d" => now - chrono::Duration::days(60),
        _ => return None,
    };
    Some(cutoff.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

fn map_usage_rows(rows: &[laravel::db::Row]) -> laravel::Result<Vec<serde_json::Value>> {
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let id: i64 = row.try_get("id")?;
        let timestamp: String = row.try_get("timestamp")?;
        let provider: Option<String> = row.try_get::<Option<String>>("provider")?;
        let model: Option<String> = row.try_get::<Option<String>>("model")?;
        let connection_id: Option<String> = row.try_get::<Option<String>>("connectionId")?;
        let api_key: Option<String> = row.try_get::<Option<String>>("apiKey")?;
        let endpoint: Option<String> = row.try_get::<Option<String>>("endpoint")?;
        let prompt_tokens: i64 = row.try_get::<Option<i64>>("promptTokens")?.unwrap_or(0);
        let completion_tokens: i64 = row.try_get::<Option<i64>>("completionTokens")?.unwrap_or(0);
        let cost: f64 = row.try_get::<Option<f64>>("cost")?.unwrap_or(0.0);
        let status: Option<String> = row.try_get::<Option<String>>("status")?;
        let tokens_raw: Option<String> = row.try_get::<Option<String>>("tokens")?;
        let meta_raw: Option<String> = row.try_get::<Option<String>>("meta")?;
        let request_id: Option<String> = row.try_get::<Option<String>>("requestId")?;
        let latency_ms: Option<i64> = row.try_get::<Option<i64>>("latencyMs")?;
        let ttft_ms: Option<i64> = row.try_get::<Option<i64>>("ttftMs")?;
        let cached: i64 = row.try_get::<Option<i64>>("cached")?.unwrap_or(0);

        let tokens_json = tokens_raw
            .as_deref()
            .and_then(|s| serde_json::from_str::<Value>(s).ok());
        let cached_tokens = tokens_json
            .as_ref()
            .and_then(|t| {
                t.get("cached")
                    .or_else(|| t.get("cached_tokens"))
                    .or_else(|| t.get("cache_read_input_tokens"))
                    .and_then(Value::as_i64)
            })
            .unwrap_or(0);
        let meta_json = meta_raw.as_deref().and_then(|s| serde_json::from_str::<Value>(s).ok());
        let requested_model = meta_json
            .as_ref()
            .and_then(|m| {
                m.get("requestedModel")
                    .or_else(|| m.get("combo"))
                    .and_then(Value::as_str)
            })
            .map(str::to_string);
        let is_combo = meta_json
            .as_ref()
            .and_then(|m| m.get("isCombo"))
            .and_then(Value::as_bool)
            .unwrap_or(false);

        out.push(json!({
            "id": id,
            "timestamp": timestamp,
            "provider": provider,
            "model": model,
            "requestedModel": requested_model,
            "isCombo": is_combo,
            "connectionId": connection_id,
            "apiKey": api_key,
            "endpoint": endpoint,
            "promptTokens": prompt_tokens,
            "completionTokens": completion_tokens,
            "cachedTokens": cached_tokens,
            "cost": cost,
            "status": status,
            "requestId": request_id,
            "latencyMs": latency_ms,
            "ttftMs": ttft_ms,
            "cached": cached != 0 || cached_tokens > 0,
        }));
    }
    Ok(out)
}

pub async fn recent(limit: i64) -> laravel::Result<Vec<serde_json::Value>> {
    recent_since(limit, None).await
}

pub async fn recent_since(limit: i64, since: Option<&str>) -> laravel::Result<Vec<serde_json::Value>> {
    let rows = if let Some(cutoff) = since {
        db::query!(
            "SELECT id, timestamp, provider, model, connectionId, apiKey, endpoint, promptTokens, completionTokens, cost, status, tokens, meta, requestId, latencyMs, ttftMs, cached FROM usageHistory WHERE timestamp >= {cutoff} ORDER BY id DESC LIMIT {limit}"
        )
        .select()
        .await?
    } else {
        db::query!(
            "SELECT id, timestamp, provider, model, connectionId, apiKey, endpoint, promptTokens, completionTokens, cost, status, tokens, meta, requestId, latencyMs, ttftMs, cached FROM usageHistory ORDER BY id DESC LIMIT {limit}"
        )
        .select()
        .await?
    };
    map_usage_rows(&rows)
}

pub async fn totals() -> laravel::Result<serde_json::Value> {
    totals_since(None).await
}

pub async fn totals_since(since: Option<&str>) -> laravel::Result<serde_json::Value> {
    let row = if let Some(cutoff) = since {
        db::query!(
            "SELECT COUNT(*) AS requests, COALESCE(SUM(promptTokens), 0) AS prompt_tokens, COALESCE(SUM(completionTokens), 0) AS completion_tokens, COALESCE(SUM(cost), 0.0) AS cost FROM usageHistory WHERE timestamp >= {cutoff}"
        )
        .select_one()
        .await?
    } else {
        db::query!(
            "SELECT COUNT(*) AS requests, COALESCE(SUM(promptTokens), 0) AS prompt_tokens, COALESCE(SUM(completionTokens), 0) AS completion_tokens, COALESCE(SUM(cost), 0.0) AS cost FROM usageHistory"
        )
        .select_one()
        .await?
    };
    match row {
        Some(row) => {
            let requests: i64 = row.try_get::<Option<i64>>("requests")?.unwrap_or(0);
            let prompt_tokens: i64 = row.try_get::<Option<i64>>("prompt_tokens")?.unwrap_or(0);
            let completion_tokens: i64 = row.try_get::<Option<i64>>("completion_tokens")?.unwrap_or(0);
            let cost: f64 = row.try_get::<Option<f64>>("cost")?.unwrap_or(0.0);
            Ok(json!({
                "requests": requests,
                "promptTokens": prompt_tokens,
                "completionTokens": completion_tokens,
                "cost": cost,
            }))
        }
        None => Ok(json!({ "requests": 0, "promptTokens": 0, "completionTokens": 0, "cost": 0.0 })),
    }
}

/// Requests and total tokens recorded for an API key in the last `seconds`.
pub async fn window_usage(api_key_id: &str, seconds: i64) -> laravel::Result<(i64, i64)> {
    let cutoff =
        (chrono::Utc::now() - chrono::Duration::seconds(seconds)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let row = db::query!(
        "SELECT COUNT(*) AS requests, COALESCE(SUM(promptTokens), 0) + COALESCE(SUM(completionTokens), 0) AS tokens FROM usageHistory WHERE apiKey = {api_key_id} AND timestamp >= {cutoff}"
    )
    .select_one()
    .await?;
    match row {
        Some(row) => {
            let requests: i64 = row.try_get::<Option<i64>>("requests")?.unwrap_or(0);
            let tokens: i64 = row.try_get::<Option<i64>>("tokens")?.unwrap_or(0);
            Ok((requests, tokens))
        }
        None => Ok((0, 0)),
    }
}
