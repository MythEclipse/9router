use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::storage::usage;

pub async fn index() -> laravel::Result<Json<Value>> {
    let history = usage::recent(100).await?;
    let totals = usage::totals().await?;
    Ok(Json(json!({ "history": history, "totals": totals })))
}

pub async fn metrics() -> laravel::Result<String> {
    let totals = usage::totals().await?;
    let requests = totals.get("requests").and_then(Value::as_i64).unwrap_or(0);
    let prompt = totals.get("promptTokens").and_then(Value::as_i64).unwrap_or(0);
    let completion = totals.get("completionTokens").and_then(Value::as_i64).unwrap_or(0);
    Ok(format!(
        "# HELP nine_router_requests_total Total gateway requests\n# TYPE nine_router_requests_total counter\nnine_router_requests_total {requests}\n# TYPE nine_router_prompt_tokens_total counter\nnine_router_prompt_tokens_total {prompt}\n# TYPE nine_router_completion_tokens_total counter\nnine_router_completion_tokens_total {completion}\n"
    ))
}

fn tokens(entry: &Value) -> i64 {
    entry.get("promptTokens").and_then(Value::as_i64).unwrap_or(0)
        + entry.get("completionTokens").and_then(Value::as_i64).unwrap_or(0)
}

fn group_by<'a>(entries: &'a [Value], field: &str) -> std::collections::BTreeMap<String, Vec<&'a Value>> {
    let mut groups: std::collections::BTreeMap<String, Vec<&Value>> = Default::default();
    for entry in entries {
        let key = entry
            .get(field)
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        groups.entry(key).or_default().push(entry);
    }
    groups
}

fn summarize(entries: &[&Value]) -> Value {
    let requests = entries.len() as i64;
    let prompt_tokens: i64 = entries
        .iter()
        .filter_map(|e| e.get("promptTokens").and_then(Value::as_i64))
        .sum();
    let completion_tokens: i64 = entries
        .iter()
        .filter_map(|e| e.get("completionTokens").and_then(Value::as_i64))
        .sum();
    let cached_tokens: i64 = entries
        .iter()
        .filter_map(|e| e.get("cachedTokens").and_then(Value::as_i64))
        .sum();
    let total_tokens = prompt_tokens + completion_tokens;
    let cost: f64 = entries
        .iter()
        .filter_map(|e| e.get("cost").and_then(Value::as_f64))
        .sum();
    let latencies: Vec<i64> = entries
        .iter()
        .filter_map(|e| e.get("latencyMs").and_then(Value::as_i64))
        .collect();
    let avg_latency = if latencies.is_empty() {
        0
    } else {
        latencies.iter().sum::<i64>() / latencies.len() as i64
    };
    json!({
        "requests": requests,
        "promptTokens": prompt_tokens,
        "completionTokens": completion_tokens,
        "cachedTokens": cached_tokens,
        "tokens": total_tokens,
        "totalTokens": total_tokens,
        "cost": cost,
        "avgLatencyMs": avg_latency,
    })
}

fn query_period(request: &laravel::http::Request) -> Option<String> {
    request.uri().query().and_then(|q| {
        q.split('&').find_map(|pair| {
            let (k, v) = pair.split_once('=')?;
            (k == "period").then(|| v.to_string())
        })
    })
}

fn period_since(period: Option<&str>) -> Option<String> {
    period.and_then(usage::period_cutoff)
}

