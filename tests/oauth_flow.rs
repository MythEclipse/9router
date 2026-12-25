use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use axum::response::Response as AxumResponse;
use axum::routing::post;
use laravel::testing::prelude::*;
use serde_json::{Value, json};

async fn token_mock() -> AxumResponse {
    let payload = json!({
        "access_token": "tok-123",
        "refresh_token": "ref-456",
        "expires_in": 3600,
        "token_type": "Bearer",
    });
    AxumResponse::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(payload.to_string()))
        .unwrap()
}

async fn start_token_mock() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().route("/token", post(token_mock));
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}/token")
}

async fn login(app: &Application) -> laravel::testing::TestResponse {
    let response = app.post("/api/auth/login").json(json!({ "password": "123456" })).await;
    response.assert_ok();
    response
}

#[laravel::test]
async fn oauth_authorize_callback_poll_and_refresh(app: Application) {
    let token_url = start_token_mock().await;
    let session = login(&app).await;

    app.get("/api/oauth/codex")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("provider", json!("codex"));

    let started = app
        .post("/api/oauth/codex/authorize")
        .with_cookies_from(&session)
        .json(json!({
            "clientId": "cid",
            "clientSecret": "sec",
            "authorizeUrl": "https://example.com/oauth/authorize",
            "tokenUrl": token_url,
            "redirectUri": "http://127.0.0.1:20128/cb",
            "scopes": "openid profile",
        }))
        .await;
    started.assert_ok();
    let body: Value = started.json();
    let state = body["state"].as_str().unwrap().to_string();
    let authorize = body["authorizeUrl"].as_str().unwrap();
    assert!(authorize.contains("client_id=cid"));
    assert!(authorize.contains(&format!("state={state}")));

    app.post("/api/oauth/codex/poll")
        .with_cookies_from(&session)
        .json(json!({ "state": state }))
        .await
        .assert_ok()
        .assert_json_path("status", json!("pending"));

    let callback = app
        .post("/api/oauth/codex/callback")
        .with_cookies_from(&session)
        .json(json!({ "code": "auth-code", "state": state }))
        .await;
    callback.assert_status(201);
    let created: Value = callback.json();
    assert_eq!(created["ok"], json!(true));
    assert!(created["connection"].get("accessToken").is_none());
    let connection_id = created["connection"]["id"].as_str().unwrap().to_string();

    app.post("/api/oauth/codex/poll")
        .with_cookies_from(&session)
        .json(json!({ "state": state }))
        .await
        .assert_ok()
        .assert_json_path("status", json!("unknown"));

    app.post("/api/oauth/codex/refresh")
        .with_cookies_from(&session)
        .json(json!({
            "connectionId": connection_id,
            "clientId": "cid",
            "clientSecret": "sec",
            "tokenUrl": token_url,
        }))
        .await
        .assert_ok()
        .assert_json_path("ok", json!(true));
}

#[laravel::test]
async fn oauth_builtin_providers_and_callback_page(app: Application) {
    let session = login(&app).await;

    for provider in [
        "claude",
        "codex",
        "antigravity",
        "gemini-cli",
        "github",
        "kiro",
        "kimi",
        "kilocode",
        "nous",
        "glm",
        "zed",
    ] {
        app.get(format!("/api/oauth/{provider}"))
            .with_cookies_from(&session)
            .await
            .assert_ok()
            .assert_json_path("configured", json!(true));
    }

    for provider in [
        "claude",
        "codex",
        "antigravity",
        "gemini-cli",
        "gitlab",
        "iflow",
        "cline",
        "perchai",
        "zed",
    ] {
        let resp = app
            .get(format!(
                "/api/oauth/{provider}/authorize?redirect_uri=http://localhost:20128/callback"
            ))
            .with_cookies_from(&session)
            .await;
        resp.assert_ok();
        let data: Value = resp.json();
        assert!(
            data["authUrl"].as_str().is_some_and(|u| u.starts_with("https://")),
            "missing authUrl for {provider}"
        );
        assert!(
            data["state"].as_str().is_some_and(|s| !s.is_empty()),
            "missing state for {provider}"
        );
    }

    // Kiro SSRF protection rejects invalid AWS region
    app.get("/api/oauth/kiro/device-code?region=evil.com/x")
        .with_cookies_from(&session)
        .await
        .assert_status(400)
        .assert_json_path("error", json!("Invalid region"));

    // Dynamic-port local proxy lifecycle
    let started = app.get("/api/oauth/trae/start-proxy").with_cookies_from(&session).await;
    started.assert_ok();
    let sdata: Value = started.json();
    assert_eq!(sdata["success"], json!(true));
    app.post("/api/oauth/trae/register-session")
        .with_cookies_from(&session)
        .json(json!({ "state": "test-state-1" }))
        .await
        .assert_ok()
        .assert_json_path("success", json!(true));
    app.get("/api/oauth/trae/poll-status?state=test-state-1")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("status", json!("pending"));
    app.get("/api/oauth/trae/stop-proxy")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("success", json!(true));

    // /callback self-contained OAuth relay page
    app.get("/callback").await.assert_ok().assert_see("oauth_callback");
}

