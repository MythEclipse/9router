//! Provider-specific OAuth implementations for all 30 supported providers.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use aws_lc_rs::encoding::{AsDer, Pkcs8V1Der};
use aws_lc_rs::rsa::{
    KeyPair as RsaKeyPair, KeySize as RsaKeySize, OAEP_SHA256_MGF1SHA256, OaepPrivateDecryptingKey,
    PrivateDecryptingKey,
};
use aws_lc_rs::signature::KeyPair as _;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD as BASE64, URL_SAFE_NO_PAD};
use rand::rngs::OsRng;
use reqwest::header::{ACCEPT, CONTENT_TYPE, USER_AGENT};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519Secret};

use crate::services::oauth::{
    canonical_oauth_id, extract_codex_account_info, generate_pkce, registry_entry, resolve_client_id,
    resolve_client_secret, urlencode,
};

const CLAUDE_CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const CODEX_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const XAI_CLIENT_ID: &str = "b1a00492-073a-47ea-816f-4c329264a828";
const GITHUB_CLIENT_ID: &str = "Iv1.b507a08c87ecfe98";
const KIMI_CLIENT_ID: &str = "17e5f671-d194-4dfb-9706-5516cb48c098";
const IFLOW_CLIENT_ID: &str = "10009311001";
const IFLOW_CLIENT_SECRET: &str = "4Z3YjXycVsQvyGF1etiNlIBB4RsqSDtW";
const NOUS_CLIENT_ID: &str = "hermes-cli";
const MUSE_CLIENT_ID: &str = "1031625952748946";
const MINIMAX_CODE_CLIENT_ID: &str = "mcode-public";
const TRAE_CLIENT_ID: &str = "ono9krqynydwx5";
const WINDSURF_CLIENT_ID: &str = "3GUryQ7ldAeKEuD2obYnppsnmj58eP5u";

/// Strict AWS region allowlist (`^[a-z]{2}-[a-z]+-\d{1,2}$`) to prevent SSRF.
pub fn is_valid_aws_region(region: &str) -> bool {
    let parts: Vec<&str> = region.split('-').collect();
    if parts.len() != 3 {
        return false;
    }
    let p0 = parts[0].len() == 2 && parts[0].bytes().all(|b| b.is_ascii_lowercase());
    let p1 = !parts[1].is_empty() && parts[1].bytes().all(|b| b.is_ascii_lowercase());
    let p2 = (1..=2).contains(&parts[2].len()) && parts[2].bytes().all(|b| b.is_ascii_digit());
    p0 && p1 && p2
}

/// Generate a fresh RSA-2048 keypair for Zed native-app sign-in.
/// Returns `(public_key_spki_b64url, private_key_pkcs8_b64url)`.
pub fn generate_zed_rsa_keypair() -> Result<(String, String), String> {
    let key_pair = RsaKeyPair::generate(RsaKeySize::Rsa2048).map_err(|e| format!("RSA keygen failed: {e}"))?;
    let pub_der = key_pair.public_key().as_ref();
    let priv_der = AsDer::<Pkcs8V1Der>::as_der(&key_pair).map_err(|e| format!("RSA privkey encode failed: {e}"))?;
    Ok((
        URL_SAFE_NO_PAD.encode(pub_der),
        URL_SAFE_NO_PAD.encode(priv_der.as_ref()),
    ))
}

/// Decrypt a base64/base64url RSA-OAEP-SHA256 encrypted Zed access token.
pub fn decrypt_zed_access_token(encrypted_b64: &str, priv_key_b64url: &str) -> Result<String, String> {
    let priv_bytes = URL_SAFE_NO_PAD
        .decode(priv_key_b64url.trim_end_matches('='))
        .or_else(|_| BASE64.decode(priv_key_b64url))
        .map_err(|e| format!("Invalid private key encoding: {e}"))?;
    let priv_key =
        PrivateDecryptingKey::from_pkcs8(&priv_bytes).map_err(|e| format!("Invalid RSA private key: {e}"))?;
    let oaep_key = OaepPrivateDecryptingKey::new(priv_key).map_err(|e| format!("Invalid RSA-OAEP key: {e}"))?;
    let cipher = URL_SAFE_NO_PAD
        .decode(encrypted_b64.trim_end_matches('='))
        .or_else(|_| BASE64.decode(encrypted_b64))
        .map_err(|e| format!("Invalid encrypted token encoding: {e}"))?;
    let mut buf = vec![0u8; cipher.len()];
    let plain = oaep_key
        .decrypt(&OAEP_SHA256_MGF1SHA256, &cipher, &mut buf, None)
        .map_err(|e| format!("RSA decrypt failed: {e}"))?;
    String::from_utf8(plain.to_vec()).map_err(|e| format!("Decrypted token is not UTF-8: {e}"))
}

/// Generate an X25519 keypair for Xiaomi MiMo ECDH callback handshake.
/// Returns `(spki_b64, raw_private_32_bytes)`.
pub fn generate_xiaomi_keypair() -> (String, Vec<u8>) {
    let secret = X25519Secret::random_from_rng(OsRng);
    let public = X25519PublicKey::from(&secret);
    // 12-byte DER SPKI prefix for X25519 + 32-byte raw public key = 44 bytes
    let spki_prefix: [u8; 12] = [0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x6e, 0x03, 0x21, 0x00];
    let mut spki = Vec::with_capacity(44);
    spki.extend_from_slice(&spki_prefix);
    spki.extend_from_slice(public.as_bytes());
    (BASE64.encode(&spki), secret.to_bytes().to_vec())
}

/// Decrypt Xiaomi MiMo `?u=` callback payload:
/// `[12-byte nonce][32-byte ephemeral X25519 pubkey][ciphertext][16-byte GCM tag]`
/// with key = `SHA256(ECDH(client_priv, eph_pub))`.
pub fn decrypt_xiaomi_callback(private_key_32: &[u8], encrypted_b64: &str) -> Result<Value, String> {
    if private_key_32.len() != 32 {
        return Err(format!("Invalid X25519 private key length: {}", private_key_32.len()));
    }
    let raw = BASE64
        .decode(encrypted_b64)
        .or_else(|_| URL_SAFE_NO_PAD.decode(encrypted_b64.trim_end_matches('=')))
        .map_err(|e| format!("Invalid callback payload base64: {e}"))?;
    if raw.len() < 12 + 32 + 16 + 1 {
        return Err(format!("Encrypted payload too short: {} bytes", raw.len()));
    }
    let nonce_bytes = &raw[0..12];
    let eph_bytes: [u8; 32] = raw[12..44]
        .try_into()
        .map_err(|_| "Invalid ephemeral public key".to_string())?;
    let ciphertext_and_tag = &raw[44..];

    let priv_arr: [u8; 32] = private_key_32
        .try_into()
        .map_err(|_| "Invalid private key bytes".to_string())?;
    let secret = X25519Secret::from(priv_arr);
    let eph_pub = X25519PublicKey::from(eph_bytes);
    let shared = secret.diffie_hellman(&eph_pub);
    let derived_key = Sha256::digest(shared.as_bytes());

    let cipher = Aes256Gcm::new_from_slice(&derived_key).map_err(|e| format!("AES-GCM init failed: {e}"))?;
    let nonce = Nonce::from_slice(nonce_bytes);
    let plaintext = cipher
        .decrypt(nonce, ciphertext_and_tag)
        .map_err(|e| format!("AES-GCM decrypt failed: {e}"))?;
    serde_json::from_slice(&plaintext).map_err(|e| format!("Decrypted callback is not JSON: {e}"))
}

