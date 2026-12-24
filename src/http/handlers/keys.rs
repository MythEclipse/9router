use laravel::http::Request;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::storage::api_keys;

pub async fn index() -> laravel::Result<Json<Value>> {
    Ok(Json(json!({ "keys": api_keys::list().await? })))
}

pub async fn store(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let created = api_keys::create(&body).await?;
    Ok(Response::new(Json(created)).with_status(201))
}

pub async fn show(Params(id): Params<String>) -> laravel::Result<Response> {
    match api_keys::get(&id).await? {
        Some(key) => Ok(Response::new(Json(key))),
        None => Ok(Response::new(Json(json!({ "error": "API key not found" }))).with_status(404)),
    }
}

pub async fn update(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    match api_keys::update(&id, &body).await? {
        Some(key) => Ok(Response::new(Json(key))),
        None => Ok(Response::new(Json(json!({ "error": "API key not found" }))).with_status(404)),
    }
}

pub async fn destroy(Params(id): Params<String>) -> laravel::Result<Response> {
    if api_keys::delete(&id).await? {
        Ok(Response::new(Json(json!({ "ok": true }))))
    } else {
        Ok(Response::new(Json(json!({ "error": "API key not found" }))).with_status(404))
    }
}

pub async fn bulk(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    if let (Some(ids), Some(patch)) = (
        body.get("ids").and_then(Value::as_array),
        body.get("patch").and_then(Value::as_object),
    ) {
        let patch = Value::Object(patch.clone());
        let mut updated = 0;
        let mut missing = Vec::new();
        for id in ids.iter().filter_map(Value::as_str) {
            if api_keys::update(id, &patch).await?.is_some() {
                updated += 1;
            } else {
                missing.push(id);
            }
        }
        return Ok(Response::new(Json(json!({ "updated": updated, "missing": missing }))));
    }
    if let Some(ids) = body.get("deleteIds").and_then(Value::as_array) {
        for id in ids.iter().filter_map(Value::as_str) {
            api_keys::delete(id).await?;
        }
        return Ok(Response::new(Json(json!({ "ok": true }))));
    }
    let mut created = Vec::new();
    if let Some(keys) = body.get("keys").and_then(Value::as_array) {
        for input in keys {
            created.push(api_keys::create(input).await?);
        }
    }
    Ok(Response::new(Json(json!({ "keys": created }))).with_status(201))
}

fn key_usable(key: &Value) -> (bool, Vec<&'static str>) {
    let mut issues = Vec::new();
    if !key.get("isActive").and_then(Value::as_bool).unwrap_or(true) {
        issues.push("inactive");
    }
    if let Some(raw) = key.get("expiresAt").and_then(Value::as_str)
        && !raw.trim().is_empty()
        && chrono::DateTime::parse_from_rfc3339(raw.trim())
            .map(|dt| dt.with_timezone(&chrono::Utc) <= chrono::Utc::now())
            .unwrap_or(false)
    {
        issues.push("expired");
    }
    let token_limit = key.get("tokenLimit").and_then(Value::as_i64).unwrap_or(0);
    let used_tokens = key.get("usedTokens").and_then(Value::as_i64).unwrap_or(0);
    if token_limit > 0 && used_tokens >= token_limit {
        issues.push("token_limit_exceeded");
    }
    let request_limit = key.get("requestLimit").and_then(Value::as_i64).unwrap_or(0);
    let used_requests = key.get("usedRequests").and_then(Value::as_i64).unwrap_or(0);
    if request_limit > 0 && used_requests >= request_limit {
        issues.push("request_limit_exceeded");
    }
    (issues.is_empty(), issues)
}

/// `POST /api/keys/{id}/test` and `/validate` — check a key's usability.
pub async fn test_key(Params(id): Params<String>) -> laravel::Result<Response> {
    match api_keys::get(&id).await? {
        Some(key) => {
            let (ok, issues) = key_usable(&key);
            Ok(Response::new(Json(json!({
                "ok": ok,
                "issues": issues,
                "active": key.get("isActive"),
                "allowedModels": key.get("allowedModels"),
                "expiresAt": key.get("expiresAt"),
            }))))
        }
        None => Ok(Response::new(Json(json!({ "ok": false, "error": "API key not found" }))).with_status(404)),
    }
}

/// `POST /api/keys/{id}/reset-usage` — clear usage counters for a key.
pub async fn reset_usage(Params(id): Params<String>) -> laravel::Result<Response> {
    if api_keys::get(&id).await?.is_none() {
        return Ok(Response::new(Json(json!({ "error": "API key not found" }))).with_status(404));
    }
    api_keys::reset_usage(&id).await?;
    Ok(Response::new(Json(json!({ "ok": true, "id": id }))))
}
