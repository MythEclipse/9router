use laravel::http::Request;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::storage::{api_keys, kv, now_iso, providers as provider_store, settings};

fn redact_settings_snapshot(mut snapshot: Value) -> Value {
    if let Some(map) = snapshot.as_object_mut() {
        map.remove("password");
        map.remove("jwtSecret");
        if let Some(auto_backup) = map.get_mut("autoBackup").and_then(Value::as_object_mut) {
            auto_backup.remove("tgBotToken");
            auto_backup.remove("ghToken");
        }
    }
    snapshot
}

/// `GET /api/settings/history` — settings change history (secrets redacted).
pub async fn settings_history() -> laravel::Result<Json<Value>> {
    let history: Vec<Value> = settings::history()
        .await?
        .into_iter()
        .map(|mut entry| {
            if let Some(map) = entry.as_object_mut()
                && let Some(snapshot) = map.remove("settings")
            {
                map.insert("settings".into(), redact_settings_snapshot(snapshot));
            }
            entry
        })
        .collect();
    Ok(Json(json!({ "history": history })))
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
    let current = settings::read().await?;
    Ok(Json(
        crate::services::auto_backup::view(current.get("autoBackup")).await?,
    ))
}

/// `PATCH /api/settings/auto-backup` — update auto-backup configuration.
pub async fn auto_backup_update(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let mut current = settings::read().await?;
    let mut config = current
        .get("autoBackup")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(patch) = body.as_object() {
        if let Some(enabled) = patch.get("enabled").and_then(Value::as_bool) {
            config.insert("enabled".into(), json!(enabled));
        }
        if let Some(channel) = patch
            .get("channel")
            .and_then(Value::as_str)
            .filter(|channel| matches!(*channel, "telegram" | "github"))
        {
            config.insert("channel".into(), json!(channel));
        }
        if let Some(interval) = patch.get("intervalHours").and_then(Value::as_f64) {
            let interval = if interval.is_finite() {
                interval.floor().clamp(1.0, 8760.0) as u64
            } else {
                1
            };
            config.insert("intervalHours".into(), json!(interval));
        }
        if let Some(chat_id) = patch.get("tgChatId").and_then(Value::as_str) {
            let digits: String = chat_id.chars().filter(char::is_ascii_digit).collect();
            if !chat_id.trim().is_empty() && digits.is_empty() {
                return Ok(Response::new(Json(json!({
                    "error": "Owner chat id must be the numeric Telegram id"
                })))
                .with_status(400));
            }
            if !digits.is_empty() {
                config.insert("tgChatId".into(), json!(digits));
            }
        }
        if let Some(repo) = patch
            .get("ghRepo")
            .and_then(Value::as_str)
            .filter(|repo| !repo.trim().is_empty())
        {
            config.insert("ghRepo".into(), json!(repo.trim()));
        }
        for key in ["tgBotToken", "ghToken"] {
            if let Some(value) = patch
                .get(key)
                .filter(|value| value.as_str().is_some_and(|token| !token.trim().is_empty()))
            {
                config.insert(key.to_string(), value.clone());
            }
        }
    }
    let config = Value::Object(config);
    if let Some(object) = current.as_object_mut() {
        object.insert("autoBackup".into(), config.clone());
    }
    settings::write(&current).await?;
    Ok(Response::new(Json(
        crate::services::auto_backup::view(Some(&config)).await?,
    )))
}

