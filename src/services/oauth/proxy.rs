//! In-process loopback OAuth callback proxies for fixed-port (`codex`, `xai`)
//! and dynamic-port (`trae`, `windsurf`, `zed`, `xiaomi-mimo`) providers.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use axum::Router;
use axum::extract::Query;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse};
use axum::routing::get;
use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::services::oauth::{providers, save_connection};

const SUCCESS_HTML: &str = r#"<!DOCTYPE html>
<html>
<head>
  <meta charset="utf-8">
  <title>Authentication Successful</title>
  <style>
    body { font-family: system-ui; display: flex; justify-content: center; align-items: center; height: 100vh; margin: 0; background: #0f1115; color: #f3f4f6; }
    .container { text-align: center; padding: 2rem; background: #181b22; border: 1px solid #2b303a; border-radius: 12px; box-shadow: 0 8px 32px rgba(0,0,0,0.4); }
    .success { color: #22c55e; font-size: 3rem; }
    h1 { margin: 0.75rem 0; font-size: 1.25rem; }
    p { color: #9ca3af; font-size: 0.9rem; }
  </style>
</head>
<body>
  <div class="container">
    <div class="success">&#10003;</div>
    <h1>Authentication Successful</h1>
    <p id="message">Closing in <span id="countdown">3</span> seconds...</p>
  </div>
  <script>
    let count = 3;
    const countdown = document.getElementById("countdown");
    const message = document.getElementById("message");
    const timer = setInterval(() => {
      count--;
      countdown.textContent = count;
      if (count <= 0) {
        clearInterval(timer);
        window.close();
        setTimeout(() => { message.textContent = "Please close this tab manually."; }, 500);
      }
    }, 1000);
  </script>
</body>
</html>"#;

/// Reject cross-site fetches from non-loopback origins to block login-CSRF.
fn is_loopback_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get("origin").and_then(|v| v.to_str().ok()) else {
        return true;
    };
    let rest = origin.strip_prefix("http://").unwrap_or("");
    if rest.is_empty() {
        return false;
    }
    let host_part = rest.split('/').next().unwrap_or("");
    host_part == "127.0.0.1"
        || host_part == "localhost"
        || host_part
            .strip_prefix("127.0.0.1:")
            .is_some_and(|p| p.chars().all(|c| c.is_ascii_digit()))
        || host_part
            .strip_prefix("localhost:")
            .is_some_and(|p| p.chars().all(|c| c.is_ascii_digit()))
}

#[derive(Debug, Clone)]
pub struct ProxySession {
    pub provider: String,
    pub state: String,
    pub code_verifier: Option<String>,
    pub redirect_uri: Option<String>,
    pub system_id: Option<String>,
    pub private_key_der: Option<Vec<u8>>,
    pub status: String, // "pending" | "done" | "error"
    pub error: Option<String>,
    pub result: Option<Value>,
}

struct RunningProxy {
    port: u16,
    callback_url: String,
    shutdown: Option<oneshot::Sender<()>>,
}

const SESSION_TTL_SECS: u64 = 600;
const MAX_PENDING_SESSIONS: usize = 128;

#[derive(Default)]
struct ProxyState {
    proxies: HashMap<String, RunningProxy>,
    sessions: HashMap<String, ProxySession>,
    session_times: HashMap<String, std::time::Instant>,
}

fn evict_expired(guard: &mut ProxyState) {
    let now = std::time::Instant::now();
    let ttl = std::time::Duration::from_secs(SESSION_TTL_SECS);
    let expired: Vec<String> = guard
        .session_times
        .iter()
        .filter(|(_, ts)| now.duration_since(**ts) > ttl)
        .map(|(k, _)| k.clone())
        .collect();
    for key in expired {
        guard.session_times.remove(&key);
        guard.sessions.remove(&key);
    }
    if guard.sessions.len() >= MAX_PENDING_SESSIONS
        && let Some(oldest_key) = guard
            .session_times
            .iter()
            .min_by_key(|(_, ts)| **ts)
            .map(|(k, _)| k.clone())
    {
        guard.session_times.remove(&oldest_key);
        guard.sessions.remove(&oldest_key);
    }
}

fn state() -> &'static Mutex<ProxyState> {
    static STATE: OnceLock<Mutex<ProxyState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(ProxyState::default()))
}

fn fixed_port_and_path(provider: &str) -> (u16, &'static str) {
    match provider {
        "codex" => (1455, "/auth/callback"),
        "xai" => (56121, "/callback"),
        "trae" => (0, "/callback"),
        "windsurf" => (0, "/windsurf-auth-callback"),
        "zed" => (0, "/"),
        "xiaomi-mimo" => (0, "/"),
        _ => (0, "/callback"),
    }
}

pub fn register_session(session: ProxySession) {
    let mut guard = state().lock().unwrap_or_else(|e| e.into_inner());
    evict_expired(&mut guard);
    guard
        .session_times
        .insert(session.state.clone(), std::time::Instant::now());
    guard.sessions.insert(session.state.clone(), session);
}

pub fn get_session(state_id: &str) -> Option<ProxySession> {
    let mut guard = state().lock().unwrap_or_else(|e| e.into_inner());
    evict_expired(&mut guard);
    guard.sessions.get(state_id).cloned()
}

pub fn clear_session(state_id: &str) {
    let mut guard = state().lock().unwrap_or_else(|e| e.into_inner());
    guard.session_times.remove(state_id);
    guard.sessions.remove(state_id);
}

pub fn session_status(state_id: &str) -> Value {
    match get_session(state_id) {
        Some(session) => json!({
            "status": session.status,
            "error": session.error,
            "result": session.result,
        }),
        None => json!({ "status": "unknown" }),
    }
}

pub fn stop_proxy(provider: &str) -> Value {
    let mut guard = state().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(mut running) = guard.proxies.remove(provider)
        && let Some(tx) = running.shutdown.take()
    {
        let _ = tx.send(());
    }
    json!({ "success": true })
}

pub async fn start_proxy(
    provider: &str,
    session_state: Option<String>,
    code_verifier: Option<String>,
    redirect_uri: Option<String>,
) -> Value {
    let (fixed_port, callback_path) = fixed_port_and_path(provider);

    // Check if already running for this provider
    {
        let guard = state().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.proxies.get(provider) {
            let port = existing.port;
            let callback_url = existing.callback_url.clone();
            drop(guard);
            if let Some(st) = session_state {
                register_session(ProxySession {
                    provider: provider.to_string(),
                    state: st,
                    code_verifier,
                    redirect_uri: redirect_uri.or_else(|| Some(callback_url.clone())),
                    system_id: None,
                    private_key_der: None,
                    status: "pending".to_string(),
                    error: None,
                    result: None,
                });
            }
            return json!({
                "success": true,
                "port": port,
                "callbackUrl": callback_url,
                "serverSide": matches!(provider, "codex" | "xai"),
            });
        }
    }

    let bind_addr = format!("127.0.0.1:{fixed_port}");
    let listener = match tokio::net::TcpListener::bind(&bind_addr).await {
        Ok(listener) => listener,
        Err(err) => {
            return json!({
                "success": false,
                "reason": "port_busy",
                "error": format!("Failed to bind {bind_addr}: {err}"),
            });
        }
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(fixed_port);
    let callback_url = format!("http://127.0.0.1:{port}{callback_path}");

    if let Some(st) = session_state {
        register_session(ProxySession {
            provider: provider.to_string(),
            state: st,
            code_verifier,
            redirect_uri: redirect_uri.or_else(|| Some(callback_url.clone())),
            system_id: None,
            private_key_der: None,
            status: "pending".to_string(),
            error: None,
            result: None,
        });
    }

    let provider_owned = provider.to_string();
    let cb_path = callback_path.to_string();
    let (tx, rx) = oneshot::channel::<()>();

    let handler = {
        let provider_owned = provider_owned.clone();
        move |headers: HeaderMap, Query(params): Query<HashMap<String, String>>| {
            let provider_owned = provider_owned.clone();
            async move {
                if !is_loopback_origin(&headers) {
                    return (StatusCode::FORBIDDEN, Html("Forbidden origin".to_string())).into_response();
                }
                let st = params.get("state").cloned().unwrap_or_default();
                let code = params
                    .get("code")
                    .or_else(|| params.get("access_token"))
                    .or_else(|| params.get("u"))
                    .cloned()
                    .unwrap_or_default();
                if let Some(err) = params.get("error") {
                    update_session(&st, "error", Some(err.clone()), None);
                    return (StatusCode::OK, Html(SUCCESS_HTML.to_string())).into_response();
                }
                if !code.is_empty() || !st.is_empty() {
                    let prov = provider_owned.clone();
                    let query_params = params.clone();
                    laravel::task::spawn(async move {
                        handle_callback(&prov, &st, &code, &query_params).await;
                    });
                }
                (StatusCode::OK, Html(SUCCESS_HTML.to_string())).into_response()
            }
        }
    };

    let router = Router::new().route(&cb_path, get(handler));

    laravel::task::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move {
                let _ = rx.await;
            })
            .await;
    });

    let mut guard = state().lock().unwrap_or_else(|e| e.into_inner());
    guard.proxies.insert(
        provider_owned,
        RunningProxy {
            port,
            callback_url: callback_url.clone(),
            shutdown: Some(tx),
        },
    );

    json!({
        "success": true,
        "port": port,
        "callbackUrl": callback_url,
        "serverSide": matches!(provider, "codex" | "xai"),
    })
}