fn registry_str(provider: &str, key: &str) -> Option<String> {
    let val = registry_entry(provider)
        .and_then(|e| e.get("oauth"))
        .and_then(|o| o.get(key))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;
    let is_url = key.ends_with("Url") || key.ends_with("UrlBase") || key.ends_with("Endpoint");
    if is_url && reqwest::Url::parse(val).ok().map(|u| u.scheme().to_string()).as_deref() != Some("https") {
        return None;
    }
    Some(val.to_string())
}

fn oauth_scopes(provider: &str, fallback: &str) -> String {
    let Some(entry) = registry_entry(provider) else {
        return fallback.to_string();
    };
    let Some(oauth) = entry.get("oauth") else {
        return fallback.to_string();
    };
    if let Some(arr) = oauth.get("scopes").and_then(Value::as_array) {
        let joined: Vec<&str> = arr.iter().filter_map(Value::as_str).collect();
        if !joined.is_empty() {
            return joined.join(" ");
        }
    }
    if let Some(s) = oauth.get("scope").and_then(Value::as_str)
        && !s.is_empty()
    {
        return s.to_string();
    }
    fallback.to_string()
}

/// Generate authorization URL and PKCE/state material for any OAuth provider.
pub async fn generate_auth_data(provider: &str, redirect_uri: &str, meta: &Value) -> Result<Value, String> {
    let canon = canonical_oauth_id(provider);
    let pkce = generate_pkce(if canon == "codex" { 64 } else { 32 });
    let client_id = meta
        .get("clientId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| resolve_client_id(canon));

    let (auth_url, flow, code_verifier, state, extra) = match canon {
        "claude" => {
            let cid = client_id.unwrap_or_else(|| CLAUDE_CLIENT_ID.to_string());
            let base = registry_str("claude", "authorizeUrl")
                .unwrap_or_else(|| "https://claude.ai/oauth/authorize".to_string());
            let scope = oauth_scopes("claude", "org:create_api_key user:profile user:inference");
            let url = format!(
                "{base}?code=true&client_id={}&response_type=code&redirect_uri={}&scope={}&code_challenge={}&code_challenge_method=S256&state={}",
                urlencode(&cid),
                urlencode(redirect_uri),
                urlencode(&scope),
                urlencode(&pkce.code_challenge),
                urlencode(&pkce.state),
            );
            (
                Some(url),
                "authorization_code_pkce",
                pkce.code_verifier,
                pkce.state,
                json!({}),
            )
        }
        "codex" => {
            let cid = client_id.unwrap_or_else(|| CODEX_CLIENT_ID.to_string());
            let base = registry_str("codex", "authorizeUrl")
                .unwrap_or_else(|| "https://auth.openai.com/oauth/authorize".to_string());
            let scope = oauth_scopes("codex", "openid profile email offline_access");
            let url = format!(
                "{base}?response_type=code&client_id={}&redirect_uri={}&scope={}&code_challenge={}&code_challenge_method=S256&id_token_add_organizations=true&codex_cli_simplified_flow=true&originator=codex_cli_rs&state={}",
                urlencode(&cid),
                urlencode(redirect_uri),
                urlencode(&scope),
                urlencode(&pkce.code_challenge),
                urlencode(&pkce.state),
            );
            (
                Some(url),
                "authorization_code_pkce",
                pkce.code_verifier,
                pkce.state,
                json!({ "fixedPort": 1455, "callbackPath": "/auth/callback" }),
            )
        }
        "xai" => {
            let cid = client_id.unwrap_or_else(|| XAI_CLIENT_ID.to_string());
            let base = "https://auth.x.ai/oauth2/authorize";
            let scope = "openid profile email offline_access";
            let url = format!(
                "{base}?response_type=code&client_id={}&redirect_uri={}&scope={}&code_challenge={}&code_challenge_method=S256&state={}",
                urlencode(&cid),
                urlencode(redirect_uri),
                urlencode(scope),
                urlencode(&pkce.code_challenge),
                urlencode(&pkce.state),
            );
            (
                Some(url),
                "authorization_code_pkce",
                pkce.code_verifier,
                pkce.state,
                json!({ "fixedPort": 56121, "callbackPath": "/callback" }),
            )
        }
        "antigravity" | "gemini" => {
            let cid = client_id.ok_or_else(|| format!("Missing Google OAuth client_id for {provider}"))?;
            let base = "https://accounts.google.com/o/oauth2/v2/auth";
            let default_scope = "https://www.googleapis.com/auth/cloud-platform https://www.googleapis.com/auth/userinfo.email https://www.googleapis.com/auth/userinfo.profile";
            let scope = oauth_scopes(canon, default_scope);
            let url = format!(
                "{base}?client_id={}&response_type=code&redirect_uri={}&scope={}&state={}&access_type=offline&prompt=consent",
                urlencode(&cid),
                urlencode(redirect_uri),
                urlencode(&scope),
                urlencode(&pkce.state),
            );
            (
                Some(url),
                "authorization_code",
                pkce.code_verifier,
                pkce.state,
                json!({}),
            )
        }
        "gitlab" => {
            let base_url = meta
                .get("baseUrl")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("https://gitlab.com")
                .trim_end_matches('/');
            let cid = client_id.unwrap_or_default();
            let scope = "ai_features read_user api";
            let url = format!(
                "{base_url}/oauth/authorize?client_id={}&response_type=code&redirect_uri={}&scope={}&code_challenge={}&code_challenge_method=S256&state={}",
                urlencode(&cid),
                urlencode(redirect_uri),
                urlencode(scope),
                urlencode(&pkce.code_challenge),
                urlencode(&pkce.state),
            );
            (
                Some(url),
                "authorization_code_pkce",
                pkce.code_verifier,
                pkce.state,
                json!({}),
            )
        }
        "iflow" => {
            let cid = client_id.unwrap_or_else(|| IFLOW_CLIENT_ID.to_string());
            let base = registry_str("iflow", "authorizeUrl").unwrap_or_else(|| "https://iflow.cn/oauth".to_string());
            let url = format!(
                "{base}?loginMethod=phone&type=phone&redirect={}&state={}&client_id={}",
                urlencode(redirect_uri),
                urlencode(&pkce.state),
                urlencode(&cid),
            );
            (
                Some(url),
                "authorization_code",
                pkce.code_verifier,
                pkce.state,
                json!({}),
            )
        }
        "cline" | "clinepass" => {
            let base = registry_str(canon, "authorizeUrl")
                .unwrap_or_else(|| "https://api.cline.bot/api/v1/auth/authorize".to_string());
            let url = format!(
                "{base}?client_type=extension&callback_url={}&redirect_uri={}",
                urlencode(redirect_uri),
                urlencode(redirect_uri),
            );
            (
                Some(url),
                "authorization_code",
                pkce.code_verifier,
                pkce.state,
                json!({}),
            )
        }
        "perchai" => {
            let base = registry_str("perchai", "authorizeUrl")
                .unwrap_or_else(|| "https://zlfuvsfjtgsdtqcaykia.supabase.co/auth/v1/authorize".to_string());
            let url = format!(
                "{base}?provider=google&redirect_to={}&code_challenge={}&code_challenge_method=s256",
                urlencode(redirect_uri),
                urlencode(&pkce.code_challenge),
            );
            (
                Some(url),
                "authorization_code_pkce",
                pkce.code_verifier,
                pkce.state,
                json!({}),
            )
        }
        "trae" => {
            let cid = client_id.unwrap_or_else(|| TRAE_CLIENT_ID.to_string());
            let trace_id = uuid::Uuid::new_v4().to_string();
            let url = format!(
                "https://www.trae.ai/authorization?login_trace_id={}&client_id={}&redirect_uri={}&state={}",
                urlencode(&trace_id),
                urlencode(&cid),
                urlencode(redirect_uri),
                urlencode(&trace_id),
            );
            (
                Some(url),
                "authorization_code",
                pkce.code_verifier,
                trace_id,
                json!({ "callbackPath": "/callback" }),
            )
        }
        "windsurf" => {
            let cid = client_id.unwrap_or_else(|| WINDSURF_CLIENT_ID.to_string());
            let url = format!(
                "https://www.windsurf.com/windsurf/signin?response_type=token&client_id={}&redirect_uri={}&state={}",
                urlencode(&cid),
                urlencode(redirect_uri),
                urlencode(&pkce.state),
            );
            (
                Some(url),
                "authorization_code",
                pkce.code_verifier,
                pkce.state,
                json!({ "callbackPath": "/windsurf-auth-callback" }),
            )
        }
        "zed" => {
            let (pub_b64, priv_b64) = generate_zed_rsa_keypair()?;
            let native_port = meta
                .get("nativeAppPort")
                .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
                .unwrap_or(58443);
            let system_id = uuid::Uuid::new_v4().to_string();
            let url = format!(
                "https://zed.dev/native_app_signin?native_app_port={native_port}&native_app_public_key={}&system_id={}",
                urlencode(&pub_b64),
                urlencode(&system_id),
            );
            (
                Some(url),
                "authorization_code",
                priv_b64,
                pkce.state,
                json!({ "systemId": system_id, "callbackPath": "/" }),
            )
        }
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
        | "nous" => (None, "device_code", pkce.code_verifier, pkce.state, json!({})),
        _ => {
            let cid = client_id.ok_or_else(|| format!("Missing OAuth client_id for {provider}"))?;
            let base = meta
                .get("authorizeUrl")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| registry_str(canon, "authorizeUrl"))
                .unwrap_or_else(|| format!("https://{provider}.com/oauth/authorize"));
            let scope = meta
                .get("scopes")
                .and_then(Value::as_str)
                .map(|s| s.to_string())
                .unwrap_or_default();
            let mut url = format!(
                "{base}?response_type=code&client_id={}&redirect_uri={}&state={}",
                urlencode(&cid),
                urlencode(redirect_uri),
                urlencode(&pkce.state),
            );
            if !scope.is_empty() {
                url.push_str(&format!("&scope={}", urlencode(&scope)));
            }
            (
                Some(url),
                "authorization_code",
                pkce.code_verifier,
                pkce.state,
                json!({}),
            )
        }
    };

    let mut out = json!({
        "ok": true,
        "provider": provider,
        "authUrl": auth_url,
        "authorizeUrl": auth_url,
        "state": state,
        "codeVerifier": code_verifier,
        "codeChallenge": pkce.code_challenge,
        "redirectUri": redirect_uri,
        "flowType": flow,
        "callbackPath": extra.get("callbackPath").and_then(Value::as_str).unwrap_or("/callback"),
    });
    if let (Some(map), Some(extra_obj)) = (out.as_object_mut(), extra.as_object()) {
        for (k, v) in extra_obj {
            map.insert(k.clone(), v.clone());
        }
    }
    Ok(out)
}