pub async fn auto_backup_test(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    if body.get("action").and_then(Value::as_str) != Some("test") {
        return Ok(Response::new(Json(json!({ "error": "Unsupported action" }))).with_status(400));
    }
    let Some(password) = body.get("password").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
        return Ok(Response::new(Json(json!({ "error": "Invalid password" }))).with_status(401));
    };
    if !crate::auth::password_matches(password).await {
        return Ok(Response::new(Json(json!({ "error": "Invalid password" }))).with_status(401));
    }
    match crate::services::auto_backup::send_now().await {
        Ok(result) => Ok(Response::new(Json(result))),
        Err(error) => Ok(Response::new(Json(json!({ "ok": false, "error": error })))),
    }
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
pub async fn require_login_update(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let enabled = body
        .get("requireLogin")
        .or_else(|| body.get("enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if !enabled {
        let Some(password) = body
            .get("currentPassword")
            .or_else(|| body.get("password"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            return Ok(Response::new(Json(json!({
                "error": "Current password is required to disable dashboard login"
            })))
            .with_status(401));
        };
        if !crate::auth::password_matches(password).await {
            return Ok(Response::new(Json(json!({ "error": "Invalid password" }))).with_status(401));
        }
    }
    let mut current = settings::read().await?;
    if let Some(object) = current.as_object_mut() {
        object.insert("requireLogin".into(), json!(enabled));
    }
    settings::write(&current).await?;
    Ok(Response::new(Json(json!({ "requireLogin": enabled }))))
}

/// `POST /api/settings/proxy-test` — test a proxy URL and verify its egress IP.
pub async fn proxy_test(request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let Some(url) = body
        .get("proxyUrl")
        .or_else(|| body.get("url"))
        .or_else(|| body.get("proxy"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(Json(json!({ "ok": false, "error": "Missing proxyUrl" })));
    };
    let default_target = std::env::var("PROXY_TEST_URL")
        .ok()
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
        .unwrap_or_else(|| "https://google.com/".to_string());
    let target = body
        .get("testUrl")
        .or_else(|| body.get("targetUrl"))
        .or_else(|| body.get("target"))
        .and_then(Value::as_str)
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
        .unwrap_or(&default_target);
    if let Err(error) = crate::services::gateway::proxy::validate_public_url(target).await {
        return Ok(Json(json!({ "ok": false, "error": error })));
    }
    let host_ip_hint = body.get("hostIp").and_then(Value::as_str);

    let pool = if crate::services::gateway::proxy::is_serverless_relay_url(url) {
        let normalized_url = url.trim().trim_end_matches('/');
        crate::services::storage::proxy_pools::list()
            .await
            .unwrap_or_default()
            .into_iter()
            .find(|p| {
                crate::services::gateway::proxy::pool_proxy_url(p)
                    .is_some_and(|u| u.trim().trim_end_matches('/') == normalized_url)
            })
            .unwrap_or_else(|| json!({}))
    } else {
        json!({})
    };

    let outcome = crate::services::gateway::proxy::probe_relay_pool(&pool, url, target, host_ip_hint, None).await;
    Ok(Json(json!({
        "ok": outcome.ok,
        "status": outcome.status,
        "statusText": outcome.status_text,
        "elapsedMs": outcome.elapsed_ms,
        "latencyMs": outcome.elapsed_ms,
        "egressIp": outcome.egress_ip,
        "egressIpError": outcome.egress_ip_error,
        "hostIp": outcome.host_ip,
        "egressChanged": outcome.egress_changed,
        "error": outcome.error,
    })))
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
    match action.as_str() {
        "authorize" | "start" | "login" => oauth_start(&provider_id, &body).await,
        "callback" | "exchange" => oauth_callback(&provider_id, &body).await,
        "poll" | "status" => oauth_poll(&provider_id, &body).await,
        "refresh" => oauth_refresh(&provider_id, &body).await,
        _ => Ok(Response::new(Json(json!({
            "ok": false,
            "provider": provider_id,
            "action": action,
            "message": "Unsupported OAuth action.",
        })))
        .with_status(400)),
    }
}

/// `POST /api/settings/password` — change the dashboard password.
pub async fn password_change(request: Request) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));
    let Some(current) = body
        .get("currentPassword")
        .or_else(|| body.get("current"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return Ok(Response::new(Json(json!({ "error": "Current password is incorrect" }))).with_status(400));
    };
    let Some(new_password) = body
        .get("newPassword")
        .or_else(|| body.get("password"))
        .and_then(Value::as_str)
        .filter(|s| s.len() >= 6)
    else {
        return Ok(
            Response::new(Json(json!({ "error": "New password must be at least 6 characters" }))).with_status(422),
        );
    };
    if !crate::auth::password_matches(current).await {
        return Ok(Response::new(Json(json!({ "error": "Current password is incorrect" }))).with_status(400));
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

struct OAuthConfig {
    client_id: String,
    client_secret: String,
    authorize_url: String,
    token_url: String,
}

fn env_key(provider: &str, suffix: &str) -> String {
    let normalized: String = provider
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    format!("{normalized}_OAUTH_{suffix}")
}

fn resolve_provider_config(provider: &str, body: &Value) -> OAuthConfig {
    let pick = |field: &str, suffix: &str| -> String {
        body.get(field)
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| std::env::var(env_key(provider, suffix)).ok())
            .unwrap_or_default()
    };
    let authorize_url = pick("authorizeUrl", "AUTHORIZE_URL");
    let token_url = pick("tokenUrl", "TOKEN_URL");
    OAuthConfig {
        client_id: pick("clientId", "CLIENT_ID"),
        client_secret: pick("clientSecret", "CLIENT_SECRET"),
        authorize_url: if authorize_url.is_empty() {
            format!("https://{provider}.com/oauth/authorize")
        } else {
            authorize_url
        },
        token_url: if token_url.is_empty() {
            format!("https://{provider}.com/oauth/token")
        } else {
            token_url
        },
    }
}

async fn oauth_start(provider: &str, body: &Value) -> laravel::Result<Response> {
    let config = resolve_provider_config(provider, body);
    if config.client_id.is_empty() {
        return Ok(Response::new(Json(json!({
            "ok": false,
            "provider": provider,
            "configured": false,
            "error": "Missing OAuth client id. Set {env} or pass clientId.",
            "env": env_key(provider, "CLIENT_ID"),
        })))
        .with_status(400));
    }
    let state = uuid::Uuid::new_v4().simple().to_string();
    let base_url = std::env::var("APP_URL")
        .ok()
        .map(|s| s.trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            let port = std::env::var("PORT").unwrap_or_else(|_| "20128".to_string());
            format!("http://127.0.0.1:{port}")
        });
    let redirect_uri = body
        .get("redirectUri")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("{base_url}/api/oauth/{provider}/callback"));
    let record = json!({
        "provider": provider,
        "redirectUri": redirect_uri,
        "clientId": config.client_id,
        "clientSecret": config.client_secret,
        "tokenUrl": config.token_url,
        "createdAt": now_iso(),
    });
    kv::put("oauthStates", &state, &record).await?;
    let mut url = format!(
        "{}?response_type=code&client_id={}&redirect_uri={}&state={}",
        config.authorize_url,
        urlencode(&config.client_id),
        urlencode(&redirect_uri),
        urlencode(&state)
    );
    if let Some(scopes) = body.get("scopes").and_then(Value::as_str) {
        url.push_str(&format!("&scope={}", urlencode(scopes)));
    }
    Ok(Response::new(Json(json!({
        "ok": true,
        "provider": provider,
        "state": state,
        "redirectUri": redirect_uri,
        "authorizeUrl": url,
    }))))
}

