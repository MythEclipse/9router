//! HTTP handlers for all OAuth flows, proxies, device codes, and imports.

use laravel::http::Request;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::services::oauth::{
    self, canonical_oauth_id, oauth_status_for, providers, proxy, save_connection, strip_connection_secrets,
};
use crate::services::storage::{kv, now_iso, providers as provider_store};

pub async fn status(Params(provider): Params<String>) -> laravel::Result<Json<Value>> {
    Ok(Json(oauth_status_for(&provider)))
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

fn validate_redirect_uri(uri: &str) -> Result<(), String> {
    let parsed = url::Url::parse(uri.trim()).map_err(|_| "Invalid redirectUri".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("redirectUri must use http:// or https://".to_string());
    }
    Ok(())
}

fn default_callback_url() -> String {
    let base = std::env::var("APP_URL")
        .ok()
        .map(|s| s.trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            let port = std::env::var("PORT").unwrap_or_else(|_| "20128".to_string());
            format!("http://127.0.0.1:{port}")
        });
    format!("{base}/callback")
}

fn query_map(request: &Request) -> std::collections::HashMap<String, String> {
    request
        .uri()
        .query()
        .map(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect()
        })
        .unwrap_or_default()
}

pub async fn xiaomi_login_start() -> Response {
    let (pub_b64, priv_bytes) = providers::generate_xiaomi_keypair();
    let state = uuid::Uuid::new_v4().to_string();
    let proxy_res = proxy::start_proxy("xiaomi-mimo", Some(state.clone()), None, None).await;
    if proxy_res.get("success").and_then(Value::as_bool) != Some(true) {
        return Response::new(Json(proxy_res)).with_status(500);
    }
    proxy::register_session(proxy::ProxySession {
        provider: "xiaomi-mimo".to_string(),
        state: state.clone(),
        code_verifier: None,
        redirect_uri: proxy_res.get("callbackUrl").and_then(Value::as_str).map(str::to_string),
        system_id: None,
        private_key_der: Some(priv_bytes),
        status: "pending".to_string(),
        error: None,
        result: None,
    });
    let cb = proxy_res.get("callbackUrl").and_then(Value::as_str).unwrap_or("");
    let auth_url = format!(
        "https://platform.xiaomimimo.com/authorize?pk={}&redirect_uri={}&kn=mimocode&key_name=9router",
        oauth::urlencode(&pub_b64),
        oauth::urlencode(cb),
    );
    Response::new(Json(json!({
        "state": state,
        "authUrl": auth_url,
        "authorizeUrl": auth_url,
        "redirectUri": cb,
        "port": proxy_res.get("port"),
    })))
}

pub async fn xiaomi_login_status(request: Request) -> Json<Value> {
    let q = query_map(&request);
    let state = q.get("state").map(String::as_str).unwrap_or("");
    Json(proxy::session_status(state))
}