#[test]
fn zed_rsa_and_xiaomi_x25519_roundtrip() {
    use aes_gcm::aead::{Aead, KeyInit};
    use aes_gcm::{Aes256Gcm, Nonce};
    use aws_lc_rs::encoding::{AsDer, PublicKeyX509Der};
    use aws_lc_rs::rsa::{
        OAEP_SHA256_MGF1SHA256, OaepPublicEncryptingKey, PublicEncryptingKey, PublicKey as RsaPublicKey,
    };
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use sha2::{Digest, Sha256};
    use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519Secret};

    // Zed RSA-2048 OAEP round-trip
    let (pub_b64, priv_b64) = app::services::oauth::providers::generate_zed_rsa_keypair().unwrap();
    let pub_der = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(pub_b64)
        .unwrap();
    let pk = RsaPublicKey::from_der(&pub_der).unwrap();
    let spki = AsDer::<PublicKeyX509Der>::as_der(&pk).unwrap();
    let enc_key = PublicEncryptingKey::from_der(spki.as_ref()).unwrap();
    let oaep_key = OaepPublicEncryptingKey::new(enc_key).unwrap();
    let mut ciphertext = vec![0u8; oaep_key.ciphertext_size()];
    let cipher = oaep_key
        .encrypt(&OAEP_SHA256_MGF1SHA256, b"zed-secret-token", &mut ciphertext, None)
        .unwrap();
    let enc_b64 = STANDARD.encode(cipher);
    let decrypted = app::services::oauth::providers::decrypt_zed_access_token(&enc_b64, &priv_b64).unwrap();
    assert_eq!(decrypted, "zed-secret-token");

    // Xiaomi MiMo X25519 + AES-256-GCM round-trip
    let (spki_b64, client_priv) = app::services::oauth::providers::generate_xiaomi_keypair();
    let spki = STANDARD.decode(spki_b64).unwrap();
    assert_eq!(spki.len(), 44);
    let client_pub_bytes: [u8; 32] = spki[12..44].try_into().unwrap();
    let client_pub = X25519PublicKey::from(client_pub_bytes);

    let eph_secret = X25519Secret::random_from_rng(rand::rngs::OsRng);
    let eph_pub = X25519PublicKey::from(&eph_secret);
    let shared = eph_secret.diffie_hellman(&client_pub);
    let key = Sha256::digest(shared.as_bytes());
    let aes = Aes256Gcm::new_from_slice(&key).unwrap();
    let mut nonce_bytes = [0u8; 12];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut nonce_bytes);
    let payload_json = br#"{"uid":"u1","sk":"sk-test-123"}"#;
    let ct = aes
        .encrypt(Nonce::from_slice(&nonce_bytes), payload_json.as_ref())
        .unwrap();

    let mut wire = Vec::new();
    wire.extend_from_slice(&nonce_bytes);
    wire.extend_from_slice(eph_pub.as_bytes());
    wire.extend_from_slice(&ct);
    let decoded =
        app::services::oauth::providers::decrypt_xiaomi_callback(&client_priv, &STANDARD.encode(wire)).unwrap();
    assert_eq!(decoded["uid"], "u1");
    assert_eq!(decoded["sk"], "sk-test-123");
}
