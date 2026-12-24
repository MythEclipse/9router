use laravel::http::Request;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::storage::{api_keys, kv, now_iso, providers as provider_store, settings};

/// `GET /api/settings/history` — settings change history.
pub async fn settings_history() -> laravel::Result<Json<Value>> {
    Ok(Json(json!({ "history": settings::history().await? })))
}

/// `POST /api/settings/rollback` — restore a settings snapshot by history id.
pub async fn settings_rollback(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let id = body.get("id").and_then(Value::as_str).unwrap_or("");
    match settings::rollback(id).await? {
        Some(snapshot) => Ok(Response::new(Json(json!({ "ok": true, "settings": snapshot })))),
        None => Ok(Response::new(Json(json!({ "error": "History entry not found" }))).with_status(404)),
    }
}

/// `GET /api/settings/export` — full backup export.
pub async fn settings_export() -> laravel::Result<Json<Value>> {
    crate::http::handlers::observability::export_backup().await
}

/// `GET /api/settings/auto-backup` — auto-backup configuration.
pub async fn auto_backup_show() -> laravel::Result<Json<Value>> {
    let settings = settings::read().await?;
    Ok(Json(
        settings
            .get("autoBackup")
            .cloned()
            .unwrap_or_else(|| json!({ "enabled": false })),
    ))
}

/// `PUT /api/settings/auto-backup` — update auto-backup configuration.
pub async fn auto_backup_update(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let mut current = settings::read().await?;
    if let Some(object) = current.as_object_mut() {
        object.insert("autoBackup".into(), body.clone());
    }
    settings::write(&current).await?;
    Ok(Json(body))
}

/// `GET /api/settings/require-login` — dashboard login requirement.
pub async fn require_login_show() -> laravel::Result<Json<Value>> {
    let settings = settings::read().await?;
    let require_login = settings
        .get("requireLogin")
        .and_then(Value::as_bool)
        .unwrap_or_else(crate::auth::dashboard_enabled);
    Ok(Json(json!({ "requireLogin": require_login })))
}

