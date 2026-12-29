use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::mitm;

/// `GET /api/mitm` — MITM proxy state and root certificate status.
pub async fn status() -> laravel::Result<Json<Value>> {
    Ok(Json(mitm::status().await?))
}

/// `POST /api/mitm` — update MITM enabled flag / port.
pub async fn update(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    Ok(Json(mitm::update(&body).await?))
}

/// `POST /api/mitm/cert/generate` — create the root CA if it does not exist.
pub async fn cert_generate() -> laravel::Result<Response> {
    match mitm::ensure_ca() {
        Ok(info) => Ok(Response::new(Json(json!({ "ok": true, "ca": info }))).with_status(201)),
        Err(error) => Ok(Response::new(Json(json!({ "ok": false, "error": error }))).with_status(500)),
    }
}

/// `GET /api/mitm/cert` — download the root CA certificate PEM.
pub async fn cert_download() -> laravel::Result<Response> {
    match mitm::ca_pem() {
        Ok(pem) => Ok(Response::new(pem).with_header("content-type", "application/x-pem-file")),
        Err(error) => Ok(Response::new(Json(json!({ "ok": false, "error": error }))).with_status(500)),
    }
}

/// `DELETE /api/mitm/cert` — remove the root CA and host certificates.
pub async fn cert_delete() -> laravel::Result<Json<Value>> {
    match mitm::delete_ca() {
        Ok(()) => Ok(Json(json!({ "ok": true }))),
        Err(error) => Ok(Json(json!({ "ok": false, "error": error }))),
    }
}

/// `POST /api/mitm/cert/host` — generate a CA-signed certificate for a hostname.
pub async fn cert_host(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let host = body.get("host").and_then(Value::as_str).unwrap_or("");
    match mitm::ensure_host_cert(host) {
        Ok(info) => Ok(Response::new(Json(json!({ "ok": true, "certificate": info }))).with_status(201)),
        Err(error) => Ok(Response::new(Json(json!({ "ok": false, "error": error }))).with_status(400)),
    }
}

/// `POST /api/mitm/cert/host/{host}` — path-parameter variant of host certificate generation.
pub async fn cert_host_path(Params(host): Params<String>) -> laravel::Result<Response> {
    match mitm::ensure_host_cert(&host) {
        Ok(info) => Ok(Response::new(Json(json!({ "ok": true, "certificate": info }))).with_status(201)),
        Err(error) => Ok(Response::new(Json(json!({ "ok": false, "error": error }))).with_status(400)),
    }
}

async fn cli_status_payload() -> laravel::Result<Value> {
    let status = mitm::status().await?;
    let enabled = status.get("enabled").and_then(Value::as_bool).unwrap_or(false);
    let cert_exists = status.pointer("/ca/exists").and_then(Value::as_bool).unwrap_or(false);
    Ok(json!({
        "running": enabled,
        "enabled": enabled,
        "port": status.get("port"),
        "certExists": cert_exists,
        "isWin": cfg!(windows),
        "hasCachedPassword": false,
        "needsSudoPassword": false,
        "ca": status.get("ca"),
    }))
}

/// `GET /api/cli-tools/antigravity-mitm` — dashboard MITM status card.
pub async fn cli_status() -> laravel::Result<Json<Value>> {
    Ok(Json(cli_status_payload().await?))
}

/// `POST /api/cli-tools/antigravity-mitm` — ensure CA cert and enable MITM.
pub async fn cli_start() -> laravel::Result<Response> {
    if let Err(error) = mitm::ensure_ca() {
        return Ok(Response::new(Json(json!({ "ok": false, "error": error }))).with_status(500));
    }
    let _ = mitm::update(&json!({ "enabled": true })).await?;
    Ok(Response::new(Json(cli_status_payload().await?)))
}

/// `DELETE /api/cli-tools/antigravity-mitm` — disable MITM.
pub async fn cli_stop() -> laravel::Result<Json<Value>> {
    let _ = mitm::update(&json!({ "enabled": false })).await?;
    Ok(Json(cli_status_payload().await?))
}

/// `GET /api/cli-tools/antigravity-mitm/alias` — fetch saved MITM model alias mappings.
pub async fn alias_index(request: Request) -> laravel::Result<Json<Value>> {
    let tool = request
        .uri()
        .query()
        .and_then(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .find(|(k, _)| k == "tool")
                .map(|(_, v)| v.into_owned())
        })
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "antigravity".to_string());
    let aliases = crate::services::storage::kv::get("mitmAliases", &tool)
        .await?
        .unwrap_or_else(|| json!({}));
    Ok(Json(json!({ "tool": tool, "aliases": aliases })))
}

/// `PUT`/`POST /api/cli-tools/antigravity-mitm/alias` — persist MITM model alias mappings.
pub async fn alias_update(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let tool = body
        .get("tool")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("antigravity")
        .to_string();
    let mappings = body
        .get("mappings")
        .or_else(|| body.get("aliases"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !mappings.is_object() {
        return Ok(Response::new(Json(json!({ "error": "mappings must be a JSON object" }))).with_status(400));
    }
    crate::services::storage::kv::put("mitmAliases", &tool, &mappings).await?;
    Ok(Response::new(Json(
        json!({ "ok": true, "tool": tool, "aliases": mappings }),
    )))
}