/// Aggregated usage payload shared by the API and the Analytics dashboard page.
pub async fn stats_payload(period: Option<&str>) -> laravel::Result<Value> {
    let since = period_since(period);
    let entries = usage::recent_since(2000, since.as_deref()).await?;
    let by_provider: serde_json::Map<String, Value> = group_by(&entries, "provider")
        .into_iter()
        .map(|(key, list)| (key, summarize(&list)))
        .collect();
    let by_model: serde_json::Map<String, Value> = group_by(&entries, "model")
        .into_iter()
        .map(|(key, list)| (key, summarize(&list)))
        .collect();
    let totals = usage::totals_since(since.as_deref()).await?;
    let total_prompt = totals.get("promptTokens").and_then(Value::as_i64).unwrap_or(0);
    let total_completion = totals.get("completionTokens").and_then(Value::as_i64).unwrap_or(0);
    let total_cached: i64 = entries
        .iter()
        .filter_map(|e| e.get("cachedTokens").and_then(Value::as_i64))
        .sum();
    let recent_requests: Vec<Value> = entries.iter().take(50).cloned().collect();
    Ok(json!({
        "period": period.unwrap_or("all"),
        "totals": totals,
        "totalRequests": totals.get("requests").and_then(Value::as_i64).unwrap_or(0),
        "totalPromptTokens": total_prompt,
        "totalInputTokens": total_prompt,
        "totalCompletionTokens": total_completion,
        "totalOutputTokens": total_completion,
        "totalCachedTokens": total_cached,
        "totalTokens": total_prompt + total_completion,
        "totalCost": totals.get("cost").and_then(Value::as_f64).unwrap_or(0.0),
        "byProvider": by_provider,
        "byModel": by_model,
        "recentRequests": recent_requests,
        "activeRequests": [],
        "errorProvider": "",
        "pending": { "byModel": {}, "byAccount": {} },
    }))
}

/// `GET /api/usage/stats` — totals plus per-provider and per-model breakdowns.
pub async fn stats(request: laravel::http::Request) -> laravel::Result<Json<Value>> {
    let period = query_period(&request);
    Ok(Json(stats_payload(period.as_deref()).await?))
}

/// `GET /api/usage/stream` — SSE stream of live usage stats.
pub async fn stream(request: laravel::http::Request) -> laravel::http::Response {
    let period = query_period(&request);
    let streamed = laravel::http::Streamed::channel(move |sender| async move {
        let mut rx = crate::services::console_log::subscribe_usage();
        let mut send_stats = true;
        loop {
            if send_stats {
                if let Ok(mut payload) = stats_payload(period.as_deref()).await {
                    if let Some(obj) = payload.as_object_mut() {
                        obj.insert("_type".into(), json!("full"));
                    }
                    let frame = format!("data: {payload}\n\n");
                    if sender.send(frame).await.is_err() {
                        break;
                    }
                }
                send_stats = false;
            }
            tokio::select! {
                res = rx.recv() => {
                    match res {
                        Ok(()) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            send_stats = true;
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
                _ = tokio::time::sleep(std::time::Duration::from_secs(15)) => {
                    if sender.send(": ping\n\n".to_string()).await.is_err() {
                        break;
                    }
                }
            }
        }
        Ok(())
    });
    laravel::http::Response::new(
        streamed
            .content_type("text/event-stream")
            .with_header("cache-control", "no-cache")
            .with_header("connection", "keep-alive")
            .with_header("x-accel-buffering", "no"),
    )
}

/// `GET /api/usage/chart` — hourly (today/24h) or daily buckets as a JSON array for Recharts.
pub async fn chart(request: laravel::http::Request) -> laravel::Result<Json<Value>> {
    let period = query_period(&request);
    let since = period_since(period.as_deref());
    let hourly = matches!(
        period.as_deref().map(str::to_ascii_lowercase).as_deref(),
        Some("today") | Some("24h")
    );
    let entries = usage::recent_since(5000, since.as_deref()).await?;
    let mut buckets: std::collections::BTreeMap<String, (i64, i64, i64, f64)> = Default::default();
    for entry in &entries {
        let key = entry
            .get("timestamp")
            .and_then(Value::as_str)
            .map(|s| {
                if hourly && s.len() >= 13 {
                    format!("{}:00", &s[..13])
                } else {
                    s.chars().take(10).collect::<String>()
                }
            })
            .unwrap_or_else(|| "unknown".into());
        let slot = buckets.entry(key).or_default();
        slot.0 += 1;
        slot.1 += entry.get("promptTokens").and_then(Value::as_i64).unwrap_or(0);
        slot.2 += entry.get("completionTokens").and_then(Value::as_i64).unwrap_or(0);
        slot.3 += entry.get("cost").and_then(Value::as_f64).unwrap_or(0.0);
    }
    let data: Vec<Value> = buckets
        .into_iter()
        .map(|(date, (requests, prompt_tokens, completion_tokens, cost))| {
            json!({
                "date": date,
                "label": date,
                "requests": requests,
                "tokens": prompt_tokens + completion_tokens,
                "promptTokens": prompt_tokens,
                "completionTokens": completion_tokens,
                "cost": cost,
            })
        })
        .collect();
    Ok(Json(Value::Array(data)))
}

/// `GET /api/usage/forecast` — 30-day projection from recent daily averages.
pub async fn forecast() -> laravel::Result<Json<Value>> {
    let entries = usage::recent(5000).await?;
    let mut days: std::collections::BTreeSet<String> = Default::default();
    for entry in &entries {
        if let Some(ts) = entry.get("timestamp").and_then(Value::as_str) {
            days.insert(ts.chars().take(10).collect());
        }
    }
    let day_count = days.len().max(1) as f64;
    let total_tokens: f64 = entries.iter().map(|e| tokens(e) as f64).sum();
    let total_cost: f64 = entries
        .iter()
        .filter_map(|e| e.get("cost").and_then(Value::as_f64))
        .sum();
    let avg_tokens = total_tokens / day_count;
    let avg_cost = total_cost / day_count;
    Ok(Json(json!({
        "days": days.len(),
        "avgDailyTokens": avg_tokens,
        "avgDailyCost": avg_cost,
        "projected30dTokens": avg_tokens * 30.0,
        "projected30dCost": avg_cost * 30.0,
    })))
}

/// `GET /api/usage/leaderboard` — top models by tokens.
pub async fn leaderboard(request: laravel::http::Request) -> laravel::Result<Json<Value>> {
    let period = query_period(&request);
    let since = period_since(period.as_deref());
    let entries = usage::recent_since(5000, since.as_deref()).await?;
    let mut rows: Vec<Value> = group_by(&entries, "model")
        .into_iter()
        .map(|(model, list)| {
            let mut summary = summarize(&list);
            summary["model"] = json!(model);
            summary
        })
        .collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.get("tokens").and_then(Value::as_i64).unwrap_or(0)));
    rows.truncate(20);
    Ok(Json(json!({ "leaderboard": rows })))
}

