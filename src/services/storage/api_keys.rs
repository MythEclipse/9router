use laravel::db;
use serde_json::{Value, json};

use super::{new_id, now_iso};

fn allowed_endpoint_items(value: &Value) -> Vec<String> {
    let parsed = match value {
        Value::String(raw) => serde_json::from_str::<Value>(raw).unwrap_or_else(|_| value.clone()),
        _ => value.clone(),
    };
    match parsed {
        Value::Array(items) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_string)
            .collect(),
        Value::String(item) => item
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

fn allowed_endpoints_value(raw: Option<String>) -> Value {
    let value = raw
        .map(|raw| serde_json::from_str::<Value>(&raw).unwrap_or(Value::String(raw)))
        .unwrap_or_else(|| json!([]));
    json!(allowed_endpoint_items(&value))
}

fn allowed_endpoints_storage(value: Option<&Value>) -> String {
    json!(value.map(allowed_endpoint_items).unwrap_or_default()).to_string()
}

fn row_to_json(row: &laravel::db::Row) -> laravel::Result<Value> {
    let get_str = |name: &str| -> laravel::Result<Option<String>> { row.try_get::<Option<String>>(name) };
    let get_i64 = |name: &str| -> laravel::Result<Option<i64>> { row.try_get::<Option<i64>>(name) };
    let get_f64 = |name: &str| -> laravel::Result<Option<f64>> { row.try_get::<Option<f64>>(name) };
    Ok(json!({
        "id": get_str("id")?,
        "key": get_str("key")?,
        "name": get_str("name")?,
        "machineId": get_str("machineId")?,
        "isActive": get_i64("isActive")?.unwrap_or(1) != 0,
        "createdAt": get_str("createdAt")?,
        "tokenLimit": get_i64("tokenLimit")?.unwrap_or(0),
        "usedTokens": get_i64("usedTokens")?.unwrap_or(0),
        "resetInterval": get_str("resetInterval")?.unwrap_or_else(|| "never".to_string()),
        "lastResetAt": get_str("lastResetAt")?,
        "allowedModels": get_str("allowedModels")?.unwrap_or_else(|| "*".to_string()),
        "allowedEndpoints": allowed_endpoints_value(get_str("allowedEndpoints")?),
        "rpmLimit": get_i64("rpmLimit")?.unwrap_or(0),
        "tpmLimit": get_i64("tpmLimit")?.unwrap_or(0),
        "ipWhitelist": get_str("ipWhitelist")?.unwrap_or_default(),
        "expiresAt": get_str("expiresAt")?,
        "systemPrompt": get_str("systemPrompt")?.unwrap_or_default(),
        "permissions": get_str("permissions")?.unwrap_or_default(),
        "createdBy": get_str("createdBy")?.unwrap_or_default(),
        "limitKind": get_str("limitKind")?.unwrap_or_else(|| "tokens".to_string()),
        "requestLimit": get_i64("requestLimit")?.unwrap_or(0),
        "usedRequests": get_i64("usedRequests")?.unwrap_or(0),
        "dailyCostLimit": get_f64("dailyCostLimit")?.unwrap_or(0.0),
        "costSpent": get_f64("costSpent")?.unwrap_or(0.0),
        "costDay": get_str("costDay")?.unwrap_or_default(),
        "accessRestricted": get_i64("accessRestricted")?.unwrap_or(0) != 0,
        "accessAllow": get_str("accessAllow")?.unwrap_or_else(|| "[]".to_string()),
    }))
}

pub async fn list() -> laravel::Result<Vec<Value>> {
    let rows = db::query!(
        "SELECT id, key, name, machineId, isActive, createdAt, tokenLimit, usedTokens, resetInterval, lastResetAt, allowedModels, allowedEndpoints, rpmLimit, tpmLimit, ipWhitelist, expiresAt, systemPrompt, permissions, createdBy, limitKind, requestLimit, usedRequests, dailyCostLimit, costSpent, costDay, accessRestricted, accessAllow FROM apiKeys ORDER BY createdAt DESC"
    )
    .select()
    .await?;
    rows.iter().map(row_to_json).collect()
}

pub async fn get(id: &str) -> laravel::Result<Option<Value>> {
    let row = db::query!(
        "SELECT id, key, name, machineId, isActive, createdAt, tokenLimit, usedTokens, resetInterval, lastResetAt, allowedModels, allowedEndpoints, rpmLimit, tpmLimit, ipWhitelist, expiresAt, systemPrompt, permissions, createdBy, limitKind, requestLimit, usedRequests, dailyCostLimit, costSpent, costDay, accessRestricted, accessAllow FROM apiKeys WHERE id = {id}"
    )
    .select_one()
    .await?;
    row.as_ref().map(row_to_json).transpose()
}

pub async fn find_by_key(key: &str) -> laravel::Result<Option<Value>> {
    let row = db::query!(
        "SELECT id, key, name, machineId, isActive, createdAt, tokenLimit, usedTokens, resetInterval, lastResetAt, allowedModels, allowedEndpoints, rpmLimit, tpmLimit, ipWhitelist, expiresAt, systemPrompt, permissions, createdBy, limitKind, requestLimit, usedRequests, dailyCostLimit, costSpent, costDay, accessRestricted, accessAllow FROM apiKeys WHERE key = {key}"
    )
    .select_one()
    .await?;
    row.as_ref().map(row_to_json).transpose()
}

fn extract_access_columns(input: &Value) -> (i64, String) {
    if let Some(access) = input.get("access").and_then(Value::as_object) {
        let restricted = access.get("restricted").and_then(Value::as_bool) == Some(true);
        let allow = if restricted {
            match access.get("allow") {
                Some(Value::Array(items)) => json!(
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                )
                .to_string(),
                Some(Value::String(s)) => s.clone(),
                _ => "[]".to_string(),
            }
        } else {
            "[]".to_string()
        };
        return (if restricted { 1 } else { 0 }, allow);
    }
    let access_restricted = if input.get("accessRestricted").and_then(Value::as_bool) == Some(true)
        || input.get("accessRestricted").and_then(Value::as_i64) == Some(1)
    {
        1
    } else {
        0
    };
    let access_allow = match input.get("accessAllow") {
        Some(Value::Array(items)) => json!(
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        )
        .to_string(),
        Some(Value::String(s)) => s.clone(),
        _ => "[]".to_string(),
    };
    (access_restricted, access_allow)
}

pub async fn create(input: &Value) -> laravel::Result<Value> {
    let id = input
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(new_id);
    let key = input
        .get("key")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("sk-{}", new_id().replace('-', "")));
    let name = input.get("name").and_then(Value::as_str).unwrap_or("");
    let machine_id = input.get("machineId").and_then(Value::as_str);
    let is_active = if input.get("isActive").and_then(Value::as_bool) == Some(false) {
        0
    } else {
        1
    };
    let created_at = now_iso();
    let token_limit = input.get("tokenLimit").and_then(Value::as_i64).unwrap_or(0);
    let reset_interval = input.get("resetInterval").and_then(Value::as_str).unwrap_or("never");
    let allowed_models = input.get("allowedModels").and_then(Value::as_str).unwrap_or("*");
    let allowed_endpoints = allowed_endpoints_storage(input.get("allowedEndpoints"));
    let rpm_limit = input.get("rpmLimit").and_then(Value::as_i64).unwrap_or(0);
    let tpm_limit = input.get("tpmLimit").and_then(Value::as_i64).unwrap_or(0);
    let ip_whitelist = input.get("ipWhitelist").and_then(Value::as_str).unwrap_or("");
    let expires_at = input.get("expiresAt").and_then(Value::as_str);
    let system_prompt = input.get("systemPrompt").and_then(Value::as_str).unwrap_or("");
    let permissions = input.get("permissions").and_then(Value::as_str).unwrap_or("");
    let created_by = input.get("createdBy").and_then(Value::as_str).unwrap_or("");
    let limit_kind = input.get("limitKind").and_then(Value::as_str).unwrap_or("tokens");
    let request_limit = input.get("requestLimit").and_then(Value::as_i64).unwrap_or(0);
    let daily_cost_limit = input.get("dailyCostLimit").and_then(Value::as_f64).unwrap_or(0.0);
    let (access_restricted, access_allow) = extract_access_columns(input);

    db::query!(
        "INSERT INTO apiKeys (id, key, name, machineId, isActive, createdAt, tokenLimit, usedTokens, resetInterval, allowedModels, allowedEndpoints, rpmLimit, tpmLimit, ipWhitelist, expiresAt, systemPrompt, permissions, createdBy, limitKind, requestLimit, usedRequests, dailyCostLimit, costSpent, costDay, accessRestricted, accessAllow) VALUES ({id}, {key}, {name}, {machine_id}, {is_active}, {created_at}, {token_limit}, 0, {reset_interval}, {allowed_models}, {allowed_endpoints}, {rpm_limit}, {tpm_limit}, {ip_whitelist}, {expires_at}, {system_prompt}, {permissions}, {created_by}, {limit_kind}, {request_limit}, 0, {daily_cost_limit}, 0.0, '', {access_restricted}, {access_allow})"
    )
    .insert()
    .await?;

    Ok(get(&id).await?.unwrap_or(Value::Null))
}

