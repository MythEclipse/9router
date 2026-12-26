use laravel::http::Request;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::storage::provider_nodes as store;

pub async fn index() -> laravel::Result<Json<Value>> {
    Ok(Json(json!({ "nodes": store::list().await? })))
}

async fn validate_node_base_url(body: &Value) -> Result<(), String> {
    let Some(base_url) = body.get("baseUrl").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    if std::env::var("APP_ENV").as_deref() == Ok("testing")
        && (base_url.starts_with("http://127.0.0.1:") || base_url.starts_with("http://localhost:"))
    {
        return Ok(());
    }
    crate::services::gateway::proxy::validate_public_url(base_url)
        .await
        .map(|_| ())
}

pub async fn store(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    if let Err(error) = validate_node_base_url(&body).await {
        return Ok(Response::new(Json(json!({ "error": error }))).with_status(400));
    }
    if let Some(id) = body.get("id").and_then(Value::as_str)
        && let Some(updated) = store::update(id, &body).await?
    {
        return Ok(Response::new(Json(json!({ "node": updated }))));
    }
    let created = store::create(&body).await?;
    Ok(Response::new(Json(json!({ "node": created }))).with_status(201))
}

pub async fn show(Params(id): Params<String>) -> laravel::Result<Response> {
    match store::get(&id).await? {
        Some(node) => Ok(Response::new(Json(node))),
        None => Ok(Response::new(Json(json!({ "error": "Provider node not found" }))).with_status(404)),
    }
}

pub async fn update(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    if let Err(error) = validate_node_base_url(&body).await {
        return Ok(Response::new(Json(json!({ "error": error }))).with_status(400));
    }
    match store::update(&id, &body).await? {
        Some(node) => Ok(Response::new(Json(node))),
        None => Ok(Response::new(Json(json!({ "error": "Provider node not found" }))).with_status(404)),
    }
}

pub async fn update_from_body(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    if let Err(error) = validate_node_base_url(&body).await {
        return Ok(Response::new(Json(json!({ "error": error }))).with_status(400));
    }
    let Some(id) = body.get("id").and_then(Value::as_str) else {
        return Ok(Response::new(Json(json!({ "error": "Provider node id is required" }))).with_status(400));
    };
    match store::update(id, &body).await? {
        Some(node) => Ok(Response::new(Json(json!({ "node": node })))),
        None => Ok(Response::new(Json(json!({ "error": "Provider node not found" }))).with_status(404)),
    }
}

pub async fn destroy(Params(id): Params<String>) -> laravel::Result<Response> {
    if store::delete(&id).await? {
        Ok(Response::new(Json(json!({ "ok": true }))))
    } else {
        Ok(Response::new(Json(json!({ "error": "Provider node not found" }))).with_status(404))
    }
}

/// `POST /api/provider-nodes/validate` — validate a custom provider node payload.
pub async fn validate(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let base_url = body.get("baseUrl").and_then(Value::as_str).unwrap_or("").trim();
    let node_type = body.get("type").and_then(Value::as_str).unwrap_or("");
    let api_key = body.get("apiKey").and_then(Value::as_str).unwrap_or("");
    let model_id = body.get("modelId").and_then(Value::as_str).unwrap_or("").trim();

    if base_url.is_empty() {
        return Ok(Json(
            json!({ "ok": false, "valid": false, "errors": ["Missing baseUrl"], "error": "Missing baseUrl" }),
        ));
    }
    if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
        let msg = "baseUrl must start with http:// or https://";
        return Ok(Json(
            json!({ "ok": false, "valid": false, "errors": [msg], "error": msg }),
        ));
    }
    let allow_loopback = std::env::var("APP_ENV").as_deref() == Ok("testing")
        && (base_url.starts_with("http://127.0.0.1:") || base_url.starts_with("http://localhost:"));
    if !allow_loopback && let Err(message) = crate::services::gateway::proxy::validate_public_url(base_url).await {
        return Ok(Json(
            json!({ "ok": false, "valid": false, "errors": [message], "error": message }),
        ));
    }

    if node_type == "custom-embedding" || (!api_key.is_empty() && !model_id.is_empty()) {
        let trimmed = base_url.trim_end_matches('/');
        let embed_url = if trimmed.ends_with("/embeddings") {
            trimmed.to_string()
        } else {
            format!("{trimmed}/embeddings")
        };
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .unwrap_or_default();
        let mut req = client
            .post(&embed_url)
            .json(&json!({ "model": model_id, "input": "test" }));
        if !api_key.is_empty() {
            req = req.bearer_auth(api_key);
        }
        return match req.send().await {
            Ok(resp) if resp.status().is_success() => {
                let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                let dimensions = data
                    .pointer("/data/0/embedding")
                    .and_then(Value::as_array)
                    .map(Vec::len);
                Ok(Json(json!({
                    "ok": true,
                    "valid": true,
                    "dimensions": dimensions,
                    "errors": [],
                })))
            }
            Ok(resp) => {
                let status = resp.status();
                let msg = format!("Upstream returned HTTP {status}");
                Ok(Json(
                    json!({ "ok": false, "valid": false, "error": msg, "errors": [msg] }),
                ))
            }
            Err(err) => {
                let msg = format!("Connection failed: {err}");
                Ok(Json(
                    json!({ "ok": false, "valid": false, "error": msg, "errors": [msg] }),
                ))
            }
        };
    }

    let mut errors = Vec::new();
    let name = body.get("name").and_then(Value::as_str).unwrap_or("");
    if name.is_empty() {
        errors.push("Missing name".to_string());
    }
    Ok(Json(
        json!({ "ok": errors.is_empty(), "valid": errors.is_empty(), "errors": errors }),
    ))
}