/// `GET /api/usage/logs` and `/history` — recent usage entries.
pub async fn logs() -> laravel::Result<Json<Value>> {
    Ok(Json(json!({ "logs": usage::recent(200).await? })))
}

/// `GET /api/usage/errors` — error classification summary + recent error rows.
pub async fn errors(request: laravel::http::Request) -> laravel::Result<Json<Value>> {
    let period = query_period(&request);
    let since = period_since(period.as_deref());
    let all = usage::recent_since(1000, since.as_deref()).await?;
    let total = all.len() as i64;
    let error_entries: Vec<Value> = all
        .into_iter()
        .filter(|entry| entry.get("status").and_then(Value::as_str) != Some("success"))
        .collect();
    let error_count = error_entries.len() as i64;
    let mut by_status: serde_json::Map<String, Value> = Default::default();
    let mut by_model_map: std::collections::BTreeMap<String, (i64, i64)> = Default::default();
    for entry in &error_entries {
        let status = entry
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("error")
            .to_string();
        let slot = by_status
            .entry(status)
            .or_insert_with(|| json!({ "count": 0, "tokens": 0 }));
        if let Some(obj) = slot.as_object_mut() {
            let c = obj.get("count").and_then(Value::as_i64).unwrap_or(0) + 1;
            let t = obj.get("tokens").and_then(Value::as_i64).unwrap_or(0) + tokens(entry);
            obj.insert("count".into(), json!(c));
            obj.insert("tokens".into(), json!(t));
        }
        let model = entry
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let mslot = by_model_map.entry(model).or_default();
        mslot.0 += 1;
        mslot.1 += tokens(entry);
    }
    let mut by_model: Vec<Value> = by_model_map
        .into_iter()
        .map(|(model, (errors, total_tokens))| json!({ "model": model, "errors": errors, "totalTokens": total_tokens }))
        .collect();
    by_model.sort_by_key(|row| std::cmp::Reverse(row.get("errors").and_then(Value::as_i64).unwrap_or(0)));
    let error_rate = if total == 0 {
        0.0
    } else {
        ((error_count as f64 / total as f64) * 1000.0).round() / 10.0
    };
    Ok(Json(json!({
        "total": total,
        "errors": error_count,
        "errorRate": error_rate,
        "byStatus": by_status,
        "byModel": by_model,
        "topErrorModels": by_model,
        "entries": error_entries,
    })))
}

