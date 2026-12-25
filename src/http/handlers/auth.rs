use laravel::auth::Auth;
use laravel::http::{Request, Response};
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::auth;
use crate::models::User;

const MAX_LOGIN_FAILURES: i64 = 10;
const LOGIN_WINDOW_SECS: i64 = 900;

fn max_login_failures() -> i64 {
    std::env::var("LOGIN_MAX_FAILURES")
        .ok()
        .and_then(|s| s.trim().parse::<i64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(MAX_LOGIN_FAILURES)
}

fn login_window_secs() -> i64 {
    std::env::var("LOGIN_WINDOW_SECS")
        .ok()
        .and_then(|s| s.trim().parse::<i64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(LOGIN_WINDOW_SECS)
}

fn client_ip(request: &Request) -> String {
    request
        .header("x-real-ip")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            request
                .header("x-forwarded-for")
                .and_then(|value| value.rsplit(',').next())
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })
        .unwrap_or("local")
        .to_string()
}

async fn login_blocked(ip: &str) -> bool {
    let Ok(Some(record)) = crate::services::storage::kv::get("login_attempts", ip).await else {
        return false;
    };
    let count = record.get("count").and_then(Value::as_i64).unwrap_or(0);
    let first = record.get("firstAt").and_then(Value::as_i64).unwrap_or(0);
    let now = chrono::Utc::now().timestamp();
    now - first < login_window_secs() && count >= max_login_failures()
}

async fn record_login_failure(ip: &str) {
    let now = chrono::Utc::now().timestamp();
    let current = crate::services::storage::kv::get("login_attempts", ip)
        .await
        .ok()
        .flatten();
    let (count, first_at) = match current {
        Some(record) => {
            let count = record.get("count").and_then(Value::as_i64).unwrap_or(0);
            let first = record.get("firstAt").and_then(Value::as_i64).unwrap_or(now);
            if now - first >= login_window_secs() {
                (1, now)
            } else {
                (count + 1, first)
            }
        }
        None => (1, now),
    };
    let _ =
        crate::services::storage::kv::put("login_attempts", ip, &json!({ "count": count, "firstAt": first_at })).await;
}

async fn clear_login_failures(ip: &str) {
    let _ = crate::services::storage::kv::delete("login_attempts", ip).await;
}

pub async fn login(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let password = body.get("password").and_then(Value::as_str).filter(|s| !s.is_empty());
    let api_key = body.get("apiKey").or_else(|| body.get("key")).and_then(Value::as_str);
    let ip = client_ip(&request);

    if let Some(password) = password {
        if login_blocked(&ip).await {
            return Ok(
                Response::new(Json(json!({ "error": "Too many login attempts. Try again later." }))).with_status(429),
            );
        }
        if auth::password_matches(password).await {
            clear_login_failures(&ip).await;
            let token = auth::create_token(&json!({ "role": "admin" }));
            return Ok(Response::new(Json(json!({ "ok": true, "role": "admin" })))
                .with_header("set-cookie", auth::cookie_header(&token)));
        }
        record_login_failure(&ip).await;
        return Ok(Response::new(Json(json!({ "error": "Invalid password" }))).with_status(401));
    }

    if api_key.is_some() {
        if login_blocked(&ip).await {
            return Ok(
                Response::new(Json(json!({ "error": "Too many login attempts. Try again later." }))).with_status(429),
            );
        }
        record_login_failure(&ip).await;
        return Ok(Response::new(Json(json!({
            "error": "API keys cannot sign in to the admin dashboard. Use them on /v1/* endpoints instead."
        })))
        .with_status(403));
    }

    Ok(Response::new(Json(json!({ "error": "Password required" }))).with_status(400))
}

pub async fn logout() -> Response {
    Response::new(Json(json!({ "ok": true }))).with_header("set-cookie", auth::clear_cookie_header())
}

pub async fn status(auth_guard: Auth<User>, request: Request) -> Json<Value> {
    let full_permissions = json!({
        "manageApiKeys": true,
        "manageModels": true,
        "manageProviders": true,
        "manageTools": true,
        "manageAdvanced": true,
        "managePlugins": true,
        "manageMediaProviders": true,
        "viewUsage": true,
    });
    let require_login = auth::login_required().await;
    if let Some(claims) = auth::session_from_cookie_header(request.header("cookie")) {
        return Json(json!({
            "authenticated": true,
            "hasPassword": true,
            "role": claims.get("role").and_then(Value::as_str).unwrap_or("admin"),
            "keyId": claims.get("keyId"),
            "userId": claims.get("userId").and_then(Value::as_str).unwrap_or("dashboard"),
            "permissions": full_permissions,
            "requireLogin": require_login,
        }));
    }
    if let Some(user) = auth_guard
        .user()
        .await
        .ok()
        .flatten()
        .filter(|user| user.email_verified_at.is_some())
    {
        return Json(json!({
            "authenticated": true,
            "hasPassword": true,
            "role": "admin",
            "keyId": null,
            "userId": user.id.to_string(),
            "displayName": user.name,
            "email": user.email,
            "permissions": full_permissions,
            "requireLogin": require_login,
        }));
    }
    Json(json!({
        "authenticated": false,
        "hasPassword": true,
        "role": null,
        "keyId": null,
        "permissions": full_permissions,
        "requireLogin": require_login,
    }))
}

/// OIDC/SAML are not configured in the single-crate build unless env is supplied.
pub async fn sso_test() -> Json<Value> {
    Json(json!({ "configured": false }))
}
