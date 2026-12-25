use laravel::http::Request;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::gateway::providers;
use crate::services::storage::observability;
use crate::services::storage::{api_keys, combos, provider_nodes, providers as provider_store, proxy_pools, settings};

pub async fn usage_daily() -> laravel::Result<Json<Value>> {
    Ok(Json(json!({ "daily": observability::usage_daily().await? })))
}

pub async fn request_details() -> laravel::Result<Json<Value>> {
    Ok(Json(
        json!({ "details": observability::list_request_details(200).await? }),
    ))
}

pub async fn store_request_detail(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let created = observability::insert_request_detail(&body).await?;
    Ok(Response::new(Json(created)).with_status(201))
}

pub async fn clear_request_details() -> laravel::Result<Json<Value>> {
    observability::clear_request_details().await?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn security_events() -> laravel::Result<Json<Value>> {
    Ok(Json(
        json!({ "events": observability::list_security_events(200).await? }),
    ))
}

pub async fn store_security_event(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    observability::insert_security_event(&body).await?;
    Ok(Response::new(Json(json!({ "ok": true }))).with_status(201))
}

pub async fn access_events() -> laravel::Result<Json<Value>> {
    Ok(Json(json!({ "events": observability::list_access_events(200).await? })))
}

pub async fn error_logs() -> laravel::Result<Json<Value>> {
    Ok(Json(json!({ "logs": observability::list_error_logs(200).await? })))
}

pub async fn error_log_show(Params(id): Params<String>) -> laravel::Result<Response> {
    let Ok(id) = id.parse::<i64>() else {
        return Ok(Response::new(Json(json!({ "error": "Error log not found" }))).with_status(404));
    };
    match observability::get_error_log(id).await? {
        Some(log) => Ok(Response::new(Json(log))),
        None => Ok(Response::new(Json(json!({ "error": "Error log not found" }))).with_status(404)),
    }
}

pub async fn clear_error_logs() -> laravel::Result<Json<Value>> {
    let deleted = observability::clear_error_logs().await?;
    Ok(Json(json!({ "success": true, "deletedCount": deleted })))
}

pub async fn store_error_log(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    observability::insert_error_log(&body).await?;
    Ok(Response::new(Json(json!({ "ok": true }))).with_status(201))
}

pub async fn tags() -> laravel::Result<Json<Value>> {
    let mut tags = std::collections::BTreeSet::new();
    for entry in providers::all() {
        if let Some(list) = entry.get("tags").and_then(Value::as_array) {
            for tag in list.iter().filter_map(Value::as_str) {
                tags.insert(tag.to_string());
            }
        }
    }
    Ok(Json(json!({ "tags": tags.into_iter().collect::<Vec<_>>() })))
}

pub async fn export_backup() -> laravel::Result<Json<Value>> {
    Ok(Json(export_backup_value().await?))
}

pub async fn export_backup_value() -> laravel::Result<Value> {
    Ok(json!({
        "version": 1,
        "exportedAt": crate::services::storage::now_iso(),
        "settings": settings::read().await?,
        "apiKeys": api_keys::list().await?,
        "providerConnections": provider_store::list().await?,
        "combos": combos::list().await?,
        "providerNodes": provider_nodes::list().await?,
        "proxyPools": proxy_pools::list().await?,
    }))
}

const MAX_IMPORT_ITEMS: usize = 1_000;
const PROTECTED_SETTINGS: &[&str] = &["password", "jwtSecret", "requireLogin"];

pub async fn import_backup(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    if let Some(settings_value) = body.get("settings") {
        let Some(incoming) = settings_value.as_object() else {
            return Ok(Response::new(Json(json!({ "error": "settings must be a JSON object" }))).with_status(400));
        };
        let mut current = settings::read().await?;
        let mut next = incoming.clone();
        for key in PROTECTED_SETTINGS {
            next.remove(*key);
            if let Some(existing) = current.get(*key).cloned() {
                next.insert((*key).to_string(), existing);
            }
        }
        if let Some(map) = current.as_object_mut() {
            map.clear();
            for (k, v) in next {
                map.insert(k, v);
            }
        } else {
            current = Value::Object(next);
        }
        settings::write(&current).await?;
    }
    for field in [
        "apiKeys",
        "providerConnections",
        "combos",
        "providerNodes",
        "proxyPools",
    ] {
        if let Some(list) = body.get(field).and_then(Value::as_array)
            && list.len() > MAX_IMPORT_ITEMS
        {
            return Ok(Response::new(Json(json!({
                "error": format!("{field} exceeds max import size ({MAX_IMPORT_ITEMS})")
            })))
            .with_status(400));
        }
    }
    let mut imported =
        json!({ "apiKeys": 0, "providerConnections": 0, "combos": 0, "providerNodes": 0, "proxyPools": 0 });
    if let Some(list) = body.get("apiKeys").and_then(Value::as_array) {
        for item in list {
            let _ = api_keys::create(item).await?;
            imported["apiKeys"] = json!(imported["apiKeys"].as_i64().unwrap_or(0) + 1);
        }
    }
    if let Some(list) = body.get("providerConnections").and_then(Value::as_array) {
        for item in list {
            let _ = provider_store::create(item).await?;
            imported["providerConnections"] = json!(imported["providerConnections"].as_i64().unwrap_or(0) + 1);
        }
    }
    if let Some(list) = body.get("combos").and_then(Value::as_array) {
        for item in list {
            let _ = combos::create(item).await?;
            imported["combos"] = json!(imported["combos"].as_i64().unwrap_or(0) + 1);
        }
    }
    if let Some(list) = body.get("providerNodes").and_then(Value::as_array) {
        for item in list {
            let _ = provider_nodes::create(item).await?;
            imported["providerNodes"] = json!(imported["providerNodes"].as_i64().unwrap_or(0) + 1);
        }
    }
    if let Some(list) = body.get("proxyPools").and_then(Value::as_array) {
        for item in list {
            let _ = proxy_pools::create(item).await?;
            imported["proxyPools"] = json!(imported["proxyPools"].as_i64().unwrap_or(0) + 1);
        }
    }
    Ok(Response::new(Json(json!({ "ok": true, "imported": imported }))))
}