/// `GET /api/usage/latency` — latency distribution summary.
pub async fn latency_payload(period: Option<&str>) -> laravel::Result<Value> {
    let since = period_since(period);
    let mut values: Vec<i64> = usage::recent_since(2000, since.as_deref())
        .await?
        .iter()
        .filter_map(|entry| entry.get("latencyMs").and_then(Value::as_i64))
        .collect();
    values.sort_unstable();
    let count = values.len();
    let avg = if count == 0 {
        0
    } else {
        values.iter().sum::<i64>() / count as i64
    };
    let p95 = if count == 0 {
        0
    } else {
        values[(count as f64 * 0.95) as usize % count]
    };
    Ok(json!({
        "count": count,
        "avgMs": avg,
        "p95Ms": p95,
        "maxMs": values.last().copied().unwrap_or(0),
    }))
}

/// `GET /api/usage/latency` — latency percentiles across recent requests.
pub async fn latency(request: laravel::http::Request) -> laravel::Result<Json<Value>> {
    let period = query_period(&request);
    Ok(Json(latency_payload(period.as_deref()).await?))
}

/// `GET /api/usage/model-comparison` — per-model performance comparison.
pub async fn model_comparison_payload(period: Option<&str>) -> laravel::Result<Value> {
    let since = period_since(period);
    let entries = usage::recent_since(5000, since.as_deref()).await?;
    let rows: Vec<Value> = group_by(&entries, "model")
        .into_iter()
        .map(|(model, list)| {
            let mut summary = summarize(&list);
            summary["model"] = json!(model);
            summary
        })
        .collect();
    Ok(json!({ "models": rows }))
}

pub async fn model_comparison(request: laravel::http::Request) -> laravel::Result<Json<Value>> {
    let period = query_period(&request);
    Ok(Json(model_comparison_payload(period.as_deref()).await?))
}

/// `GET /api/usage/pools` and `/providers` — grouped usage.
pub async fn pools(request: laravel::http::Request) -> laravel::Result<Json<Value>> {
    let period = query_period(&request);
    let since = period_since(period.as_deref());
    let entries = usage::recent_since(5000, since.as_deref()).await?;
    let rows: Vec<Value> = group_by(&entries, "connectionId")
        .into_iter()
        .map(|(pool, list)| {
            let mut summary = summarize(&list);
            summary["pool"] = json!(pool);
            summary
        })
        .collect();
    Ok(Json(json!({ "pools": rows })))
}

pub async fn providers_usage(request: laravel::http::Request) -> laravel::Result<Json<Value>> {
    let period = query_period(&request);
    let since = period_since(period.as_deref());
    let entries = usage::recent_since(5000, since.as_deref()).await?;
    let rows: Vec<Value> = group_by(&entries, "provider")
        .into_iter()
        .map(|(provider, list)| {
            let mut summary = summarize(&list);
            summary["provider"] = json!(provider);
            summary
        })
        .collect();
    Ok(Json(json!({ "providers": rows })))
}

/// `GET /api/usage/sparks` — hourly buckets for the selected period.
pub async fn sparks(request: laravel::http::Request) -> laravel::Result<Json<Value>> {
    let period = query_period(&request);
    let since = period_since(period.as_deref());
    let entries = usage::recent_since(5000, since.as_deref()).await?;
    let mut buckets: std::collections::BTreeMap<String, (i64, i64)> = Default::default();
    for entry in &entries {
        if let Some(ts) = entry.get("timestamp").and_then(Value::as_str)
            && ts.len() >= 13
        {
            let hour = ts.chars().take(13).collect::<String>();
            let slot = buckets.entry(hour).or_default();
            slot.0 += 1;
            slot.1 += tokens(entry);
        }
    }
    let data: Vec<Value> = buckets
        .into_iter()
        .map(|(hour, (requests, tokens))| json!({ "hour": hour, "requests": requests, "tokens": tokens }))
        .collect();
    Ok(Json(json!({ "sparks": data })))
}

