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
    let mut exported_settings = settings::read().await?;
    if let Some(map) = exported_settings.as_object_mut() {
        for key in ["password", "jwtSecret"] {
            map.remove(key);
        }
    }
    Ok(json!({
        "version": 1,
        "exportedAt": crate::services::storage::now_iso(),
        "settings": exported_settings,
        "apiKeys": api_keys::list().await?,
        "providerConnections": provider_store::list().await?,
        "combos": combos::list().await?,
        "providerNodes": provider_nodes::list().await?,
        "proxyPools": proxy_pools::list().await?,
    }))
}

const MAX_IMPORT_ITEMS: usize = 1_000;
const PROTECTED_SETTINGS: &[&str] = &["password", "jwtSecret", "requireLogin"];

fn validate_proxy_url_field(item: &Value) -> Result<(), String> {
    for key in ["proxyUrl", "url", "relayUrl"] {
        if let Some(raw) = item
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let parsed = url::Url::parse(raw).map_err(|err| format!("Invalid {key}: {err}"))?;
            if !matches!(parsed.scheme(), "http" | "https" | "socks4" | "socks5" | "socks5h") {
                return Err(format!("Unsupported scheme in {key}: {}", parsed.scheme()));
            }
        }
    }
    Ok(())
}

pub async fn import_backup(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));

    if let Some(settings_value) = body.get("settings")
        && !settings_value.is_object()
    {
        return Ok(Response::new(Json(json!({ "error": "settings must be a JSON object" }))).with_status(400));
    }

    for field in [
        "apiKeys",
        "providerConnections",
        "combos",
        "providerNodes",
        "proxyPools",
    ] {
        let Some(value) = body.get(field) else {
            continue;
        };
        let Some(list) = value.as_array() else {
            return Ok(Response::new(Json(json!({
                "error": format!("{field} must be a JSON array")
            })))
            .with_status(400));
        };
        if list.len() > MAX_IMPORT_ITEMS {
            return Ok(Response::new(Json(json!({
                "error": format!("{field} exceeds max import size ({MAX_IMPORT_ITEMS})")
            })))
            .with_status(400));
        }
        for (idx, item) in list.iter().enumerate() {
            if !item.is_object() {
                return Ok(Response::new(Json(json!({
                    "error": format!("{field}[{idx}] must be a JSON object")
                })))
                .with_status(400));
            }
            if field == "providerConnections" {
                for candidate in [
                    item.get("baseUrl").and_then(Value::as_str),
                    item.get("providerSpecificData")
                        .and_then(|d| d.get("baseUrl"))
                        .and_then(Value::as_str),
                ]
                .into_iter()
                .flatten()
                .filter(|s| !s.trim().is_empty())
                {
                    if let Err(err) = crate::services::gateway::proxy::validate_provider_endpoint_url(candidate).await {
                        return Ok(Response::new(Json(json!({
                            "error": format!("{field}[{idx}] invalid baseUrl: {err}")
                        })))
                        .with_status(400));
                    }
                }
            } else if field == "providerNodes"
                && let Some(candidate) = item
                    .get("baseUrl")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                && let Err(err) = crate::services::gateway::proxy::validate_provider_endpoint_url(candidate).await
            {
                return Ok(Response::new(Json(json!({
                    "error": format!("{field}[{idx}] invalid baseUrl: {err}")
                })))
                .with_status(400));
            } else if field == "proxyPools"
                && let Err(err) = validate_proxy_url_field(item)
            {
                return Ok(Response::new(Json(json!({
                    "error": format!("{field}[{idx}] {err}")
                })))
                .with_status(400));
            }
        }
    }

    if let Some(incoming) = body.get("settings").and_then(Value::as_object) {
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

    let mut imported =
        json!({ "apiKeys": 0, "providerConnections": 0, "combos": 0, "providerNodes": 0, "proxyPools": 0 });
    if let Some(list) = body.get("apiKeys").and_then(Value::as_array) {
        for item in list {
            let existing_id = if let Some(id) = item.get("id").and_then(Value::as_str).filter(|s| !s.is_empty())
                && api_keys::get(id).await?.is_some()
            {
                Some(id.to_string())
            } else if let Some(key) = item.get("key").and_then(Value::as_str).filter(|s| !s.is_empty())
                && let Some(found) = api_keys::find_by_key(key).await?
            {
                found.get("id").and_then(Value::as_str).map(str::to_string)
            } else {
                None
            };
            if let Some(id) = existing_id {
                let _ = api_keys::update(&id, item).await?;
            } else {
                let _ = api_keys::create(item).await?;
            }
            imported["apiKeys"] = json!(imported["apiKeys"].as_i64().unwrap_or(0) + 1);
        }
    }
    if let Some(list) = body.get("providerConnections").and_then(Value::as_array) {
        for item in list {
            if let Some(id) = item.get("id").and_then(Value::as_str).filter(|s| !s.is_empty())
                && provider_store::get(id).await?.is_some()
            {
                let _ = provider_store::update(id, item).await?;
            } else {
                let _ = provider_store::create(item).await?;
            }
            imported["providerConnections"] = json!(imported["providerConnections"].as_i64().unwrap_or(0) + 1);
        }
    }
    if let Some(list) = body.get("combos").and_then(Value::as_array) {
        for item in list {
            if let Some(id) = item.get("id").and_then(Value::as_str).filter(|s| !s.is_empty())
                && combos::get(id).await?.is_some()
            {
                let _ = combos::update(id, item).await?;
            } else {
                let _ = combos::create(item).await?;
            }
            imported["combos"] = json!(imported["combos"].as_i64().unwrap_or(0) + 1);
        }
    }
    if let Some(list) = body.get("providerNodes").and_then(Value::as_array) {
        for item in list {
            if let Some(id) = item.get("id").and_then(Value::as_str).filter(|s| !s.is_empty())
                && provider_nodes::get(id).await?.is_some()
            {
                let _ = provider_nodes::update(id, item).await?;
            } else {
                let _ = provider_nodes::create(item).await?;
            }
            imported["providerNodes"] = json!(imported["providerNodes"].as_i64().unwrap_or(0) + 1);
        }
    }
    if let Some(list) = body.get("proxyPools").and_then(Value::as_array) {
        for item in list {
            if let Some(id) = item.get("id").and_then(Value::as_str).filter(|s| !s.is_empty())
                && proxy_pools::get(id).await?.is_some()
            {
                let _ = proxy_pools::update(id, item).await?;
            } else {
                let _ = proxy_pools::create(item).await?;
            }
            imported["proxyPools"] = json!(imported["proxyPools"].as_i64().unwrap_or(0) + 1);
        }
    }
    Ok(Response::new(Json(json!({ "ok": true, "imported": imported }))))
}
