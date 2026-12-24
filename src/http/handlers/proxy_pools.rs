use laravel::http::Request;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::storage::proxy_pools as store;

pub async fn index() -> laravel::Result<Json<Value>> {
    Ok(Json(json!({ "proxyPools": store::list().await? })))
}

pub async fn store(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    if let Some(id) = body.get("id").and_then(Value::as_str)
        && let Some(updated) = store::update(id, &body).await?
    {
        return Ok(Response::new(Json(json!({ "proxyPool": updated }))));
    }
    let created = store::create(&body).await?;
    Ok(Response::new(Json(json!({ "proxyPool": created }))).with_status(201))
}

pub async fn show(Params(id): Params<String>) -> laravel::Result<Response> {
    match store::get(&id).await? {
        Some(pool) => Ok(Response::new(Json(pool))),
        None => Ok(Response::new(Json(json!({ "error": "Proxy pool not found" }))).with_status(404)),
    }
}

pub async fn update(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    match store::update(&id, &body).await? {
        Some(pool) => Ok(Response::new(Json(pool))),
        None => Ok(Response::new(Json(json!({ "error": "Proxy pool not found" }))).with_status(404)),
    }
}

pub async fn destroy(Params(id): Params<String>) -> laravel::Result<Response> {
    if store::delete(&id).await? {
        Ok(Response::new(Json(json!({ "ok": true }))))
    } else {
        Ok(Response::new(Json(json!({ "error": "Proxy pool not found" }))).with_status(404))
    }
}

/// `POST /api/proxy-pools/bulk` — create multiple proxy pools at once.
pub async fn bulk(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let items = body
        .get("pools")
        .and_then(Value::as_array)
        .cloned()
        .or_else(|| body.as_array().cloned())
        .unwrap_or_default();
    let mut created = Vec::new();
    for item in items {
        if let Ok(record) = store::create(&item).await {
            created.push(record);
        }
    }
    Ok(Response::new(Json(json!({ "created": created, "count": created.len() }))).with_status(201))
}

pub async fn bulk_destroy(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let pools = store::list().await?;
    let ids: Vec<String> = if body.get("all").and_then(Value::as_bool) == Some(true) {
        pools
            .iter()
            .filter_map(|pool| pool.get("id").and_then(Value::as_str).map(str::to_string))
            .collect()
    } else {
        body.get("ids")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect()
    };
    if ids.is_empty() {
        return Ok(Response::new(Json(json!({ "error": "No proxy pools selected" }))).with_status(400));
    }
    let mut deleted_count = 0;
    for id in ids {
        if store::delete(&id).await? {
            deleted_count += 1;
        }
    }
    Ok(Response::new(Json(json!({ "deletedCount": deleted_count }))))
}

pub async fn netlify_deploy(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let token = body.get("netlifyToken").and_then(Value::as_str).unwrap_or("").trim();
    if token.is_empty() {
        return Ok(Response::new(Json(json!({ "error": "Netlify API token is required" }))).with_status(400));
    }
    let requested_name = body
        .get("projectName")
        .or_else(|| body.get("siteName"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let name = sanitize_netlify_name(requested_name);
    match crate::services::netlify_relay::deploy(token, &name).await {
        Ok(deployment) => Ok(Response::new(Json(json!({
            "proxyPool": deployment.proxy_pool,
            "deployUrl": deployment.deploy_url,
        })))
        .with_status(201)),
        Err(error) => Ok(Response::new(Json(json!({ "error": error.message }))).with_status(error.status)),
    }
}

fn sanitize_netlify_name(raw: &str) -> String {
    let cleaned = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' {
                character
            } else {
                '-'
            }
        })
        .collect::<String>();
    let cleaned = cleaned.trim_matches('-').to_string();
    if cleaned.is_empty() {
        format!("relay-{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
    } else {
        cleaned
    }
}

/// `POST /api/proxy-pools/{id}/test` — test a stored proxy pool URL against an upstream endpoint.
pub async fn test(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let Some(pool) = store::get(&id).await? else {
        return Ok(Response::new(Json(json!({ "ok": false, "error": "Proxy pool not found" }))).with_status(404));
    };
    let url = pool
        .get("url")
        .or_else(|| pool.get("proxy"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if url.is_empty() {
        return Ok(Response::new(Json(
            json!({ "ok": false, "error": "Proxy pool has no url" }),
        )));
    }
    let target = body
        .get("targetUrl")
        .and_then(Value::as_str)
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
        .map(str::to_string)
        .or_else(|| {
            body.get("provider")
                .and_then(Value::as_str)
                .and_then(crate::services::gateway::providers::find)
                .and_then(crate::services::gateway::providers::base_url)
                .map(str::to_string)
        })
        .unwrap_or_else(|| "https://api.openai.com/v1/models".to_string());
    let Ok(proxy) = reqwest::Proxy::all(url) else {
        return Ok(Response::new(Json(
            json!({ "ok": false, "error": "Invalid proxy url" }),
        )));
    };
    let Ok(client) = reqwest::Client::builder()
        .proxy(proxy)
        .timeout(std::time::Duration::from_secs(8))
        .build()
    else {
        return Ok(Response::new(Json(
            json!({ "ok": false, "error": "Proxy client error" }),
        )));
    };
    let started = std::time::Instant::now();
    match client.get(&target).send().await {
        Ok(response) => Ok(Response::new(Json(json!({
            "ok": response.status().is_success() || response.status().is_client_error(),
            "target": target,
            "status": response.status().as_u16(),
            "latencyMs": started.elapsed().as_millis() as i64,
        })))),
        Err(error) => Ok(Response::new(Json(json!({
            "ok": false,
            "target": target,
            "error": error.to_string(),
        })))),
    }
}
