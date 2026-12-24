use laravel::http::{Request, Response};
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::auth;
use crate::services::storage::api_keys;

pub async fn login(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let password = body.get("password").and_then(Value::as_str).unwrap_or("");
    let api_key = body
        .get("apiKey")
        .or_else(|| body.get("key"))
        .and_then(Value::as_str);

    if !password.is_empty() {
        if auth::password_matches(password).await {
            let token = auth::create_token(&json!({ "role": "admin" }));
            return Ok(Response::new(Json(json!({ "ok": true, "role": "admin" })))
                .with_header("set-cookie", auth::cookie_header(&token)));
        }
        return Ok(
            Response::new(Json(json!({ "error": "Invalid password" }))).with_status(401)
        );
    }

    if let Some(raw_key) = api_key {
        if let Some(key) = api_keys::find_by_key(raw_key.trim()).await? {
            let is_active = key.get("isActive").and_then(Value::as_bool).unwrap_or(true);
            if !is_active {
                return Ok(Response::new(Json(json!({ "error": "API key is inactive" })))
                    .with_status(401));
            }
            let key_id = key.get("id").and_then(Value::as_str).unwrap_or("");
            let token = auth::create_token(&json!({ "role": "apikey", "keyId": key_id }));
            return Ok(Response::new(Json(json!({
                "ok": true,
                "role": "apikey",
                "keyId": key_id,
            })))
            .with_header("set-cookie", auth::cookie_header(&token)));
        }
        return Ok(Response::new(Json(json!({ "error": "API key not found" }))).with_status(401));
    }

    Ok(Response::new(Json(json!({ "error": "Password required" }))).with_status(400))
}

pub async fn logout() -> Response {
    Response::new(Json(json!({ "ok": true }))).with_header("set-cookie", auth::clear_cookie_header())
}

pub async fn status(request: Request) -> Json<Value> {
    match auth::session_from_cookie_header(request.header("cookie")) {
        Some(claims) => Json(json!({
            "authenticated": true,
            "role": claims.get("role").and_then(Value::as_str).unwrap_or("admin"),
            "keyId": claims.get("keyId"),
            "userId": claims.get("userId").and_then(Value::as_str).unwrap_or("dashboard"),
            "requireLogin": auth::dashboard_enabled(),
        })),
        None => Json(json!({
            "authenticated": false,
            "role": null,
            "keyId": null,
            "requireLogin": auth::dashboard_enabled(),
        })),
    }
}

/// OIDC/SAML are not configured in the single-crate build unless env is supplied.
pub async fn sso_test() -> Json<Value> {
    Json(json!({ "configured": false }))
}
