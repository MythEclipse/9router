use laravel::http::{Next, Request, Response, middleware};
use laravel::prelude::*;
use serde_json::json;

use crate::auth;

/// Dashboard API guard: accepts the signed `auth_token` session cookie. When login is
/// disabled (`REQUIRE_LOGIN=false`) the dashboard is open, matching the legacy flag.
#[middleware]
pub async fn require_dashboard_auth(request: Request, next: Next) -> Response {
    if !auth::dashboard_enabled() {
        return next.run(request).await;
    }
    if auth::session_from_cookie_header(request.header("cookie")).is_some() {
        return next.run(request).await;
    }
    Response::new(Json(json!({ "error": "Unauthorized" }))).with_status(401)
}