fn urlencode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (byte as char).to_string(),
            other => format!("%{other:02X}"),
        })
        .collect()
}

async fn validate_oauth_token_url(token_url: &str) -> Result<(), String> {
    if !token_url.starts_with("https://") {
        if std::env::var("APP_ENV").as_deref() == Ok("testing")
            && (token_url.starts_with("http://127.0.0.1:") || token_url.starts_with("http://localhost:"))
        {
            return Ok(());
        }
        return Err("OAuth token URL must use HTTPS".to_string());
    }
    crate::services::gateway::proxy::validate_public_url(token_url)
        .await
        .map(|_| ())
}

async fn oauth_callback(provider: &str, body: &Value) -> laravel::Result<Response> {
    let code = body.get("code").and_then(Value::as_str).unwrap_or("");
    let state = body.get("state").and_then(Value::as_str).unwrap_or("");
    if code.is_empty() {
        return Ok(Response::new(Json(json!({ "ok": false, "error": "Missing authorization code" }))).with_status(400));
    }
    let stored = if state.is_empty() {
        None
    } else {
        kv::get("oauthStates", state).await?
    };
    let Some(stored) = stored else {
        return Ok(
            Response::new(Json(json!({ "ok": false, "error": "Unknown or expired OAuth state" }))).with_status(400),
        );
    };
    if !state.is_empty() {
        let _ = kv::delete("oauthStates", state).await;
    }
    let token_url = stored.get("tokenUrl").and_then(Value::as_str).unwrap_or("");
    if let Err(error) = validate_oauth_token_url(token_url).await {
        return Ok(Response::new(Json(json!({ "ok": false, "error": error }))).with_status(400));
    }
    let redirect_uri = stored.get("redirectUri").and_then(Value::as_str).unwrap_or("");
    let client_id = stored.get("clientId").and_then(Value::as_str).unwrap_or("");
    let client_secret = stored.get("clientSecret").and_then(Value::as_str).unwrap_or("");
    let response = match reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .unwrap_or_default()
        .post(token_url)
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect_uri),
            ("client_id", client_id),
            ("client_secret", client_secret),
        ])
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => {
            return Ok(Response::new(Json(
                json!({ "ok": false, "error": format!("Token exchange failed: {error}") }),
            ))
            .with_status(502));
        }
    };
    let status = response.status();
    let payload: Value = response.json().await.unwrap_or_else(|_| json!({}));
    if !status.is_success() {
        return Ok(Response::new(Json(json!({
            "ok": false,
            "error": "Provider rejected the token exchange",
            "status": status.as_u16(),
        })))
        .with_status(400));
    }
    let access_token = payload.get("access_token").and_then(Value::as_str).unwrap_or("");
    if access_token.is_empty() {
        return Ok(Response::new(Json(
            json!({ "ok": false, "error": "Provider response missing access_token" }),
        ))
        .with_status(400));
    }
    let connection = provider_store::create(&json!({
        "provider": provider,
        "authType": "oauth",
        "name": format!("{provider} (oauth)"),
        "accessToken": access_token,
        "refreshToken": payload.get("refresh_token").cloned().unwrap_or(Value::Null),
        "expiresAt": payload.get("expires_in").and_then(Value::as_i64).map(|secs| (chrono::Utc::now() + chrono::Duration::seconds(secs)).to_rfc3339()),
    }))
    .await?;
    let mut out = connection;
    if let Some(map) = out.as_object_mut() {
        map.remove("accessToken");
        map.remove("refreshToken");
    }
    Ok(Response::new(Json(json!({ "ok": true, "connection": out }))).with_status(201))
}

