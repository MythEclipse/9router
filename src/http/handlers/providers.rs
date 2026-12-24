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
    let connections: Vec<Value> = providers::list().await?.into_iter().map(strip_secrets).collect();
    Ok(Json(json!({ "connections": connections })))
}

pub async fn store(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    if let Some(id) = body.get("id").and_then(Value::as_str)
        && let Some(updated) = providers::update(id, &body).await?
    {
        return Ok(Response::new(Json(json!({ "connection": strip_secrets(updated) }))));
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

use crate::services::gateway::providers as registry;

/// `GET /api/providers/client` — public provider registry metadata.
pub async fn client() -> Json<Value> {
    let items: Vec<Value> = registry::all()
        .iter()
        .map(|entry| {
            json!({
                "id": registry::id_of(entry),
                "alias": registry::alias_of(entry),
                "name": entry.get("name").and_then(Value::as_str).unwrap_or(registry::id_of(entry)),
                "format": registry::format(entry),
                "baseUrl": registry::base_url(entry),
                "models": registry::models(entry).len(),
            })
        })
        .collect();
    Json(json!({ "providers": items }))
}

/// `GET /api/providers/suggested-models` — flat list of known model ids.
pub async fn suggested_models() -> Json<Value> {
    let models: Vec<Value> = registry::model_ids(None)
        .into_iter()
        .map(|(provider, model)| json!({ "id": format!("{provider}/{model}"), "provider": provider, "model": model }))
        .collect();
    Json(json!({ "models": models }))
}

/// `POST /api/providers/validate` — validate a provider payload against the registry.
pub async fn validate(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let provider = body
        .get("provider")
        .or_else(|| body.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if provider.is_empty() {
        return Ok(Json(json!({ "ok": false, "errors": ["Missing provider"] })));
    }
    let known = registry::find(provider).is_some();
    let has_credentials = body.get("apiKey").and_then(Value::as_str).is_some()
        || body.get("accessToken").and_then(Value::as_str).is_some()
        || body.get("baseUrl").and_then(Value::as_str).is_some();
    let mut errors = Vec::new();
    if !known {
        errors.push("Unknown provider");
    }
    if !has_credentials {
        errors.push("Missing credentials or baseUrl");
    }
    Ok(Json(json!({
        "ok": errors.is_empty(),
        "provider": provider,
        "known": known,
        "errors": errors,
    })))
}

/// `POST /api/providers/test` — test a provider configuration or existing connection.
pub async fn test(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let provider = body.get("provider").and_then(Value::as_str).unwrap_or("");
    let known = registry::find(provider).is_some();
    let connections = if provider.is_empty() {
        providers::list().await?
    } else {
        providers::list_by_provider(provider).await?
    };
    let configured = !connections.is_empty();
    Ok(Json(json!({
        "ok": known || configured,
        "provider": provider,
        "known": known,
        "configured": configured,
        "connections": connections.len(),
    })))
}

/// `GET /api/providers/{id}/models` — models available for a connection.
pub async fn models(Params(id): Params<String>) -> laravel::Result<Response> {
    let Some(connection) = providers::get(&id).await? else {
        return Ok(Response::new(Json(json!({ "error": "Provider connection not found" }))).with_status(404));
    };
    let provider = connection.get("provider").and_then(Value::as_str).unwrap_or("");
    let models = registry::find(provider)
        .map(|entry| registry::models(entry).to_vec())
        .unwrap_or_default();
    Ok(Response::new(Json(json!({ "models": models }))))
}

/// `POST /api/providers/{id}/test` — verify a stored connection is active.
pub async fn test_connection(Params(id): Params<String>) -> laravel::Result<Response> {
    let Some(connection) = providers::get(&id).await? else {
        return Ok(
            Response::new(Json(json!({ "ok": false, "error": "Provider connection not found" }))).with_status(404),
        );
    };
    let active = connection.get("isActive").and_then(Value::as_bool).unwrap_or(true);
    let has_auth = connection
        .get("apiKey")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty())
        || connection
            .get("accessToken")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty());
    Ok(Response::new(Json(json!({
        "ok": active && has_auth,
        "active": active,
        "hasAuth": has_auth,
        "provider": connection.get("provider"),
    }))))
}

/// `GET /api/providers/{id}/overrides` — stored model overrides for a connection.
pub async fn overrides_show(Params(id): Params<String>) -> laravel::Result<Response> {
    let Some(connection) = providers::get(&id).await? else {
        return Ok(Response::new(Json(json!({ "error": "Provider connection not found" }))).with_status(404));
    };
    Ok(Response::new(Json(json!({
        "overrides": connection.get("modelOverrides").cloned().unwrap_or_else(|| json!({})),
    }))))
}

/// `PUT /api/providers/{id}/overrides` — set model overrides for a connection.
pub async fn overrides_update(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let overrides = body.get("overrides").cloned().unwrap_or(body);
    match providers::update(&id, &json!({ "modelOverrides": overrides })).await? {
        Some(updated) => Ok(Response::new(Json(json!({
            "overrides": updated.get("modelOverrides").cloned().unwrap_or_else(|| json!({})),
        })))),
        None => Ok(Response::new(Json(json!({ "error": "Provider connection not found" }))).with_status(404)),
    }
}
