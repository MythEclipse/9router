use laravel::auth::Auth;
use laravel::http::{Next, Request, Response, middleware};
use laravel::prelude::*;
use serde_json::json;

use crate::auth;
use crate::models::User;

async fn is_authorized(auth_guard: &Auth<User>, request: &Request) -> bool {
    if !auth::login_required().await {
        return true;
    }
    if let Some(claims) = auth::session_from_cookie_header(request.header("cookie"))
        && claims.get("role").and_then(serde_json::Value::as_str) == Some("admin")
    {
        return true;
    }
    auth_guard
        .user()
        .await
        .ok()
        .flatten()
        .is_some_and(|user| user.email_verified_at.is_some())
}

/// Dashboard API guard: accepts either the signed `auth_token` session cookie or an
/// authenticated, verified Laravel `User` session (used by the Halogen panel). When login is
/// disabled (`REQUIRE_LOGIN=false` or `settings.requireLogin=false`) the dashboard is open.
#[middleware]
pub async fn require_dashboard_auth(auth_guard: Auth<User>, request: Request, next: Next) -> Response {
    let started = std::time::Instant::now();
    let method = request.method().to_string();
    let path = request.path().to_string();
    let ip = request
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
        .unwrap_or("127.0.0.1")
        .to_string();
    let authorized = is_authorized(&auth_guard, &request).await;
    let response = if authorized {
        next.run(request).await
    } else {
        Response::new(Json(json!({ "error": "Unauthorized" })))
            .with_status(401)
            .with_header("x-auth-redirect", "/dashboard/login")
    };
    let status = response.status().as_u16() as i64;
    let _ = crate::services::storage::observability::insert_access_event(&json!({
        "method": method,
        "path": path,
        "status": status,
        "ms": started.elapsed().as_millis() as i64,
        "ip": ip,
        "role": if authorized { "admin" } else { "anonymous" },
    }))
    .await;
    response
}
