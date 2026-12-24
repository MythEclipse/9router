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
