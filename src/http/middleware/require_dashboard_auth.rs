use laravel::http::{Next, Request, Response, middleware};
use laravel::prelude::*;
use serde_json::json;

use crate::auth;

/// Dashboard API guard: accepts the signed `auth_token` session cookie. When login is
/// disabled (`REQUIRE_LOGIN=false`) the dashboard is open, matching the legacy flag.
#[middleware]
pub async fn require_dashboard_auth(request: Request, next: Next) -> Response {
    let started = std::time::Instant::now();
    let method = request.method().to_string();
    let path = request.path().to_string();
    let ip = request
        .header("x-forwarded-for")
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| request.header("x-real-ip").map(str::trim))
        .unwrap_or("127.0.0.1")
        .to_string();
    let authorized = !auth::dashboard_enabled() || auth::session_from_cookie_header(request.header("cookie")).is_some();
    let response = if authorized {
        next.run(request).await
    } else {
        Response::new(Json(json!({ "error": "Unauthorized" }))).with_status(401)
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