fn update_session(state_id: &str, status: &str, error: Option<String>, result: Option<Value>) {
    if state_id.is_empty() {
        return;
    }
    let mut guard = state().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(session) = guard.sessions.get_mut(state_id) {
        session.status = status.to_string();
        session.error = error;
        session.result = result;
    }
}

async fn handle_callback(provider: &str, state_id: &str, code: &str, params: &HashMap<String, String>) {
    let session = if !state_id.is_empty() {
        get_session(state_id)
    } else if matches!(provider, "zed" | "xiaomi-mimo") {
        let mut guard = state().lock().unwrap_or_else(|e| e.into_inner());
        evict_expired(&mut guard);
        let pending: Vec<ProxySession> = guard
            .sessions
            .values()
            .filter(|s| s.provider == provider && s.status == "pending")
            .cloned()
            .collect();
        if pending.len() == 1 {
            pending.into_iter().next()
        } else {
            None
        }
    } else {
        None
    };

    let Some(session) = session else {
        return;
    };

    if provider == "xiaomi-mimo" {
        if let Some(u) = params.get("u")
            && let Some(priv_bytes) = session.private_key_der.as_deref()
        {
            match providers::decrypt_xiaomi_callback(priv_bytes, u) {
                Ok(result) => {
                    update_session(&session.state, "done", None, Some(result));
                }
                Err(err) => {
                    update_session(&session.state, "error", Some(err), None);
                }
            }
        }
        return;
    }

    let raw_code = if provider == "zed" {
        let qs = params
            .iter()
            .map(|(k, v)| format!("{k}={}", crate::services::oauth::urlencode(v)))
            .collect::<Vec<_>>()
            .join("&");
        format!("http://127.0.0.1/?{qs}")
    } else {
        code.to_string()
    };

    let meta = json!({
        "systemId": session.system_id,
    });
    match providers::exchange_tokens(
        provider,
        &raw_code,
        session.redirect_uri.as_deref(),
        session.code_verifier.as_deref(),
        Some(&session.state),
        &meta,
    )
    .await
    {
        Ok(token_data) => {
            let auth_type = if provider == "windsurf" { "api_key" } else { "oauth" };
            match save_connection(provider, auth_type, token_data).await {
                Ok(conn) => update_session(&session.state, "done", None, Some(conn)),
                Err(err) => update_session(&session.state, "error", Some(err.to_string()), None),
            }
        }
        Err(err) => {
            update_session(&session.state, "error", Some(err), None);
        }
    }
}
