use laravel::http::Request;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::storage::provider_nodes as store;

pub async fn index() -> laravel::Result<Json<Value>> {
    Ok(Json(json!({ "nodes": store::list().await? })))
}

pub async fn store(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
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
    match store::update(&id, &body).await? {
        Some(node) => Ok(Response::new(Json(node))),
        None => Ok(Response::new(Json(json!({ "error": "Provider node not found" }))).with_status(404)),
    }
}

pub async fn update_from_body(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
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
    let base_url = body.get("baseUrl").and_then(Value::as_str).unwrap_or("");
    let mut errors = Vec::new();
    if base_url.is_empty() {
        errors.push("Missing baseUrl");
    } else if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
        errors.push("baseUrl must start with http:// or https://");
    }
    let name = body.get("name").and_then(Value::as_str).unwrap_or("");
    if name.is_empty() {
        errors.push("Missing name");
    }
    Ok(Json(json!({ "ok": errors.is_empty(), "errors": errors })))
}