pub async fn update(id: &str, patch: &Value) -> laravel::Result<Option<Value>> {
    let Some(existing) = get(id).await? else {
        return Ok(None);
    };
    let mut merged = existing.clone();
    if let (Some(target), Some(source)) = (merged.as_object_mut(), patch.as_object()) {
        for (key, value) in source {
            target.insert(key.clone(), value.clone());
        }
    }
    let name = merged.get("name").and_then(Value::as_str).unwrap_or("");
    let is_active = if merged.get("isActive").and_then(Value::as_bool) == Some(false) {
        0
    } else {
        1
    };
    let token_limit = merged.get("tokenLimit").and_then(Value::as_i64).unwrap_or(0);
    let reset_interval = merged.get("resetInterval").and_then(Value::as_str).unwrap_or("never");
    let allowed_models = merged.get("allowedModels").and_then(Value::as_str).unwrap_or("*");
    let allowed_endpoints = allowed_endpoints_storage(merged.get("allowedEndpoints"));
    let rpm_limit = merged.get("rpmLimit").and_then(Value::as_i64).unwrap_or(0);
    let tpm_limit = merged.get("tpmLimit").and_then(Value::as_i64).unwrap_or(0);
    let ip_whitelist = merged.get("ipWhitelist").and_then(Value::as_str).unwrap_or("");
    let expires_at = merged.get("expiresAt").and_then(Value::as_str);
    let system_prompt = merged.get("systemPrompt").and_then(Value::as_str).unwrap_or("");
    let permissions = merged.get("permissions").and_then(Value::as_str).unwrap_or("");
    let limit_kind = merged.get("limitKind").and_then(Value::as_str).unwrap_or("tokens");
    let request_limit = merged.get("requestLimit").and_then(Value::as_i64).unwrap_or(0);
    let daily_cost_limit = merged.get("dailyCostLimit").and_then(Value::as_f64).unwrap_or(0.0);
    let (access_restricted, access_allow) = if patch.get("access").is_some()
        || patch.get("accessRestricted").is_some()
        || patch.get("accessAllow").is_some()
    {
        extract_access_columns(patch)
    } else {
        extract_access_columns(&merged)
    };

    db::query!(
        "UPDATE apiKeys SET name = {name}, isActive = {is_active}, tokenLimit = {token_limit}, resetInterval = {reset_interval}, allowedModels = {allowed_models}, allowedEndpoints = {allowed_endpoints}, rpmLimit = {rpm_limit}, tpmLimit = {tpm_limit}, ipWhitelist = {ip_whitelist}, expiresAt = {expires_at}, systemPrompt = {system_prompt}, permissions = {permissions}, limitKind = {limit_kind}, requestLimit = {request_limit}, dailyCostLimit = {daily_cost_limit}, accessRestricted = {access_restricted}, accessAllow = {access_allow} WHERE id = {id}"
    )
    .update()
    .await?;

    get(id).await
}