/// `GET /api/usage/token-savings` — estimated savings from cached prompts.
pub async fn token_savings(request: laravel::http::Request) -> laravel::Result<Json<Value>> {
    let period = query_period(&request);
    let since = period_since(period.as_deref());
    let entries = usage::recent_since(5000, since.as_deref()).await?;
    let mut cached_requests = 0i64;
    let mut cached_tokens = 0i64;
    for entry in &entries {
        if entry.get("cached").and_then(Value::as_bool).unwrap_or(false) {
            cached_requests += 1;
            cached_tokens += entry.get("promptTokens").and_then(Value::as_i64).unwrap_or(0);
        }
    }
    let saved = cached_tokens / 2;
    Ok(Json(json!({
        "totals": {
            "savedTokens": saved,
            "savedCost": 0.0,
            "requests": cached_requests,
        },
        "models": [],
        "savedTokens": saved,
        "cachedRequests": cached_requests,
        "cachedTokens": cached_tokens,
        "estimatedSavingsTokens": saved,
    })))
}

/// `GET /api/usage/api-keys` — per-key usage.
pub async fn by_api_key(request: laravel::http::Request) -> laravel::Result<Json<Value>> {
    let period = query_period(&request);
    let since = period_since(period.as_deref());
    let entries = usage::recent_since(5000, since.as_deref()).await?;
    let rows: Vec<Value> = group_by(&entries, "apiKey")
        .into_iter()
        .map(|(api_key, list)| {
            let mut summary = summarize(&list);
            summary["apiKey"] = json!(api_key);
            summary
        })
        .collect();
    Ok(Json(json!({ "apiKeys": rows })))
}

/// `GET /api/usage/available-models` — model ids that have recorded usage.
pub async fn available_models() -> laravel::Result<Json<Value>> {
    let entries = usage::recent(5000).await?;
    let mut models: Vec<String> = entries
        .iter()
        .filter_map(|entry| entry.get("model").and_then(Value::as_str).map(str::to_string))
        .collect();
    models.sort();
    models.dedup();
    Ok(Json(json!({ "models": models })))
}

/// `GET /api/usage/ceiling` — remaining quota for API keys with limits.
pub async fn ceiling() -> laravel::Result<Json<Value>> {
    let keys = crate::services::storage::api_keys::list().await?;
    let rows: Vec<Value> = keys
        .iter()
        .filter(|key| {
            key.get("tokenLimit").and_then(Value::as_i64).unwrap_or(0) > 0
                || key.get("requestLimit").and_then(Value::as_i64).unwrap_or(0) > 0
        })
        .map(|key| {
            let token_limit = key.get("tokenLimit").and_then(Value::as_i64).unwrap_or(0);
            let used_tokens = key.get("usedTokens").and_then(Value::as_i64).unwrap_or(0);
            let request_limit = key.get("requestLimit").and_then(Value::as_i64).unwrap_or(0);
            let used_requests = key.get("usedRequests").and_then(Value::as_i64).unwrap_or(0);
            json!({
                "id": key.get("id"),
                "name": key.get("name"),
                "tokensRemaining": if token_limit > 0 { (token_limit - used_tokens).max(0) } else { -1 },
                "requestsRemaining": if request_limit > 0 { (request_limit - used_requests).max(0) } else { -1 },
            })
        })
        .collect();
    Ok(Json(json!({ "ceilings": rows })))
}

/// `GET /api/usage/anomalies` — daily cost outliers versus the mean.
pub async fn anomalies(request: laravel::http::Request) -> laravel::Result<Json<Value>> {
    let period = query_period(&request);
    let since = period_since(period.as_deref());
    let entries = usage::recent_since(5000, since.as_deref()).await?;
    let mut days: std::collections::BTreeMap<String, f64> = Default::default();
    for entry in &entries {
        let day = entry
            .get("timestamp")
            .and_then(Value::as_str)
            .map(|s| s.chars().take(10).collect::<String>())
            .unwrap_or_default();
        *days.entry(day).or_default() += entry.get("cost").and_then(Value::as_f64).unwrap_or(0.0);
    }
    let count = days.len();
    let mean = if count == 0 {
        0.0
    } else {
        days.values().sum::<f64>() / count as f64
    };
    let anomalies: Vec<Value> = days
        .into_iter()
        .filter(|(_, cost)| mean > 0.0 && *cost > mean * 2.0)
        .map(|(day, cost)| json!({ "date": day, "cost": cost, "ratio": if mean > 0.0 { cost / mean } else { 0.0 } }))
        .collect();
    Ok(Json(json!({ "anomalies": anomalies, "meanDailyCost": mean })))
}