fn oauth_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(8))
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// Request a device authorization code for device-code OAuth providers.
pub async fn request_device_code(provider: &str, options: &Value) -> Result<Value, String> {
    let canon = canonical_oauth_id(provider);
    let client = oauth_http_client();

    match canon {
        "github" => {
            let cid = resolve_client_id("github").unwrap_or_else(|| GITHUB_CLIENT_ID.to_string());
            let scope = oauth_scopes("github", "read:user");
            let url = registry_str("github", "deviceCodeUrl")
                .unwrap_or_else(|| "https://github.com/login/device/code".to_string());
            let resp = client
                .post(&url)
                .header(ACCEPT, "application/json")
                .form(&[("client_id", cid.as_str()), ("scope", scope.as_str())])
                .send()
                .await
                .map_err(|e| format!("GitHub device code request failed: {e}"))?;
            if !resp.status().is_success() {
                return Err(format!("GitHub device code error ({})", resp.status()));
            }
            resp.json::<Value>().await.map_err(|e| e.to_string())
        }
        "kiro" => {
            let region = options
                .get("region")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("us-east-1");
            if !is_valid_aws_region(region) {
                return Err("Invalid region".to_string());
            }
            let auth_method = if options.get("auth_method").and_then(Value::as_str) == Some("idc") {
                "idc"
            } else {
                "builder-id"
            };
            let start_url = options
                .get("start_url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("https://view.awsapps.com/start");
            let reg_url = format!("https://oidc.{region}.amazonaws.com/client/register");
            let reg_resp = client
                .post(&reg_url)
                .header(CONTENT_TYPE, "application/json")
                .header(ACCEPT, "application/json")
                .json(&json!({
                    "clientName": "Kiro IDE",
                    "clientType": "public",
                    "scopes": ["codewhisperer:completions", "codewhisperer:analysis", "codewhisperer:conversations", "codewhisperer:transformations", "codewhisperer:taskassist"],
                    "grantTypes": ["urn:ietf:params:oauth:grant-type:device_code", "refresh_token"],
                    "issuerUrl": start_url,
                }))
                .send()
                .await
                .map_err(|e| format!("Kiro client registration failed: {e}"))?;
            if !reg_resp.status().is_success() {
                let text = reg_resp.text().await.unwrap_or_default();
                return Err(format!("Kiro client registration failed: {text}"));
            }
            let reg: Value = reg_resp.json().await.map_err(|e| e.to_string())?;
            let client_id = reg.get("clientId").and_then(Value::as_str).unwrap_or("");
            let client_secret = reg.get("clientSecret").and_then(Value::as_str).unwrap_or("");

            let dev_url = format!("https://oidc.{region}.amazonaws.com/device_authorization");
            let dev_resp = client
                .post(&dev_url)
                .header(CONTENT_TYPE, "application/json")
                .header(ACCEPT, "application/json")
                .json(&json!({
                    "clientId": client_id,
                    "clientSecret": client_secret,
                    "startUrl": start_url,
                }))
                .send()
                .await
                .map_err(|e| format!("Kiro device authorization failed: {e}"))?;
            if !dev_resp.status().is_success() {
                let text = dev_resp.text().await.unwrap_or_default();
                return Err(format!("Kiro device authorization failed: {text}"));
            }
            let dev: Value = dev_resp.json().await.map_err(|e| e.to_string())?;
            Ok(json!({
                "device_code": dev.get("deviceCode"),
                "user_code": dev.get("userCode"),
                "verification_uri": dev.get("verificationUri"),
                "verification_uri_complete": dev.get("verificationUriComplete"),
                "expires_in": dev.get("expiresIn").and_then(Value::as_i64).unwrap_or(600),
                "interval": dev.get("interval").and_then(Value::as_i64).unwrap_or(5),
                "_clientId": client_id,
                "_clientSecret": client_secret,
                "_region": region,
                "_authMethod": auth_method,
                "_startUrl": start_url,
            }))
        }
        "kimi" => {
            let cid = resolve_client_id("kimi").unwrap_or_else(|| KIMI_CLIENT_ID.to_string());
            let device_id = uuid::Uuid::new_v4().to_string();
            let url = registry_str("kimi", "deviceCodeUrl")
                .unwrap_or_else(|| "https://auth.kimi.com/api/oauth/device_authorization".to_string());
            let resp = client
                .post(&url)
                .header(ACCEPT, "application/json")
                .header("X-Msh-Platform", "kimi_cli")
                .header("X-Msh-Device-Id", &device_id)
                .form(&[("client_id", cid.as_str())])
                .send()
                .await
                .map_err(|e| format!("Kimi device code request failed: {e}"))?;
            if !resp.status().is_success() {
                return Err(format!("Kimi device code error ({})", resp.status()));
            }
            let data: Value = resp.json().await.map_err(|e| e.to_string())?;
            let user_code = data.get("user_code").and_then(Value::as_str).unwrap_or("");
            let base = "https://www.kimi.com/code/authorize_device";
            Ok(json!({
                "device_code": data.get("device_code"),
                "user_code": user_code,
                "verification_uri": data.get("verification_uri").and_then(Value::as_str).unwrap_or(base),
                "verification_uri_complete": data.get("verification_uri_complete").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| format!("{base}?user_code={user_code}")),
                "expires_in": data.get("expires_in").and_then(Value::as_i64).unwrap_or(300),
                "interval": data.get("interval").and_then(Value::as_i64).unwrap_or(5),
                "_kimiDeviceId": device_id,
            }))
        }
        "kilocode" => {
            let url = registry_str("kilocode", "initiateUrl")
                .unwrap_or_else(|| "https://api.kilo.ai/api/device-auth/codes".to_string());
            let resp = client
                .post(&url)
                .header(CONTENT_TYPE, "application/json")
                .send()
                .await
                .map_err(|e| format!("KiloCode device auth failed: {e}"))?;
            if !resp.status().is_success() {
                return Err(format!("KiloCode device auth error ({})", resp.status()));
            }
            let data: Value = resp.json().await.map_err(|e| e.to_string())?;
            Ok(json!({
                "device_code": data.get("code"),
                "user_code": data.get("code"),
                "verification_uri": data.get("verificationUrl"),
                "verification_uri_complete": data.get("verificationUrl"),
                "expires_in": data.get("expiresIn").and_then(Value::as_i64).unwrap_or(300),
                "interval": 3,
            }))
        }
        "grok-cli" => {
            let cid = resolve_client_id("grok-cli").unwrap_or_else(|| XAI_CLIENT_ID.to_string());
            let url = registry_str("grok-cli", "deviceCodeUrl")
                .unwrap_or_else(|| "https://auth.x.ai/oauth2/device/code".to_string());
            let resp = client
                .post(&url)
                .header(ACCEPT, "application/json")
                .form(&[
                    ("client_id", cid.as_str()),
                    ("scope", "openid profile email offline_access"),
                ])
                .send()
                .await
                .map_err(|e| format!("Grok CLI device code failed: {e}"))?;
            if !resp.status().is_success() {
                return Err(format!("Grok CLI device code error ({})", resp.status()));
            }
            resp.json::<Value>().await.map_err(|e| e.to_string())
        }
        "muse" => {
            let cid = resolve_client_id("muse").unwrap_or_else(|| MUSE_CLIENT_ID.to_string());
            let url = registry_str("muse", "deviceCodeUrl")
                .unwrap_or_else(|| "https://auth.meta.com/oidc/device/authorization/".to_string());
            let resp = client
                .post(&url)
                .header(ACCEPT, "application/json")
                .form(&[("client_id", cid.as_str()), ("scope", "openid offline_access")])
                .send()
                .await
                .map_err(|e| format!("Muse device code failed: {e}"))?;
            if !resp.status().is_success() {
                return Err(format!("Muse device code error ({})", resp.status()));
            }
            resp.json::<Value>().await.map_err(|e| e.to_string())
        }
        "nous" => {
            let cid = resolve_client_id("nous").unwrap_or_else(|| NOUS_CLIENT_ID.to_string());
            let url = registry_str("nous", "deviceCodeUrl")
                .unwrap_or_else(|| "https://portal.nousresearch.com/api/oauth/device/code".to_string());
            let resp = client
                .post(&url)
                .header(ACCEPT, "application/json")
                .form(&[
                    ("client_id", cid.as_str()),
                    ("scope", "inference:invoke inference:mint_agent_key"),
                ])
                .send()
                .await
                .map_err(|e| format!("Nous device code failed: {e}"))?;
            if !resp.status().is_success() {
                return Err(format!("Nous device code error ({})", resp.status()));
            }
            resp.json::<Value>().await.map_err(|e| e.to_string())
        }
        "glm" => {
            let url = registry_str("glm", "cliInitUrl")
                .unwrap_or_else(|| "https://zcode.z.ai/api/v1/oauth/cli/init".to_string());
            let resp = client
                .post(&url)
                .header(CONTENT_TYPE, "application/json")
                .json(&json!({}))
                .send()
                .await
                .map_err(|e| format!("GLM init failed: {e}"))?;
            if !resp.status().is_success() {
                return Err(format!("GLM init error ({})", resp.status()));
            }
            let data: Value = resp.json().await.map_err(|e| e.to_string())?;
            let poll_token = data
                .get("poll_token")
                .or_else(|| data.get("data").and_then(|d| d.get("poll_token")))
                .and_then(Value::as_str)
                .unwrap_or("");
            let auth_url = data
                .get("authorize_url")
                .or_else(|| data.get("data").and_then(|d| d.get("authorize_url")))
                .and_then(Value::as_str)
                .unwrap_or("");
            Ok(json!({
                "device_code": poll_token,
                "user_code": poll_token,
                "verification_uri": auth_url,
                "verification_uri_complete": auth_url,
                "expires_in": 300,
                "interval": 3,
                "_zcodePollToken": poll_token,
            }))
        }
        "minimax-code" | "minimax-code-global" => {
            let default_url = if canon == "minimax-code" {
                "https://account.minimax.cn/oauth2/device/code"
            } else {
                "https://account.minimax.io/oauth2/device/code"
            };
            let url = registry_str(canon, "deviceUrl").unwrap_or_else(|| default_url.to_string());
            let cid = resolve_client_id(canon).unwrap_or_else(|| MINIMAX_CODE_CLIENT_ID.to_string());
            let resp = client
                .post(&url)
                .header(ACCEPT, "application/json")
                .form(&[("client_id", cid.as_str())])
                .send()
                .await
                .map_err(|e| format!("MiniMax Code device code failed: {e}"))?;
            if !resp.status().is_success() {
                return Err(format!("MiniMax Code device code error ({})", resp.status()));
            }
            let mut data: Value = resp.json().await.map_err(|e| e.to_string())?;
            if let Some(map) = data.as_object_mut() {
                map.entry("_minimaxPollByUser").or_insert_with(|| json!(true));
            }
            Ok(data)
        }
        "codebuddy-cn" | "codebuddy-intl" => {
            let domain = if canon == "codebuddy-cn" {
                "copilot.tencent.com"
            } else {
                "www.codebuddy.ai"
            };
            let default_platform = if canon == "codebuddy-cn" { "CLI" } else { "ide" };
            let platform = registry_str(canon, "platform").unwrap_or_else(|| default_platform.to_string());
            let user_agent =
                registry_str(canon, "userAgent").unwrap_or_else(|| "CLI/2.192.0 CodeBuddy/2.192.0".to_string());
            let poll_interval = crate::services::gateway::providers::find(canon)
                .and_then(|e| e.get("oauth"))
                .and_then(|o| o.get("pollInterval"))
                .and_then(Value::as_u64)
                .unwrap_or(5000);
            let url =
                registry_str(canon, "stateUrl").unwrap_or_else(|| format!("https://{domain}/v2/plugin/auth/state"));
            let state_url = format!("{url}?platform={}", urlencode(&platform));
            let mut last_err = None;
            let mut resp_opt = None;
            for attempt in 0..2 {
                match client
                    .post(&state_url)
                    .header(CONTENT_TYPE, "application/json")
                    .header(ACCEPT, "application/json")
                    .header(USER_AGENT, &user_agent)
                    .header("X-Requested-With", "XMLHttpRequest")
                    .header("X-Domain", domain)
                    .header("X-No-Authorization", "true")
                    .header("X-No-User-Id", "true")
                    .header("X-Product", "SaaS")
                    .body("{}")
                    .send()
                    .await
                {
                    Ok(r) => {
                        resp_opt = Some(r);
                        break;
                    }
                    Err(e) => {
                        last_err = Some(e);
                        if attempt == 0
                            && last_err
                                .as_ref()
                                .is_some_and(|err| err.is_connect() || err.is_timeout())
                        {
                            continue;
                        }
                        break;
                    }
                }
            }
            let Some(resp) = resp_opt else {
                let err = last_err
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| "unknown error".to_string());
                return Err(format!("CodeBuddy state request failed: {err}"));
            };
            if !resp.status().is_success() {
                return Err(format!("CodeBuddy state error ({})", resp.status()));
            }
            let data: Value = resp.json().await.map_err(|e| e.to_string())?;
            let state = data
                .get("data")
                .and_then(|d| d.get("state"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let auth_url = data
                .get("data")
                .and_then(|d| d.get("authUrl"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if data.get("code").and_then(Value::as_i64) != Some(0) || state.is_empty() || auth_url.is_empty() {
                let msg = data
                    .get("msg")
                    .and_then(Value::as_str)
                    .unwrap_or("missing state/authUrl");
                return Err(format!("CodeBuddy state error: {msg}"));
            }
            Ok(json!({
                "device_code": state,
                "verification_uri": auth_url,
                "verification_uri_complete": auth_url,
                "user_code": "",
                "expires_in": 300,
                "interval": poll_interval / 1000,
                "_isCodeBuddy": true,
            }))
        }
        "qoder" | "qoder-cn" => {
            let pkce = generate_pkce(32);
            let nonce = uuid::Uuid::new_v4().to_string();
            let machine_id = uuid::Uuid::new_v4().simple().to_string();
            let base = if canon == "qoder-cn" {
                "https://qoder.com.cn"
            } else {
                "https://qoder.sh"
            };
            let verify_url = format!(
                "{base}/device/selectAccounts?nonce={}&challenge={}&challenge_method=S256",
                urlencode(&nonce),
                urlencode(&pkce.code_challenge),
            );
            Ok(json!({
                "device_code": nonce,
                "user_code": nonce,
                "verification_uri": verify_url,
                "verification_uri_complete": verify_url,
                "codeVerifier": pkce.code_verifier,
                "expires_in": 300,
                "interval": 3,
                "_qoderNonce": nonce,
                "_qoderMachineId": machine_id,
            }))
        }
        _ => Err(format!("Provider {provider} does not support device code flow")),
    }
}

/// Poll for a device-code token.
pub async fn poll_device_token(provider: &str, device_code: &str, code_verifier: Option<&str>, extra: &Value) -> Value {
    let canon = canonical_oauth_id(provider);
    let client = oauth_http_client();

    match canon {
        "github" => {
            let cid = resolve_client_id("github").unwrap_or_else(|| GITHUB_CLIENT_ID.to_string());
            let url = registry_str("github", "tokenUrl")
                .unwrap_or_else(|| "https://github.com/login/oauth/access_token".to_string());
            let Ok(resp) = client
                .post(&url)
                .header(ACCEPT, "application/json")
                .form(&[
                    ("client_id", cid.as_str()),
                    ("device_code", device_code),
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ])
                .send()
                .await
            else {
                return json!({ "success": false, "error": "network_error", "pending": false });
            };
            let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            if let Some(tok) = data.get("access_token").and_then(Value::as_str) {
                return json!({
                    "success": true,
                    "tokens": {
                        "accessToken": tok,
                        "refreshToken": data.get("refresh_token"),
                        "expiresIn": data.get("expires_in"),
                    }
                });
            }
            let err = data
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("authorization_pending");
            json!({
                "success": false,
                "error": err,
                "errorDescription": data.get("error_description"),
                "pending": err == "authorization_pending",
            })
        }
        "kiro" => {
            let region = extra.get("_region").and_then(Value::as_str).unwrap_or("us-east-1");
            if !is_valid_aws_region(region) {
                return json!({ "success": false, "error": "invalid_region", "fatal": true });
            }
            let cid = extra.get("_clientId").and_then(Value::as_str).unwrap_or("");
            let csec = extra.get("_clientSecret").and_then(Value::as_str).unwrap_or("");
            let url = format!("https://oidc.{region}.amazonaws.com/token");
            let Ok(resp) = client
                .post(&url)
                .header(CONTENT_TYPE, "application/json")
                .header(ACCEPT, "application/json")
                .json(&json!({
                    "clientId": cid,
                    "clientSecret": csec,
                    "deviceCode": device_code,
                    "grantType": "urn:ietf:params:oauth:grant-type:device_code",
                }))
                .send()
                .await
            else {
                return json!({ "success": false, "error": "network_error" });
            };
            let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            if let Some(tok) = data
                .get("accessToken")
                .or_else(|| data.get("access_token"))
                .and_then(Value::as_str)
            {
                return json!({
                    "success": true,
                    "tokens": {
                        "accessToken": tok,
                        "refreshToken": data.get("refreshToken").or_else(|| data.get("refresh_token")),
                        "expiresIn": data.get("expiresIn").or_else(|| data.get("expires_in")),
                        "providerSpecificData": {
                            "authMethod": extra.get("_authMethod").and_then(Value::as_str).unwrap_or("builder-id"),
                            "region": region,
                            "clientId": cid,
                            "clientSecret": csec,
                            "startUrl": extra.get("_startUrl"),
                        }
                    }
                });
            }
            let err = data
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("authorization_pending");
            json!({
                "success": false,
                "error": err,
                "errorDescription": data.get("error_description"),
                "pending": err == "authorization_pending",
            })
        }
        "kilocode" => {
            let base = registry_str("kilocode", "pollUrlBase")
                .unwrap_or_else(|| "https://api.kilo.ai/api/device-auth/codes".to_string());
            let Ok(resp) = client.get(format!("{base}/{device_code}")).send().await else {
                return json!({ "success": false, "error": "network_error" });
            };
            match resp.status().as_u16() {
                202 => json!({ "success": false, "error": "authorization_pending", "pending": true }),
                403 => json!({ "success": false, "error": "access_denied", "fatal": true }),
                410 => json!({ "success": false, "error": "expired_token", "fatal": true }),
                200 => {
                    let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                    if data.get("status").and_then(Value::as_str) == Some("approved")
                        && let Some(tok) = data.get("token").and_then(Value::as_str)
                    {
                        return json!({
                            "success": true,
                            "tokens": {
                                "accessToken": tok,
                                "email": data.get("userEmail"),
                            }
                        });
                    }
                    json!({ "success": false, "error": "authorization_pending", "pending": true })
                }
                s => json!({ "success": false, "error": "poll_failed", "errorDescription": format!("HTTP {s}") }),
            }
        }
        "kimi" => {
            let cid = resolve_client_id("kimi").unwrap_or_else(|| KIMI_CLIENT_ID.to_string());
            let url =
                registry_str("kimi", "tokenUrl").unwrap_or_else(|| "https://auth.kimi.com/api/oauth/token".to_string());
            let mut req = client.post(&url).header(ACCEPT, "application/json");
            if let Some(dev_id) = extra.get("_kimiDeviceId").and_then(Value::as_str) {
                req = req.header("X-Msh-Device-Id", dev_id);
            }
            let Ok(resp) = req
                .form(&[
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                    ("client_id", cid.as_str()),
                    ("device_code", device_code),
                ])
                .send()
                .await
            else {
                return json!({ "success": false, "error": "network_error" });
            };
            let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            if let Some(tok) = data.get("access_token").and_then(Value::as_str) {
                return json!({
                    "success": true,
                    "tokens": {
                        "accessToken": tok,
                        "refreshToken": data.get("refresh_token"),
                        "expiresIn": data.get("expires_in"),
                        "providerSpecificData": {
                            "authMethod": "device_code",
                            "deviceId": extra.get("_kimiDeviceId"),
                        }
                    }
                });
            }
            let err = data
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("authorization_pending");
            json!({ "success": false, "error": err, "pending": err == "authorization_pending" })
        }
        "grok-cli" | "muse" | "nous" | "minimax-code" | "minimax-code-global" => {
            let (default_url, default_cid) = match canon {
                "grok-cli" => ("https://auth.x.ai/oauth2/token", XAI_CLIENT_ID),
                "muse" => ("https://auth.meta.com/oidc/token/", MUSE_CLIENT_ID),
                "nous" => ("https://portal.nousresearch.com/api/oauth/token", NOUS_CLIENT_ID),
                "minimax-code" => ("https://account.minimax.cn/oauth2/token", MINIMAX_CODE_CLIENT_ID),
                _ => ("https://account.minimax.io/oauth2/token", MINIMAX_CODE_CLIENT_ID),
            };
            let url = registry_str(canon, "tokenUrl").unwrap_or_else(|| default_url.to_string());
            let cid = resolve_client_id(canon).unwrap_or_else(|| default_cid.to_string());
            let mut form = vec![
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("client_id", cid.as_str()),
                ("device_code", device_code),
            ];
            if let Some(v) = code_verifier {
                form.push(("code_verifier", v));
            }
            let Ok(resp) = client
                .post(&url)
                .header(ACCEPT, "application/json")
                .form(&form)
                .send()
                .await
            else {
                return json!({ "success": false, "error": "network_error" });
            };
            let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            if let Some(tok) = data.get("access_token").and_then(Value::as_str) {
                let mut tokens = json!({
                    "accessToken": tok,
                    "refreshToken": data.get("refresh_token"),
                    "expiresIn": data.get("expires_in"),
                });
                if canon == "nous" {
                    let agent_key_url = registry_str("nous", "agentKeyUrl")
                        .unwrap_or_else(|| "https://portal.nousresearch.com/api/oauth/agent-key".to_string());
                    let mut agent_key: Option<String> = None;
                    if let Ok(key_resp) = client
                        .post(&agent_key_url)
                        .header(CONTENT_TYPE, "application/json")
                        .header(ACCEPT, "application/json")
                        .bearer_auth(tok)
                        .json(&json!({ "min_ttl_seconds": 7200 }))
                        .send()
                        .await
                        && key_resp.status().is_success()
                        && let Ok(key_json) = key_resp.json::<Value>().await
                    {
                        agent_key = key_json.get("api_key").and_then(Value::as_str).map(str::to_string);
                    }
                    if let Some(map) = tokens.as_object_mut() {
                        map.insert("apiKey".into(), json!(agent_key.as_deref().unwrap_or(tok)));
                        map.insert(
                            "providerSpecificData".into(),
                            json!({ "inferenceBaseUrl": "https://inference-api.nousresearch.com/v1" }),
                        );
                    }
                }
                return json!({
                    "success": true,
                    "tokens": tokens,
                });
            }
            let err = data
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("authorization_pending");
            json!({ "success": false, "error": err, "pending": err == "authorization_pending" })
        }
        "glm" => {
            let poll_token = extra
                .get("_zcodePollToken")
                .and_then(Value::as_str)
                .unwrap_or(device_code);
            let url = registry_str("glm", "cliPollUrl")
                .unwrap_or_else(|| "https://zcode.z.ai/api/v1/oauth/cli/poll".to_string());
            let Ok(resp) = client
                .post(&url)
                .header(CONTENT_TYPE, "application/json")
                .json(&json!({ "poll_token": poll_token }))
                .send()
                .await
            else {
                return json!({ "success": false, "error": "network_error" });
            };
            let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            if let Some(tok) = data
                .get("access_token")
                .or_else(|| data.get("data").and_then(|d| d.get("access_token")))
                .and_then(Value::as_str)
            {
                return json!({ "success": true, "tokens": { "accessToken": tok } });
            }
            json!({ "success": false, "error": "authorization_pending", "pending": true })
        }
        "codebuddy-cn" | "codebuddy-intl" => {
            let domain = if canon == "codebuddy-cn" {
                "copilot.tencent.com"
            } else {
                "www.codebuddy.ai"
            };
            let user_agent =
                registry_str(canon, "userAgent").unwrap_or_else(|| "CLI/2.192.0 CodeBuddy/2.192.0".to_string());
            let url =
                registry_str(canon, "tokenUrl").unwrap_or_else(|| format!("https://{domain}/v2/plugin/auth/token"));
            let Ok(resp) = client
                .get(format!("{url}?state={}", urlencode(device_code)))
                .header(ACCEPT, "application/json")
                .header(USER_AGENT, &user_agent)
                .header("X-Requested-With", "XMLHttpRequest")
                .header("X-Domain", domain)
                .header("X-No-Authorization", "true")
                .header("X-No-User-Id", "true")
                .header("X-No-Enterprise-Id", "true")
                .header("X-No-Department-Info", "true")
                .header("X-Product", "SaaS")
                .send()
                .await
            else {
                return json!({ "success": false, "error": "network_error" });
            };
            if !resp.status().is_success() {
                return json!({ "success": false, "error": "request_failed", "pending": false });
            }
            let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            let code = data.get("code").and_then(Value::as_i64);
            if code == Some(0)
                && let Some(tok) = data
                    .get("data")
                    .and_then(|d| d.get("accessToken"))
                    .and_then(Value::as_str)
            {
                return json!({
                    "success": true,
                    "tokens": {
                        "accessToken": tok,
                        "refreshToken": data.get("data").and_then(|d| d.get("refreshToken")).and_then(Value::as_str).unwrap_or(""),
                        "expiresIn": data.get("data").and_then(|d| d.get("expiresIn")).and_then(Value::as_i64).unwrap_or(86400),
                        "providerSpecificData": {},
                    }
                });
            }
            if code == Some(11217) {
                return json!({ "success": false, "error": "authorization_pending", "pending": true });
            }
            let err = data.get("msg").and_then(Value::as_str).unwrap_or("unknown_error");
            json!({ "success": false, "error": err, "pending": false })
        }
        "qoder" | "qoder-cn" => {
            let base = if canon == "qoder-cn" {
                "https://openapi.qoder.com.cn"
            } else {
                "https://openapi.qoder.sh"
            };
            let verifier = extra
                .get("_qoderVerifier")
                .and_then(Value::as_str)
                .or(code_verifier)
                .unwrap_or("");
            let url = format!(
                "{base}/api/v1/deviceToken/poll?nonce={}&verifier={}",
                urlencode(device_code),
                urlencode(verifier),
            );
            let Ok(resp) = client.get(&url).send().await else {
                return json!({ "success": false, "error": "network_error" });
            };
            let data: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            if let Some(tok) = data
                .get("token")
                .or_else(|| data.get("access_token"))
                .and_then(Value::as_str)
            {
                return json!({
                    "success": true,
                    "tokens": {
                        "accessToken": tok,
                        "refreshToken": data.get("refresh_token"),
                        "providerSpecificData": {
                            "machineId": extra.get("_qoderMachineId"),
                        }
                    }
                });
            }
            json!({ "success": false, "error": "authorization_pending", "pending": true })
        }
        _ => json!({ "success": false, "error": "unsupported_provider", "fatal": true }),
    }
}

/// Exchange an authorization code (or provider-specific callback payload) for tokens.
pub async fn exchange_tokens(
    provider: &str,
    code: &str,
    redirect_uri: Option<&str>,
    code_verifier: Option<&str>,
    state: Option<&str>,
    meta: &Value,
) -> Result<Value, String> {
    let canon = canonical_oauth_id(provider);
    let client = oauth_http_client();
    let default_cb = std::env::var("APP_URL")
        .ok()
        .map(|s| format!("{}/callback", s.trim_end_matches('/')))
        .filter(|s| s != "/callback")
        .unwrap_or_else(|| {
            let port = std::env::var("PORT").unwrap_or_else(|_| "20128".to_string());
            format!("http://127.0.0.1:{port}/callback")
        });
    let redirect = redirect_uri.unwrap_or(&default_cb);

    if canon == "zed" {
        let parsed_url = url::Url::parse(code).map_err(|e| format!("Invalid Zed callback URL: {e}"))?;
        let mut user_id = String::new();
        let mut enc_token = String::new();
        for (k, v) in parsed_url.query_pairs() {
            match k.as_ref() {
                "user_id" => user_id = v.to_string(),
                "access_token" => enc_token = v.to_string(),
                _ => {}
            }
        }
        if enc_token.is_empty() {
            return Err("Zed callback missing access_token".to_string());
        }
        let verifier = code_verifier.ok_or_else(|| "Missing Zed private key verifier".to_string())?;
        let access_token = decrypt_zed_access_token(&enc_token, verifier)?;
        return Ok(json!({
            "accessToken": access_token,
            "providerSpecificData": {
                "authMethod": "oauth",
                "userId": user_id,
                "systemId": meta.get("systemId"),
            }
        }));
    }

    if canon == "windsurf" {
        let firebase_token = if code.contains("access_token=") {
            url::Url::parse(code)
                .ok()
                .and_then(|u| {
                    u.query_pairs()
                        .find(|(k, _)| k == "access_token")
                        .map(|(_, v)| v.to_string())
                })
                .unwrap_or_else(|| code.to_string())
        } else {
            code.to_string()
        };
        let resp = client
            .post("https://register.windsurf.com/exa.seat_management_pb.SeatManagementService/RegisterUser")
            .header(CONTENT_TYPE, "application/json")
            .header(USER_AGENT, "antigravity-cockpit-tools")
            .json(&json!({ "firebase_id_token": firebase_token }))
            .send()
            .await
            .map_err(|e| format!("Windsurf RegisterUser failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Windsurf RegisterUser error ({})", resp.status()));
        }
        let data: Value = resp.json().await.map_err(|e| e.to_string())?;
        let api_key = data.get("apiKey").and_then(Value::as_str).unwrap_or("");
        if api_key.is_empty() {
            return Err("Windsurf response missing apiKey".to_string());
        }
        return Ok(json!({
            "apiKey": api_key,
            "displayName": data.get("name"),
            "providerSpecificData": {
                "apiServerUrl": data.get("apiServerUrl").and_then(Value::as_str).unwrap_or("https://server.codeium.com"),
            }
        }));
    }

    if canon == "claude" {
        let (auth_code, code_state) = match code.split_once('#') {
            Some((c, s)) => (c, Some(s)),
            None => (code, state),
        };
        let cid = resolve_client_id("claude").unwrap_or_else(|| CLAUDE_CLIENT_ID.to_string());
        let token_url = registry_str("claude", "tokenUrl")
            .unwrap_or_else(|| "https://api.anthropic.com/v1/oauth/token".to_string());
        let resp = client
            .post(&token_url)
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json")
            .json(&json!({
                "code": auth_code,
                "state": code_state.unwrap_or(""),
                "grant_type": "authorization_code",
                "client_id": cid,
                "redirect_uri": redirect,
                "code_verifier": code_verifier.unwrap_or(""),
            }))
            .send()
            .await
            .map_err(|e| format!("Claude token exchange failed: {e}"))?;
        if !resp.status().is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(format!("Token exchange failed: {text}"));
        }
        let tokens: Value = resp.json().await.map_err(|e| e.to_string())?;
        return Ok(json!({
            "accessToken": tokens.get("access_token"),
            "refreshToken": tokens.get("refresh_token"),
            "expiresIn": tokens.get("expires_in"),
            "scope": tokens.get("scope"),
        }));
    }

    if canon == "codex" || canon == "xai" {
        let (default_url, default_cid) = if canon == "codex" {
            ("https://auth.openai.com/oauth/token", CODEX_CLIENT_ID)
        } else {
            ("https://auth.x.ai/oauth2/token", XAI_CLIENT_ID)
        };
        let token_url = registry_str(canon, "tokenUrl").unwrap_or_else(|| default_url.to_string());
        let cid = resolve_client_id(canon).unwrap_or_else(|| default_cid.to_string());
        let resp = client
            .post(&token_url)
            .header(ACCEPT, "application/json")
            .form(&[
                ("grant_type", "authorization_code"),
                ("client_id", cid.as_str()),
                ("code", code),
                ("redirect_uri", redirect),
                ("code_verifier", code_verifier.unwrap_or("")),
            ])
            .send()
            .await
            .map_err(|e| format!("Token exchange failed: {e}"))?;
        if !resp.status().is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(format!("Token exchange failed: {text}"));
        }
        let tokens: Value = resp.json().await.map_err(|e| e.to_string())?;
        let access = tokens.get("access_token").and_then(Value::as_str);
        let id_tok = tokens.get("id_token").and_then(Value::as_str);
        let info = extract_codex_account_info(id_tok, access);
        return Ok(json!({
            "accessToken": tokens.get("access_token"),
            "refreshToken": tokens.get("refresh_token"),
            "idToken": tokens.get("id_token"),
            "expiresIn": tokens.get("expires_in"),
            "email": info.get("email"),
            "lastRefreshAt": chrono::Utc::now().to_rfc3339(),
            "providerSpecificData": {
                "chatgptAccountId": info.get("chatgptAccountId"),
                "chatgptPlanType": info.get("chatgptPlanType"),
            }
        }));
    }

    if canon == "antigravity" || canon == "gemini" {
        let cid = resolve_client_id(canon).ok_or_else(|| format!("Missing Google client_id for {provider}"))?;
        let csec = resolve_client_secret(canon);
        let resp = client
            .post("https://oauth2.googleapis.com/token")
            .header(ACCEPT, "application/json")
            .form(&[
                ("grant_type", "authorization_code"),
                ("client_id", cid.as_str()),
                ("client_secret", csec.as_str()),
                ("code", code),
                ("redirect_uri", redirect),
            ])
            .send()
            .await
            .map_err(|e| format!("Google token exchange failed: {e}"))?;
        if !resp.status().is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(format!("Token exchange failed: {text}"));
        }
        let tokens: Value = resp.json().await.map_err(|e| e.to_string())?;
        let access = tokens.get("access_token").and_then(Value::as_str).unwrap_or("");
        let email = client
            .get("https://www.googleapis.com/oauth2/v2/userinfo?alt=json")
            .bearer_auth(access)
            .send()
            .await
            .ok()
            .filter(|r| r.status().is_success());
        let user_email = if let Some(r) = email {
            r.json::<Value>()
                .await
                .ok()
                .and_then(|v| v.get("email").and_then(Value::as_str).map(str::to_string))
        } else {
            None
        };
        return Ok(json!({
            "accessToken": access,
            "refreshToken": tokens.get("refresh_token"),
            "expiresIn": tokens.get("expires_in"),
            "scope": tokens.get("scope"),
            "email": user_email,
        }));
    }

    // Generic authorization_code / PKCE exchange (iflow, cline, gitlab, perchai, etc.)
    let token_url = meta
        .get("tokenUrl")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| registry_str(canon, "tokenUrl"))
        .unwrap_or_else(|| {
            if canon == "iflow" {
                "https://iflow.cn/oauth/token".to_string()
            } else if canon == "gitlab" {
                let base = meta
                    .get("baseUrl")
                    .and_then(Value::as_str)
                    .unwrap_or("https://gitlab.com")
                    .trim_end_matches('/');
                format!("{base}/oauth/token")
            } else {
                format!("https://{provider}.com/oauth/token")
            }
        });
    let cid = meta
        .get("clientId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| resolve_client_id(canon))
        .unwrap_or_else(|| {
            if canon == "iflow" {
                IFLOW_CLIENT_ID.to_string()
            } else {
                String::new()
            }
        });
    let csec = meta
        .get("clientSecret")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            let s = resolve_client_secret(canon);
            if s.is_empty() && canon == "iflow" {
                IFLOW_CLIENT_SECRET.to_string()
            } else {
                s
            }
        });

    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect),
        ("client_id", cid.as_str()),
        ("client_secret", csec.as_str()),
    ];
    if let Some(v) = code_verifier
        && !v.is_empty()
    {
        form.push(("code_verifier", v));
    }
    let parsed_token_url = reqwest::Url::parse(&token_url).map_err(|_| "Invalid OAuth token URL".to_string())?;
    if parsed_token_url.scheme() != "https" {
        return Err("OAuth token URL must use HTTPS".to_string());
    }
    let resp = client
        .post(parsed_token_url)
        .header(ACCEPT, "application/json")
        .form(&form)
        .send()
        .await
        .map_err(|e| format!("Token exchange failed: {e}"))?;
    if !resp.status().is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(format!("Token exchange failed: {text}"));
    }
    let tokens: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok(json!({
        "accessToken": tokens.get("access_token").or_else(|| tokens.get("accessToken")),
        "refreshToken": tokens.get("refresh_token").or_else(|| tokens.get("refreshToken")),
        "expiresIn": tokens.get("expires_in").or_else(|| tokens.get("expiresIn")),
        "scope": tokens.get("scope"),
    }))
}