pub async fn delete(id: &str) -> laravel::Result<bool> {
    let affected = db::query!("DELETE FROM apiKeys WHERE id = {id}").delete().await?;
    Ok(affected > 0)
}

pub async fn add_usage(id: &str, tokens: i64, requests: i64) -> laravel::Result<()> {
    db::query!(
        "UPDATE apiKeys SET usedTokens = usedTokens + {tokens}, usedRequests = usedRequests + {requests} WHERE id = {id}"
    )
    .update()
    .await?;
    Ok(())
}

/// Add spend for today, resetting the daily bucket when the date changes.
pub async fn add_cost(id: &str, cost: f64) -> laravel::Result<()> {
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    db::query!(
        "UPDATE apiKeys SET costSpent = CASE WHEN costDay = {today} THEN costSpent + {cost} ELSE {cost} END, costDay = {today} WHERE id = {id}"
    )
    .update()
    .await?;
    Ok(())
}

/// Reset usage counters and daily spend for an API key.
pub async fn reset_usage(id: &str) -> laravel::Result<()> {
    let now = now_iso();
    db::query!("UPDATE apiKeys SET usedTokens = 0, usedRequests = 0, costSpent = 0.0, costDay = '', lastResetAt = {now} WHERE id = {id}")
        .update()
        .await?;
    Ok(())
}

/// Automatically reset `usedTokens` and `usedRequests` when `resetInterval` has elapsed.
pub async fn maybe_reset_window(record: &mut Value) -> laravel::Result<bool> {
    use chrono::{DateTime, Datelike, Duration, Utc};

    let interval = record
        .get("resetInterval")
        .and_then(Value::as_str)
        .unwrap_or("never")
        .trim()
        .to_ascii_lowercase();
    if matches!(interval.as_str(), "" | "never") {
        return Ok(false);
    }
    let Some(id) = record
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        return Ok(false);
    };
    let anchor_raw = record
        .get("lastResetAt")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| record.get("createdAt").and_then(Value::as_str));
    let Some(anchor) = anchor_raw
        .and_then(|raw| DateTime::parse_from_rfc3339(raw.trim()).ok())
        .map(|dt| dt.with_timezone(&Utc))
    else {
        return Ok(false);
    };
    let now = Utc::now();
    let due = match interval.as_str() {
        "hourly" => now - anchor >= Duration::hours(1),
        "daily" => now.date_naive() > anchor.date_naive(),
        "weekly" => now - anchor >= Duration::days(7),
        "monthly" => (now.year(), now.month()) != (anchor.year(), anchor.month()),
        _ => false,
    };
    if !due {
        return Ok(false);
    }
    let now_str = now_iso();
    db::query!("UPDATE apiKeys SET usedTokens = 0, usedRequests = 0, lastResetAt = {now_str} WHERE id = {id}")
        .update()
        .await?;
    if let Some(map) = record.as_object_mut() {
        map.insert("usedTokens".into(), json!(0));
        map.insert("usedRequests".into(), json!(0));
        map.insert("lastResetAt".into(), json!(now_str));
    }
    Ok(true)
}