/// `GET /api/usage/request-logs` and `/request-details` — detailed usage records.
pub async fn request_details() -> laravel::Result<Json<Value>> {
    Ok(Json(json!({ "requests": usage::recent(200).await? })))
}

/// `GET /api/usage/request-details/{id}` — single request detail record.
pub async fn request_detail_show(Params(id): Params<String>) -> laravel::Result<laravel::http::Response> {
    let entries = usage::recent(500).await?;
    let found = entries.into_iter().find(|entry| {
        entry
            .get("id")
            .and_then(Value::as_i64)
            .map(|n| n.to_string())
            .as_deref()
            == Some(id.as_str())
            || entry.get("requestId").and_then(Value::as_str) == Some(id.as_str())
    });
    match found {
        Some(item) => Ok(laravel::http::Response::new(Json(item))),
        None => Ok(laravel::http::Response::new(Json(json!({ "error": "Request detail not found" }))).with_status(404)),
    }
}

/// `GET /api/usage/antigravity-tier` — tier metadata from stored Antigravity connections.
pub async fn antigravity_tier() -> laravel::Result<Json<Value>> {
    let conns = crate::services::storage::providers::list_by_provider("antigravity").await?;
    let available = !conns.is_empty();
    let tier = conns
        .first()
        .and_then(|c| c.get("providerSpecificData"))
        .and_then(|d| d.get("tier"))
        .and_then(Value::as_str)
        .unwrap_or("standard");
    Ok(Json(json!({ "tier": tier, "available": available })))
}

/// `GET /api/usage/{connectionId}` — real upstream quota summary for one provider connection.
pub async fn connection_usage(
    Params(connection_id): Params<String>,
    request: laravel::http::Request,
) -> laravel::Result<laravel::http::Response> {
    let force = request
        .uri()
        .query()
        .is_some_and(|q| q.split('&').any(|pair| pair == "force=1" || pair == "force=true"));
    crate::services::quota::fetch_connection_quota(&connection_id, force).await
}

/// `POST /api/usage/{connectionId}/claude-reset` — spend one Claude limit-reset grant.
pub async fn claude_reset(
    Params(connection_id): Params<String>,
    request: laravel::http::Request,
) -> laravel::Result<laravel::http::Response> {
    let Some(conn) = crate::services::storage::providers::get(&connection_id).await? else {
        return Ok(laravel::http::Response::new(Json(json!({ "error": "Connection not found" }))).with_status(404));
    };
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let grant_id = body.get("grantId").and_then(Value::as_str);
    let (status, payload) = crate::services::quota::claude::consume_reset_grant(&conn, grant_id).await;
    Ok(laravel::http::Response::new(Json(payload)).with_status(status))
}

/// `GET /api/usage/{connectionId}/codex-reset-credits` — read available Codex reset credits.
pub async fn codex_reset_credits_get(
    Params(connection_id): Params<String>,
) -> laravel::Result<laravel::http::Response> {
    let Some(conn) = crate::services::storage::providers::get(&connection_id).await? else {
        return Ok(laravel::http::Response::new(Json(json!({ "error": "Connection not found" }))).with_status(404));
    };
    let (status, payload) = crate::services::quota::codex::reset_credits(&conn, false).await;
    Ok(laravel::http::Response::new(Json(payload)).with_status(status))
}

/// `POST /api/usage/{connectionId}/codex-reset-credits` — redeem a Codex reset credit.
pub async fn codex_reset_credits_post(
    Params(connection_id): Params<String>,
) -> laravel::Result<laravel::http::Response> {
    let Some(conn) = crate::services::storage::providers::get(&connection_id).await? else {
        return Ok(laravel::http::Response::new(Json(json!({ "error": "Connection not found" }))).with_status(404));
    };
    let (status, payload) = crate::services::quota::codex::reset_credits(&conn, true).await;
    Ok(laravel::http::Response::new(Json(payload)).with_status(status))
}
