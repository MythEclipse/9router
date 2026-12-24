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