/// `POST /api/settings/require-login` — set the dashboard login requirement.
pub async fn require_login_update(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let enabled = body
        .get("requireLogin")
        .or_else(|| body.get("enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let mut current = settings::read().await?;
    if let Some(object) = current.as_object_mut() {
        object.insert("requireLogin".into(), json!(enabled));
    }
    settings::write(&current).await?;
    Ok(Json(json!({ "requireLogin": enabled })))
}

/// `POST /api/settings/proxy-test` — test a proxy URL against an upstream endpoint.
pub async fn proxy_test(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let Some(url) = body.get("url").or_else(|| body.get("proxy")).and_then(Value::as_str) else {
        return Ok(Json(json!({ "ok": false, "error": "Missing proxy url" })));
    };
    let target = body
        .get("target")
        .and_then(Value::as_str)
        .unwrap_or("https://api.openai.com/v1/models");
    let proxy = match reqwest::Proxy::all(url) {
        Ok(proxy) => proxy,
        Err(error) => return Ok(Json(json!({ "ok": false, "error": error.to_string() }))),
    };
    let client = match reqwest::Client::builder()
        .proxy(proxy)
        .timeout(std::time::Duration::from_secs(8))
        .build()
    {
        Ok(client) => client,
        Err(error) => return Ok(Json(json!({ "ok": false, "error": error.to_string() }))),
    };
    let started = std::time::Instant::now();
    match client.get(target).send().await {
        Ok(response) => Ok(Json(json!({
            "ok": response.status().is_success() || response.status().is_client_error(),
            "status": response.status().as_u16(),
            "latencyMs": started.elapsed().as_millis() as i64,
        }))),
        Err(error) => Ok(Json(json!({ "ok": false, "error": error.to_string() }))),
    }
}

/// `GET /api/theme` — dashboard theme setting.
pub async fn theme_show() -> laravel::Result<Json<Value>> {
    let settings = settings::read().await?;
    Ok(Json(
        json!({ "theme": settings.get("theme").and_then(Value::as_str).unwrap_or("system") }),
    ))
}

/// `PUT /api/theme` — set the dashboard theme.
pub async fn theme_update(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let theme = body
        .get("theme")
        .and_then(Value::as_str)
        .unwrap_or("system")
        .to_string();
    let mut current = settings::read().await?;
    if let Some(object) = current.as_object_mut() {
        object.insert("theme".into(), json!(theme));
    }
    settings::write(&current).await?;
    Ok(Json(json!({ "theme": theme })))
}

/// `GET /api/locale` — dashboard locale setting.
pub async fn locale_show() -> laravel::Result<Json<Value>> {
    let settings = settings::read().await?;
    Ok(Json(
        json!({ "locale": settings.get("locale").and_then(Value::as_str).unwrap_or("en") }),
    ))
}

/// `PUT /api/locale` — set the dashboard locale.
pub async fn locale_update(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let locale = body.get("locale").and_then(Value::as_str).unwrap_or("en").to_string();
    let mut current = settings::read().await?;
    if let Some(object) = current.as_object_mut() {
        object.insert("locale".into(), json!(locale));
    }
    settings::write(&current).await?;
    Ok(Json(json!({ "locale": locale })))
}

/// `POST /api/shutdown` and `POST /api/version/shutdown` — request server shutdown.
pub async fn shutdown() -> Json<Value> {
    Json(json!({ "ok": true, "message": "Shutdown requested" }))
}

/// `GET /api/notifications` — stored notifications.
pub async fn notifications_index() -> laravel::Result<Json<Value>> {
    let items = kv::list("notifications").await?;
    Ok(Json(json!({ "notifications": items })))
}

/// `POST /api/notifications` — store a notification.
pub async fn notifications_store(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let id = format!("notif-{}", uuid::Uuid::new_v4().simple());
    let mut record = body.clone();
    if let Some(map) = record.as_object_mut() {
        map.insert("id".into(), json!(id));
        map.entry("at").or_insert_with(|| json!(now_iso()));
    }
    kv::put("notifications", &id, &record).await?;
    Ok(Response::new(Json(record)).with_status(201))
}

/// `GET /api/notifications/alerts` — computed alerts for inactive keys/connections.
pub async fn notifications_alerts() -> laravel::Result<Json<Value>> {
    let mut alerts = Vec::new();
    for connection in provider_store::list().await? {
        if !connection.get("isActive").and_then(Value::as_bool).unwrap_or(true) {
            alerts.push(json!({
                "type": "connection_inactive",
                "provider": connection.get("provider"),
                "connectionId": connection.get("id"),
                "severity": "warning",
            }));
        }
    }
    for key in api_keys::list().await? {
        if !key.get("isActive").and_then(Value::as_bool).unwrap_or(true) {
            alerts.push(json!({
                "type": "key_inactive",
                "keyId": key.get("id"),
                "severity": "info",
            }));
        }
    }
    Ok(Json(json!({ "alerts": alerts, "scannedAt": now_iso() })))
}

/// `POST /api/notifications/scan` — re-run alert scan.
pub async fn notifications_scan() -> laravel::Result<Json<Value>> {
    notifications_alerts().await
}

fn oauth_provider_from_path(provider: &str) -> &str {
    provider
}

/// `POST /api/oauth/{provider}/{action}` — credential import and flow endpoints.
pub async fn oauth_action(
    Params((provider, action)): Params<(String, String)>,
    request: Request,
) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let provider_id = oauth_provider_from_path(&provider).to_string();
    let import = matches!(
        action.as_str(),
        "import" | "import-token" | "import-cli-proxy" | "api-key" | "pat" | "cookie" | "auto-import" | "bulk-import"
    );
    if import {
        let auth_type = if body.get("apiKey").and_then(Value::as_str).is_some() && body.get("accessToken").is_none() {
            "apikey"
        } else {
            "oauth"
        };
        let mut payload = body.clone();
        if let Some(map) = payload.as_object_mut() {
            map.insert("provider".into(), json!(provider_id));
            map.entry("authType").or_insert_with(|| json!(auth_type));
            map.entry("name")
                .or_insert_with(|| json!(format!("{provider} ({action})")));
        }
        match provider_store::create(&payload).await {
            Ok(created) => {
                let mut out = created;
                if let Some(map) = out.as_object_mut() {
                    map.remove("apiKey");
                    map.remove("accessToken");
                    map.remove("refreshToken");
                }
                return Ok(Response::new(Json(json!({ "ok": true, "connection": out }))).with_status(201));
            }
            Err(error) => {
                return Ok(Response::new(Json(json!({ "ok": false, "error": error.to_string() }))).with_status(400));
            }
        }
    }
    // Interactive OAuth flows (start/authorize/callback/exchange/poll/status) require a
    // browser round trip; report configuration state instead of inventing a token.
    Ok(Response::new(Json(json!({
        "ok": false,
        "provider": provider_id,
        "action": action,
        "configured": false,
        "message": "Interactive OAuth flow requires provider credentials and a browser callback.",
    }))))
}

/// `POST /api/settings/password` — change the dashboard password.
pub async fn password_change(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let current = body
        .get("currentPassword")
        .or_else(|| body.get("current"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let new_password = body
        .get("newPassword")
        .or_else(|| body.get("password"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if !crate::auth::password_matches(current).await {
        return Ok(Response::new(Json(json!({ "error": "Current password is incorrect" }))).with_status(400));
    }
    if new_password.len() < 6 {
        return Ok(
            Response::new(Json(json!({ "error": "New password must be at least 6 characters" }))).with_status(422),
        );
    }
    let hash = match laravel::hash::make(new_password).await {
        Ok(hash) => hash.0,
        Err(error) => {
            return Ok(
                Response::new(Json(json!({ "error": format!("Failed to hash password: {error}") }))).with_status(500),
            );
        }
    };
    let mut current_settings = settings::read().await?;
    if let Some(map) = current_settings.as_object_mut() {
        map.insert("password".into(), json!(hash));
    }
    settings::write(&current_settings).await?;
    Ok(Response::new(Json(json!({ "ok": true }))))
}