/// `GET /api/oauth/{provider}/{action}`
pub async fn get_action(
    Params((provider, action)): Params<(String, String)>,
    request: Request,
) -> laravel::Result<Response> {
    let q = query_map(&request);
    match action.as_str() {
        "authorize" => {
            let redirect_uri = q
                .get("redirect_uri")
                .cloned()
                .unwrap_or_else(default_callback_url);
            let meta = Value::Object(q.into_iter().map(|(k, v)| (k, Value::String(v))).collect());
            match providers::generate_auth_data(&provider, &redirect_uri, &meta).await {
                Ok(data) => Ok(Response::new(Json(data))),
                Err(err) => Ok(Response::new(Json(json!({ "ok": false, "error": err }))).with_status(400)),
            }
        }
        "device-code" => {
            let opts = Value::Object(q.into_iter().map(|(k, v)| (k, Value::String(v))).collect());
            match providers::request_device_code(&provider, &opts).await {
                Ok(data) => Ok(Response::new(Json(data))),
                Err(err) => Ok(Response::new(Json(json!({ "ok": false, "error": err }))).with_status(400)),
            }
        }
        "start-proxy" => {
            let state = q.get("state").cloned();
            let verifier = q.get("code_verifier").cloned();
            let redirect = q.get("redirect_uri").cloned();
            let res = proxy::start_proxy(&provider, state, verifier, redirect).await;
            Ok(Response::new(Json(res)))
        }
        "poll-status" => {
            let state = q.get("state").map(String::as_str).unwrap_or("");
            Ok(Response::new(Json(proxy::session_status(state))))
        }
        "stop-proxy" => Ok(Response::new(Json(proxy::stop_proxy(&provider)))),
        "ide-status" => Ok(Response::new(Json(json!({ "installed": false, "path": null })))),
        "auto-import" => Ok(Response::new(Json(json!({ "found": false, "email": null })))),
        "social-authorize" => {
            let social = q.get("provider").map(String::as_str).unwrap_or("google");
            let redirect_uri = q
                .get("redirect_uri")
                .cloned()
                .unwrap_or_else(default_callback_url);
            let pkce = oauth::generate_pkce(32);
            let auth_url = format!(
                "https://prod.us-east-1.auth.desktop.kiro.dev/login?idp={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&state={}",
                oauth::urlencode(social),
                oauth::urlencode(&redirect_uri),
                oauth::urlencode(&pkce.code_challenge),
                oauth::urlencode(&pkce.state),
            );
            Ok(Response::new(Json(json!({
                "authUrl": auth_url,
                "authorizeUrl": auth_url,
                "state": pkce.state,
                "codeVerifier": pkce.code_verifier,
                "redirectUri": redirect_uri,
            }))))
        }
        "lease-status" => Ok(Response::new(Json(json!({ "available": false })))),
        _ => Ok(Response::new(Json(json!({
            "ok": false,
            "provider": provider,
            "action": action,
            "error": "Unsupported GET OAuth action",
        })))
        .with_status(400)),
    }
}

