//! OAuth service for all supported providers.
//!
//! Covers PKCE authorization-code flows, device-code flows, local callback
//! proxies, RSA-2048/X25519 custom handshakes (Zed, Xiaomi MiMo), and local
//! credential / bulk imports.

pub mod providers;
pub mod proxy;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::services::gateway::providers as registry;
use crate::services::storage::providers as provider_store;

/// Canonical provider id for OAuth flows (`kimi-coding` -> `kimi`, `gemini-cli` -> `gemini`).
pub fn canonical_oauth_id(provider: &str) -> &str {
    match provider.trim() {
        "kimi-coding" => "kimi",
        "gemini-cli" => "gemini",
        other => other,
    }
}

/// Look up a provider's registry entry by id or alias.
pub fn registry_entry(provider: &str) -> Option<&'static Value> {
    registry::find(canonical_oauth_id(provider)).or_else(|| registry::find(provider))
}

/// Environment variable key for an OAuth override (e.g. `CODEX_OAUTH_CLIENT_ID`).
pub fn env_key(provider: &str, suffix: &str) -> String {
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

/// Read an env override if set and non-empty.
pub fn env_override(provider: &str, suffix: &str) -> Option<String> {
    std::env::var(env_key(provider, suffix))
        .ok()
        .filter(|v| !v.trim().is_empty())
}

/// Known OAuth flow type for each provider.
pub fn flow_type(provider: &str) -> &'static str {
    match canonical_oauth_id(provider) {
        "claude" | "codex" | "xai" | "gitlab" | "perchai" => "authorization_code_pkce",
        "antigravity" | "gemini" | "iflow" | "cline" | "clinepass" | "kimchi" | "trae" | "windsurf" | "zed"
        | "xiaomi-mimo" => "authorization_code",
        "github"
        | "kiro"
        | "kimi"
        | "kilocode"
        | "codebuddy-cn"
        | "codebuddy-intl"
        | "qoder"
        | "qoder-cn"
        | "grok-cli"
        | "muse"
        | "glm"
        | "minimax-code"
        | "minimax-code-global"
        | "nous" => "device_code",
        "cursor" => "import",
        _ => "authorization_code",
    }
}

/// Whether a provider has built-in OAuth support in 9router.
pub fn is_builtin_provider(provider: &str) -> bool {
    matches!(
        canonical_oauth_id(provider),
        "claude"
            | "codex"
            | "xai"
            | "gitlab"
            | "perchai"
            | "antigravity"
            | "gemini"
            | "iflow"
            | "cline"
            | "clinepass"
            | "kimchi"
            | "trae"
            | "windsurf"
            | "zed"
            | "xiaomi-mimo"
            | "github"
            | "kiro"
            | "kimi"
            | "kilocode"
            | "codebuddy-cn"
            | "codebuddy-intl"
            | "qoder"
            | "qoder-cn"
            | "grok-cli"
            | "muse"
            | "glm"
            | "minimax-code"
            | "minimax-code-global"
            | "nous"
            | "cursor"
    )
}

