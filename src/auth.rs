use std::sync::OnceLock;

use base64::Engine;
use hmac::{Hmac, Mac};
use sha2::Sha256;

use crate::services::storage::settings;

type HmacSha256 = Hmac<Sha256>;

const DEFAULT_PASSWORD: &str = "123456";
const SESSION_MAX_AGE_SEC: i64 = 24 * 60 * 60;

static SECRET: OnceLock<Vec<u8>> = OnceLock::new();

fn secret() -> &'static [u8] {
    SECRET.get_or_init(|| {
        if let Ok(secret) = std::env::var("JWT_SECRET")
            && !secret.trim().is_empty()
        {
            return secret.into_bytes();
        }
        let dir = crate::services::storage::data_dir();
        let file = dir.join("jwt-secret");
        if let Ok(existing) = std::fs::read_to_string(&file) {
            let trimmed = existing.trim();
            if !trimmed.is_empty() {
                return trimmed.as_bytes().to_vec();
            }
        }
        let generated = uuid::Uuid::new_v4().simple().to_string() + &uuid::Uuid::new_v4().simple().to_string();
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(&file, &generated);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600));
        }
        generated.into_bytes()
    })
}

fn b64(data: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(data)
}

fn decode_b64(data: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(data).ok()
}

fn sign(data: &[u8]) -> String {
    let mut mac = HmacSha256::new_from_slice(secret()).expect("hmac accepts any key length");
    mac.update(data);
    b64(&mac.finalize().into_bytes())
}

fn session_max_age_sec() -> i64 {
    std::env::var("SESSION_MAX_AGE_SEC")
        .ok()
        .and_then(|s| s.trim().parse::<i64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(SESSION_MAX_AGE_SEC)
}

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Issue a dashboard session token carrying the same claims as the legacy Node
/// implementation (`authenticated`, `userId`, plus the role/key id).
pub fn create_token(claims: &serde_json::Value) -> String {
    let header = b64(br#"{"alg":"HS256","typ":"JWT"}"#);
    let mut payload = serde_json::Map::new();
    payload.insert("authenticated".into(), serde_json::Value::Bool(true));
    payload.insert("userId".into(), serde_json::Value::String("dashboard".into()));
    payload.insert("iat".into(), serde_json::Value::from(now_secs()));
    payload.insert(
        "exp".into(),
        serde_json::Value::from(now_secs() + session_max_age_sec()),
    );
    if let Some(object) = claims.as_object() {
        for (key, value) in object {
            payload.insert(key.clone(), value.clone());
        }
    }
    let payload = b64(&serde_json::to_vec(&serde_json::Value::Object(payload)).unwrap_or_default());
    let signing_input = format!("{header}.{payload}");
    let signature = sign(signing_input.as_bytes());
    format!("{signing_input}.{signature}")
}

/// Verify a token's signature, expiry and identity. Returns the decoded claims.
pub fn verify_token(token: &str) -> Option<serde_json::Value> {
    let mut parts = token.split('.');
    let header = parts.next()?;
    let payload = parts.next()?;
    let signature = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let expected = sign(format!("{header}.{payload}").as_bytes());
    if !constant_time_eq(expected.as_bytes(), signature.as_bytes()) {
        return None;
    }
    let bytes = decode_b64(payload)?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    if value.get("authenticated").and_then(serde_json::Value::as_bool) != Some(true) {
        return None;
    }
    let exp = value.get("exp").and_then(serde_json::Value::as_i64)?;
    if exp <= now_secs() {
        return None;
    }
    Some(value)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Extract the `auth_token` cookie from a raw Cookie header.
pub fn token_from_cookie_header(cookie: Option<&str>) -> Option<String> {
    let header = cookie?;
    for part in header.split(';') {
        let trimmed = part.trim();
        if let Some(value) = trimmed.strip_prefix("auth_token=")
            && !value.is_empty()
        {
            return Some(value.to_string());
        }
    }
    None
}

pub fn session_from_cookie_header(cookie: Option<&str>) -> Option<serde_json::Value> {
    let token = token_from_cookie_header(cookie)?;
    verify_token(&token)
}

fn cookie_secure_flag() -> &'static str {
    if matches!(std::env::var("COOKIE_SECURE").as_deref(), Ok("true") | Ok("1")) {
        return "; Secure";
    }
    if matches!(std::env::var("COOKIE_SECURE").as_deref(), Ok("false") | Ok("0")) {
        return "";
    }
    let is_prod = std::env::var("APP_ENV").as_deref() == Ok("production");
    let is_https = std::env::var("APP_URL")
        .map(|u| u.trim().to_ascii_lowercase().starts_with("https://"))
        .unwrap_or(false);
    if is_prod || is_https { "; Secure" } else { "" }
}

pub fn cookie_header(token: &str) -> String {
    let secure = cookie_secure_flag();
    let max_age = session_max_age_sec();
    format!("auth_token={token}; HttpOnly; Path=/; SameSite=Lax; Max-Age={max_age}{secure}")
}

pub fn clear_cookie_header() -> String {
    let secure = cookie_secure_flag();
    format!("auth_token=; HttpOnly; Path=/; SameSite=Lax; Max-Age=0{secure}")
}

/// Verify the dashboard password against the stored bcrypt hash, falling back to
/// `INITIAL_PASSWORD` (then the fork default outside production) when no password has been set.
pub async fn password_matches(password: &str) -> bool {
    if password.is_empty() {
        return false;
    }
    if let Ok(Some(hash)) = settings::password_hash().await
        && !hash.is_empty()
    {
        return laravel::hash::check(password, &hash).await;
    }
    let configured = std::env::var("INITIAL_PASSWORD")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let initial = match configured {
        Some(value) => value,
        None if std::env::var("APP_ENV").as_deref() == Ok("production") => {
            tracing::error!("Refusing default dashboard password in production; set INITIAL_PASSWORD or a stored hash");
            return false;
        }
        None => DEFAULT_PASSWORD.to_string(),
    };
    constant_time_eq(password.as_bytes(), initial.as_bytes())
}

pub fn dashboard_enabled() -> bool {
    !matches!(std::env::var("REQUIRE_LOGIN").as_deref(), Ok("false") | Ok("0"))
}

pub async fn login_required() -> bool {
    if let Ok(stored) = settings::read().await
        && let Some(require_login) = stored.get("requireLogin").and_then(serde_json::Value::as_bool)
    {
        return require_login;
    }
    dashboard_enabled()
}

/// Resolve the caller's IP address using the framework's trusted-proxy middleware.
/// Untrusted `X-Real-IP` / `X-Forwarded-For` headers from non-loopback peers are ignored.
pub fn client_ip(request: &laravel::http::Request) -> String {
    let peer = request.ip();
    if peer.is_unspecified() {
        return "127.0.0.1".to_string();
    }
    if peer.is_loopback()
        && request.header("x-forwarded-for").is_none()
        && let Some(real_ip) = request
            .header("x-real-ip")
            .map(str::trim)
            .and_then(|value| value.parse::<std::net::IpAddr>().ok())
    {
        return real_ip.to_string();
    }
    peer.to_string()
}