async fn oauth_poll(provider: &str, body: &Value) -> laravel::Result<Response> {
    let state = body.get("state").and_then(Value::as_str).unwrap_or("");
    if state.is_empty() {
        return Ok(Response::new(Json(json!({ "ok": false, "error": "Missing state" }))).with_status(400));
    }
    let pending = kv::get("oauthStates", state).await?.is_some();
    Ok(Response::new(Json(json!({
        "provider": provider,
        "state": state,
        "status": if pending { "pending" } else { "unknown" },
    }))))
}

async fn oauth_refresh(provider: &str, body: &Value) -> laravel::Result<Response> {
    let connection_id = body
        .get("connectionId")
        .or_else(|| body.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let Some(connection) = provider_store::get(connection_id).await? else {
        return Ok(Response::new(Json(json!({ "ok": false, "error": "Connection not found" }))).with_status(404));
    };
    let refresh_token = connection.get("refreshToken").and_then(Value::as_str).unwrap_or("");
    if refresh_token.is_empty() {
        return Ok(
            Response::new(Json(json!({ "ok": false, "error": "Connection has no refresh token" }))).with_status(400),
        );
    }
    let config = resolve_provider_config(provider, body);
    if config.client_id.is_empty() {
        return Ok(Response::new(Json(json!({ "ok": false, "error": "Missing OAuth client id" }))).with_status(400));
    }
    if let Err(error) = validate_oauth_token_url(&config.token_url).await {
        return Ok(Response::new(Json(json!({ "ok": false, "error": error }))).with_status(400));
    }
    let response = match reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .unwrap_or_default()
        .post(&config.token_url)
        .form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", config.client_id.as_str()),
            ("client_secret", config.client_secret.as_str()),
        ])
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => {
            return Ok(Response::new(Json(
                json!({ "ok": false, "error": format!("Token refresh failed: {error}") }),
            ))
            .with_status(502));
        }
    };
    let status = response.status();
    let payload: Value = response.json().await.unwrap_or_else(|_| json!({}));
    let access_token = payload.get("access_token").and_then(Value::as_str).unwrap_or("");
    if !status.is_success() || access_token.is_empty() {
        return Ok(
            Response::new(Json(json!({ "ok": false, "error": "Provider rejected the refresh" }))).with_status(400),
        );
    }
    let mut update = json!({ "accessToken": access_token });
    if let Some(map) = update.as_object_mut() {
        if let Some(new_refresh) = payload.get("refresh_token").cloned() {
            map.insert("refreshToken".into(), new_refresh);
        }
        if let Some(secs) = payload.get("expires_in").and_then(Value::as_i64) {
            map.insert(
                "expiresAt".into(),
                json!((chrono::Utc::now() + chrono::Duration::seconds(secs)).to_rfc3339()),
            );
        }
    }
    let updated = provider_store::update(connection_id, &update).await?;
    let mut out = updated.unwrap_or_else(|| json!({}));
    if let Some(map) = out.as_object_mut() {
        map.remove("accessToken");
        map.remove("refreshToken");
    }
    Ok(Response::new(Json(json!({ "ok": true, "connection": out }))))
}

/// `GET /api/oauth/{provider}` — OAuth flow configuration status for a provider.
pub fn oauth_status_for(provider: &str) -> Value {
    let config = resolve_provider_config(provider, &json!({}));
    json!({
        "provider": provider,
        "configured": !config.client_id.is_empty(),
        "clientIdEnv": env_key(provider, "CLIENT_ID"),
        "clientSecretEnv": env_key(provider, "CLIENT_SECRET"),
        "authorizeUrlEnv": env_key(provider, "AUTHORIZE_URL"),
        "tokenUrlEnv": env_key(provider, "TOKEN_URL"),
    })
}

pub async fn oauth_status(Params(provider): Params<String>) -> laravel::Result<Json<Value>> {
    Ok(Json(oauth_status_for(&provider)))
}
