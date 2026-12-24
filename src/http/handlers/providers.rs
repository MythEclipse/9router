use laravel::http::Request;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::storage::providers;

fn strip_secrets(mut connection: Value) -> Value {
    if let Some(map) = connection.as_object_mut() {
        for key in ["apiKey", "accessToken", "refreshToken", "idToken", "password"] {
            map.remove(key);
        }
    }
    connection
}

pub async fn index() -> laravel::Result<Json<Value>> {
    let connections: Vec<Value> = providers::list()
        .await?
        .into_iter()
        .map(strip_secrets)
        .collect();
    Ok(Json(json!({ "connections": connections })))
}

pub async fn store(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    if let Some(id) = body.get("id").and_then(Value::as_str) {
        if let Some(updated) = providers::update(id, &body).await? {
            return Ok(Response::new(Json(json!({ "connection": strip_secrets(updated) }))));
        }
    }
    let created = providers::create(&body).await?;
    Ok(Response::new(Json(json!({ "connection": strip_secrets(created) }))).with_status(201))
}

pub async fn show(Params(id): Params<String>) -> laravel::Result<Response> {
    match providers::get(&id).await? {
        Some(connection) => Ok(Response::new(Json(strip_secrets(connection)))),
        None => Ok(Response::new(Json(json!({ "error": "Provider connection not found" }))).with_status(404)),
    }
}

pub async fn update(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    match providers::update(&id, &body).await? {
        Some(connection) => Ok(Response::new(Json(strip_secrets(connection)))),
        None => Ok(Response::new(Json(json!({ "error": "Provider connection not found" }))).with_status(404)),
    }
}

pub async fn destroy(Params(id): Params<String>) -> laravel::Result<Response> {
    if providers::delete(&id).await? {
        Ok(Response::new(Json(json!({ "ok": true }))))
    } else {
        Ok(Response::new(Json(json!({ "error": "Provider connection not found" }))).with_status(404))
    }
}