/// Resolved client_id from registry (`oauth.clientId` or `transport.clientId`) or env var.
pub fn resolve_client_id(provider: &str) -> Option<String> {
    if let Some(v) = env_override(provider, "CLIENT_ID") {
        return Some(v);
    }
    let entry = registry_entry(provider)?;
    entry
        .get("oauth")
        .and_then(|o| o.get("clientId"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            entry
                .get("transport")
                .and_then(|t| t.get("clientId"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
        .map(str::to_string)
}

/// Resolved client_secret from registry (`oauth.clientSecret` or `transport.clientSecret`) or env var.
pub fn resolve_client_secret(provider: &str) -> String {
    if let Some(v) = env_override(provider, "CLIENT_SECRET") {
        return v;
    }
    let Some(entry) = registry_entry(provider) else {
        return String::new();
    };
    entry
        .get("oauth")
        .and_then(|o| o.get("clientSecret"))
        .and_then(Value::as_str)
        .or_else(|| {
            entry
                .get("transport")
                .and_then(|t| t.get("clientSecret"))
                .and_then(Value::as_str)
        })
        .unwrap_or("")
        .to_string()
}

/// OAuth configuration status reported by `GET /api/oauth/{provider}` and `/oauth`.
pub fn oauth_status_for(provider: &str) -> Value {
    let client_id = resolve_client_id(provider);
    let configured = is_builtin_provider(provider) || client_id.is_some();
    json!({
        "provider": provider,
        "configured": configured,
        "flowType": flow_type(provider),
        "clientIdEnv": env_key(provider, "CLIENT_ID"),
        "clientSecretEnv": env_key(provider, "CLIENT_SECRET"),
        "authorizeUrlEnv": env_key(provider, "AUTHORIZE_URL"),
        "tokenUrlEnv": env_key(provider, "TOKEN_URL"),
    })
}

/// Generated PKCE material.
#[derive(Debug, Clone)]
pub struct PkcePair {
    pub code_verifier: String,
    pub code_challenge: String,
    pub state: String,
}

/// Generate a cryptographically random PKCE verifier, S256 challenge, and state token.
pub fn generate_pkce(verifier_bytes: usize) -> PkcePair {
    let len = verifier_bytes.clamp(32, 96);
    let mut buf = vec![0u8; len];
    rand::thread_rng().fill_bytes(&mut buf);
    let code_verifier = URL_SAFE_NO_PAD.encode(&buf);
    let digest = Sha256::digest(code_verifier.as_bytes());
    let code_challenge = URL_SAFE_NO_PAD.encode(digest);
    let mut state_buf = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut state_buf);
    let state = URL_SAFE_NO_PAD.encode(state_buf);
    PkcePair {
        code_verifier,
        code_challenge,
        state,
    }
}

/// Percent-encode a string for URL query parameters.
pub fn urlencode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (byte as char).to_string(),
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// Decode the payload segment of a JWT without signature verification.
pub fn decode_jwt_payload(token: &str) -> Option<Value> {
    let segment = token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(segment.trim_end_matches('=')).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Extract Codex/OpenAI account metadata (`email`, `chatgptAccountId`, `chatgptPlanType`) from a JWT.
pub fn extract_codex_account_info(id_token: Option<&str>, access_token: Option<&str>) -> Value {
    let id_claims = id_token.and_then(decode_jwt_payload);
    let access_claims = access_token.and_then(decode_jwt_payload);

    let email = id_claims
        .as_ref()
        .and_then(|c| c.get("email"))
        .and_then(Value::as_str)
        .or_else(|| {
            access_claims
                .as_ref()
                .and_then(|c| c.get("email"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            access_claims
                .as_ref()
                .and_then(|c| c.get("https://api.openai.com/profile"))
                .and_then(|p| p.get("email"))
                .and_then(Value::as_str)
        })
        .map(str::to_string);

    let auth_block = id_claims
        .as_ref()
        .and_then(|c| c.get("https://api.openai.com/auth"))
        .or_else(|| {
            access_claims
                .as_ref()
                .and_then(|c| c.get("https://api.openai.com/auth"))
        });

    let account_id = auth_block
        .and_then(|a| a.get("chatgpt_account_id"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let plan_type = auth_block
        .and_then(|a| a.get("chatgpt_plan_type"))
        .and_then(Value::as_str)
        .map(str::to_string);

    json!({
        "email": email,
        "chatgptAccountId": account_id,
        "chatgptPlanType": plan_type,
    })
}

/// Strip sensitive credential fields before returning a connection object to HTTP clients.
pub fn strip_connection_secrets(mut connection: Value) -> Value {
    if let Some(map) = connection.as_object_mut() {
        for key in ["apiKey", "accessToken", "refreshToken", "idToken", "password"] {
            map.remove(key);
        }
    }
    connection
}

/// Persist an OAuth (or api_key) connection and return the sanitized record.
pub async fn save_connection(provider: &str, auth_type: &str, mut token_data: Value) -> laravel::Result<Value> {
    if let Some(map) = token_data.as_object_mut() {
        map.insert("provider".into(), json!(provider));
        map.entry("authType").or_insert_with(|| json!(auth_type));
        map.entry("testStatus").or_insert_with(|| json!("active"));
        if !map.contains_key("name") {
            let label = map
                .get("email")
                .or_else(|| map.get("displayName"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("{provider} ({auth_type})"));
            map.insert("name".into(), json!(label));
        }
        if !map.contains_key("expiresAt")
            && let Some(secs) = map.get("expiresIn").and_then(Value::as_i64)
            && secs > 0
        {
            map.insert(
                "expiresAt".into(),
                json!((chrono::Utc::now() + chrono::Duration::seconds(secs)).to_rfc3339()),
            );
        }
    }
    let created = provider_store::create(&token_data).await?;
    Ok(strip_connection_secrets(created))
}