/// `POST /api/oauth/{provider}/{action}`
pub async fn post_action(
    Params((provider, action)): Params<(String, String)>,
    request: Request,
) -> laravel::Result<Response> {
    let body: Value = request.parse::<Value>().unwrap_or_else(|_| json!({}));

    let is_import = matches!(
        action.as_str(),
        "import" | "import-token" | "import-cli-proxy" | "api-key" | "pat" | "cookie" | "auto-import" | "bulk-import"
    );
    if is_import {
        let auth_type = if body.get("apiKey").and_then(Value::as_str).is_some()
            && body.get("accessToken").and_then(Value::as_str).is_none()
        {
            "apikey"
        } else {
            "oauth"
        };
        let mut payload = body.clone();
        if let Some(map) = payload.as_object_mut() {
            map.insert("provider".into(), json!(provider));
            map.entry("authType").or_insert_with(|| json!(auth_type));
            map.entry("name")
                .or_insert_with(|| json!(format!("{provider} ({action})")));
        }
        match save_connection(&provider, auth_type, payload).await {
            Ok(conn) => return Ok(Response::new(Json(json!({ "ok": true, "connection": conn }))).with_status(201)),
            Err(err) => {
                return Ok(Response::new(Json(json!({ "ok": false, "error": err.to_string() }))).with_status(400));
            }
        }
    }

    match action.as_str() {
        "authorize" | "start" | "login" => {
            let default_cb = default_callback_url();
            let redirect_uri = body
                .get("redirectUri")
                .or_else(|| body.get("redirect_uri"))
                .and_then(Value::as_str)
                .unwrap_or(&default_cb);
            if let Err(err) = validate_redirect_uri(redirect_uri) {
                return Ok(Response::new(Json(json!({ "ok": false, "error": err }))).with_status(400));
            }
            if let Some(tok_url) = body.get("tokenUrl").and_then(Value::as_str).filter(|s| !s.is_empty())
                && let Err(err) = validate_oauth_token_url(tok_url).await
            {
                return Ok(Response::new(Json(json!({ "ok": false, "error": err }))).with_status(400));
            }
            match providers::generate_auth_data(&provider, redirect_uri, &body).await {
                Ok(data) => {
                    let state = data.get("state").and_then(Value::as_str).unwrap_or("").to_string();
                    let record = json!({
                        "provider": provider,
                        "redirectUri": redirect_uri,
                        "clientId": body.get("clientId").cloned().unwrap_or_else(|| json!(oauth::resolve_client_id(&provider).unwrap_or_default())),
                        "clientSecret": body.get("clientSecret").cloned().unwrap_or_else(|| json!(oauth::resolve_client_secret(&provider))),
                        "tokenUrl": body.get("tokenUrl").cloned().unwrap_or(Value::Null),
                        "codeVerifier": data.get("codeVerifier"),
                        "createdAt": now_iso(),
                    });
                    kv::put("oauthStates", &state, &record).await?;
                    Ok(Response::new(Json(data)))
                }
                Err(err) => Ok(Response::new(Json(json!({ "ok": false, "error": err }))).with_status(400)),
            }
        }
        "register-session" => {
            let state = body.get("state").and_then(Value::as_str).unwrap_or("").to_string();
            if state.is_empty() {
                return Ok(Response::new(Json(json!({ "success": false, "error": "Missing state" }))).with_status(400));
            }
            proxy::register_session(proxy::ProxySession {
                provider: provider.clone(),
                state,
                code_verifier: body.get("codeVerifier").and_then(Value::as_str).map(str::to_string),
                redirect_uri: body.get("redirectUri").and_then(Value::as_str).map(str::to_string),
                system_id: body.get("systemId").and_then(Value::as_str).map(str::to_string),
                private_key_der: None,
                status: "pending".to_string(),
                error: None,
                result: None,
            });
            Ok(Response::new(Json(json!({ "success": true }))))
        }
        "exchange" | "callback" | "social-exchange" => {
            let code = body.get("code").and_then(Value::as_str).unwrap_or("");
            let state = body.get("state").and_then(Value::as_str).unwrap_or("");
            if code.is_empty() {
                return Ok(
                    Response::new(Json(json!({ "ok": false, "error": "Missing authorization code" }))).with_status(400),
                );
            }
            let stored = if state.is_empty() {
                None
            } else {
                kv::get("oauthStates", state).await?
            };
            if stored.is_none() {
                return Ok(
                    Response::new(Json(json!({ "ok": false, "error": "Unknown or expired OAuth state" })))
                        .with_status(400),
                );
            }
            if !state.is_empty() {
                let _ = kv::delete("oauthStates", state).await;
            }
            let redirect_uri = body.get("redirectUri").and_then(Value::as_str).or_else(|| {
                stored
                    .as_ref()
                    .and_then(|s| s.get("redirectUri"))
                    .and_then(Value::as_str)
            });
            let code_verifier = body.get("codeVerifier").and_then(Value::as_str).or_else(|| {
                stored
                    .as_ref()
                    .and_then(|s| s.get("codeVerifier"))
                    .and_then(Value::as_str)
            });
            let mut meta = body.get("meta").cloned().unwrap_or_else(|| json!({}));
            if let Some(s) = stored.as_ref()
                && let Some(m) = meta.as_object_mut()
            {
                for k in ["tokenUrl", "clientId", "clientSecret"] {
                    if let Some(v) = s.get(k)
                        && !v.is_null()
                    {
                        m.entry(k).or_insert_with(|| v.clone());
                    }
                }
            }
            // If a custom tokenUrl was provided in `stored` (e.g. test mock), use direct token exchange.
            let token_res = if let Some(custom_token_url) =
                meta.get("tokenUrl").and_then(Value::as_str).filter(|s| !s.is_empty())
            {
                if let Err(err) = validate_oauth_token_url(custom_token_url).await {
                    return Ok(Response::new(Json(json!({ "ok": false, "error": err }))).with_status(400));
                }
                let cid = meta.get("clientId").and_then(Value::as_str).unwrap_or("");
                let csec = meta.get("clientSecret").and_then(Value::as_str).unwrap_or("");
                let resp = reqwest::Client::new()
                    .post(custom_token_url)
                    .form(&[
                        ("grant_type", "authorization_code"),
                        ("code", code),
                        ("redirect_uri", redirect_uri.unwrap_or("")),
                        ("client_id", cid),
                        ("client_secret", csec),
                    ])
                    .send()
                    .await;
                match resp {
                    Ok(r) if r.status().is_success() => {
                        let p: Value = r.json().await.unwrap_or_else(|_| json!({}));
                        match p.get("access_token").and_then(Value::as_str) {
                            Some(tok) if !tok.is_empty() => Ok(json!({
                                "accessToken": tok,
                                "refreshToken": p.get("refresh_token"),
                                "expiresIn": p.get("expires_in"),
                            })),
                            _ => Err("Provider response missing access_token".to_string()),
                        }
                    }
                    Ok(_) => Err("Provider rejected the token exchange".to_string()),
                    Err(e) => Err(format!("Token exchange failed: {e}")),
                }
            } else {
                providers::exchange_tokens(&provider, code, redirect_uri, code_verifier, Some(state), &meta).await
            };

            match token_res {
                Ok(tokens) => {
                    let auth_type = if canonical_oauth_id(&provider) == "windsurf" {
                        "api_key"
                    } else {
                        "oauth"
                    };
                    let conn = save_connection(&provider, auth_type, tokens).await?;
                    Ok(Response::new(Json(json!({ "ok": true, "connection": conn }))).with_status(201))
                }
                Err(err) => Ok(Response::new(Json(json!({ "ok": false, "error": err }))).with_status(400)),
            }
        }
        "manual-code" => {
            let code = body.get("code").and_then(Value::as_str).unwrap_or("");
            let state = body.get("state").and_then(Value::as_str).unwrap_or("");
            let Some(session) = proxy::get_session(state) else {
                return Ok(
                    Response::new(Json(json!({ "ok": false, "error": "OAuth session not found" }))).with_status(400),
                );
            };
            match providers::exchange_tokens(
                &provider,
                code,
                session.redirect_uri.as_deref(),
                session.code_verifier.as_deref(),
                Some(state),
                &json!({}),
            )
            .await
            {
                Ok(tokens) => {
                    let conn = save_connection(&provider, "oauth", tokens).await?;
                    proxy::clear_session(state);
                    proxy::stop_proxy(&provider);
                    Ok(Response::new(Json(json!({ "ok": true, "connection": conn }))).with_status(201))
                }
                Err(err) => {
                    proxy::clear_session(state);
                    proxy::stop_proxy(&provider);
                    Ok(Response::new(Json(json!({ "ok": false, "error": err }))).with_status(400))
                }
            }
        }
        "poll" | "status" => {
            // Back-compat with `tests/oauth_flow.rs`: state-based polling when no deviceCode is provided.
            if let Some(device_code) = body.get("deviceCode").and_then(Value::as_str)
                && !device_code.is_empty()
            {
                let verifier = body.get("codeVerifier").and_then(Value::as_str);
                let extra = body.get("extraData").cloned().unwrap_or_else(|| json!({}));
                let res = providers::poll_device_token(&provider, device_code, verifier, &extra).await;
                if res.get("success").and_then(Value::as_bool) == Some(true)
                    && let Some(tokens) = res.get("tokens").cloned()
                {
                    let conn = save_connection(&provider, "oauth", tokens).await?;
                    return Ok(Response::new(Json(json!({ "success": true, "connection": conn }))));
                }
                return Ok(Response::new(Json(res)));
            }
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
        "refresh" => {
            let connection_id = body
                .get("connectionId")
                .or_else(|| body.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let Some(connection) = provider_store::get(connection_id).await? else {
                return Ok(
                    Response::new(Json(json!({ "ok": false, "error": "Connection not found" }))).with_status(404),
                );
            };
            // Custom tokenUrl override (validated for HTTPS + public IP outside testing).
            if let Some(custom_token_url) = body.get("tokenUrl").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                if let Err(err) = validate_oauth_token_url(custom_token_url).await {
                    return Ok(Response::new(Json(json!({ "ok": false, "error": err }))).with_status(400));
                }
                let refresh_token = connection.get("refreshToken").and_then(Value::as_str).unwrap_or("");
                if refresh_token.is_empty() {
                    return Ok(
                        Response::new(Json(json!({ "ok": false, "error": "Connection has no refresh token" })))
                            .with_status(400),
                    );
                }
                let cid = body.get("clientId").and_then(Value::as_str).unwrap_or("");
                let csec = body.get("clientSecret").and_then(Value::as_str).unwrap_or("");
                let resp = reqwest::Client::new()
                    .post(custom_token_url)
                    .form(&[
                        ("grant_type", "refresh_token"),
                        ("refresh_token", refresh_token),
                        ("client_id", cid),
                        ("client_secret", csec),
                    ])
                    .send()
                    .await;
                match resp {
                    Ok(r) if r.status().is_success() => {
                        let p: Value = r.json().await.unwrap_or_else(|_| json!({}));
                        let access = p.get("access_token").and_then(Value::as_str).unwrap_or("");
                        if access.is_empty() {
                            return Ok(Response::new(Json(
                                json!({ "ok": false, "error": "Provider rejected the refresh" }),
                            ))
                            .with_status(400));
                        }
                        let mut patch = json!({ "accessToken": access });
                        if let Some(m) = patch.as_object_mut() {
                            if let Some(rt) = p.get("refresh_token") {
                                m.insert("refreshToken".into(), rt.clone());
                            }
                            if let Some(secs) = p.get("expires_in").and_then(Value::as_i64) {
                                m.insert(
                                    "expiresAt".into(),
                                    json!((chrono::Utc::now() + chrono::Duration::seconds(secs)).to_rfc3339()),
                                );
                            }
                        }
                        let updated = provider_store::update(connection_id, &patch)
                            .await?
                            .unwrap_or_else(|| json!({}));
                        return Ok(Response::new(Json(
                            json!({ "ok": true, "connection": strip_connection_secrets(updated) }),
                        )));
                    }
                    _ => {
                        return Ok(Response::new(Json(
                            json!({ "ok": false, "error": "Provider rejected the refresh" }),
                        ))
                        .with_status(400));
                    }
                }
            }
            let entry = oauth::registry_entry(&provider);
            match crate::services::gateway::oauth_refresh::refresh_if_needed(&provider, entry, &connection, true, None)
                .await
            {
                Some(updated) => Ok(Response::new(Json(
                    json!({ "ok": true, "connection": strip_connection_secrets(updated) }),
                ))),
                None => {
                    Ok(Response::new(Json(json!({ "ok": false, "error": "Token refresh failed" }))).with_status(400))
                }
            }
        }
        "lease-connect" => Ok(Response::new(Json(
            json!({ "ok": false, "error": "Desktop lease not available on this host" }),
        ))
        .with_status(404)),
        _ => Ok(Response::new(Json(json!({
            "ok": false,
            "provider": provider,
            "action": action,
            "message": "Unsupported OAuth action.",
        })))
        .with_status(400)),
    }
}

/// Self-contained OAuth callback page that relays query parameters back to the opener window.
pub async fn callback_page() -> laravel::view::Html {
    laravel::view::Html::raw(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>OAuth Callback · 9Router</title>
<style>
  body { margin: 0; font-family: system-ui, -apple-system, sans-serif; background: #0f1115; color: #f4f4f5; display: flex; min-height: 100vh; align-items: center; justify-content: center; }
  .card { max-width: 440px; padding: 32px; border-radius: 14px; border: 1px solid #27272a; background: #18181b; text-align: center; }
  h1 { margin: 0 0 8px; font-size: 20px; }
  p { margin: 0; color: #a1a1aa; font-size: 14px; line-height: 1.5; }
  code { display: block; margin-top: 16px; padding: 12px; border-radius: 8px; background: #09090b; border: 1px solid #27272a; font-size: 12px; word-break: break-all; text-align: left; }
</style>
</head>
<body>
<div class="card">
  <h1 id="title">Processing...</h1>
  <p id="message">Please wait while we complete authorization.</p>
  <code id="url" style="display:none"></code>
</div>
<script>
(function () {
  var params = new URLSearchParams(window.location.search);
  var data = {
    code: params.get('code'),
    token: params.get('token'),
    state: params.get('state'),
    error: params.get('error'),
    errorDescription: params.get('error_description'),
    fullUrl: window.location.href
  };
  if (window.opener) {
    try { window.opener.postMessage({ type: 'oauth_callback', data: data }, window.location.origin); } catch (_) {}
  }
  try {
    var ch = new BroadcastChannel('oauth_callback');
    ch.postMessage(data);
    ch.close();
  } catch (_) {}
  try {
    localStorage.setItem('oauth_callback', JSON.stringify(Object.assign({}, data, { timestamp: Date.now() })));
  } catch (_) {}
  var title = document.getElementById('title');
  var message = document.getElementById('message');
  if (!(data.code || data.token || data.error)) {
    title.textContent = 'Copy This URL';
    message.textContent = 'Copy the URL below and paste it into 9Router.';
    var urlEl = document.getElementById('url');
    urlEl.textContent = window.location.href;
    urlEl.style.display = 'block';
    return;
  }
  title.textContent = data.error ? 'Authorization Failed' : 'Authorization Successful';
  message.textContent = data.error ? (data.errorDescription || data.error) : 'You can close this window now.';
  setTimeout(function () { window.close(); }, 1500);
})();
</script>
</body>
</html>"#,
    )
}
