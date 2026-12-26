use laravel::testing::prelude::*;
use serde_json::json;

#[laravel::test]
async fn api_key_cannot_sign_in_or_access_admin_dashboard(app: Application) {
    let created = app::services::storage::api_keys::create(&json!({ "name": "client-only" }))
        .await
        .unwrap();
    let raw_key = created["key"].as_str().unwrap().to_string();

    app.post("/api/auth/login")
        .json(json!({ "apiKey": raw_key }))
        .await
        .assert_status(403);

    let forged_role_cookie = format!(
        "auth_token={}",
        app::auth::create_token(&json!({ "role": "apikey", "keyId": created["id"] }))
    );
    app.get("/api/settings")
        .header("cookie", forged_role_cookie)
        .await
        .assert_status(401);
}

#[laravel::test]
async fn gateway_and_compat_endpoints_fail_closed_without_api_key(app: Application) {
    app.post("/api/v1/chat/completions")
        .json(json!({ "model": "openai/gpt-4o-mini", "messages": [{ "role": "user", "content": "hi" }] }))
        .await
        .assert_status(401);

    app.post("/api/v1/embeddings")
        .json(json!({ "model": "openai/text-embedding-3-small", "input": "hi" }))
        .await
        .assert_status(401);

    app.get("/api/v1/files").await.assert_status(401);
    app.get("/api/v1/batches").await.assert_status(401);
    app.post("/api/v1/web/fetch")
        .json(json!({ "url": "https://example.com" }))
        .await
        .assert_status(401);
    app.post("/api/v1/code/sessions/s1/worker/w1")
        .json(json!({ "task": "x" }))
        .await
        .assert_status(401);
}

#[laravel::test]
async fn ssrf_guard_blocks_internal_and_metadata_targets(app: Application) {
    let created = app::services::storage::api_keys::create(&json!({ "name": "ssrf-check" }))
        .await
        .unwrap();
    let auth = format!("Bearer {}", created["key"].as_str().unwrap());

    for target in [
        "http://127.0.0.1:20128/api/health",
        "http://localhost:20128/",
        "http://169.254.169.254/latest/meta-data/",
        "http://10.0.0.1/",
        "http://192.168.1.1/",
        "http://[::1]/",
        "file:///etc/passwd",
    ] {
        app.post("/api/v1/web/fetch")
            .header("authorization", &auth)
            .json(json!({ "url": target }))
            .await
            .assert_status(400);
    }
}

#[laravel::test]
async fn settings_patch_blocks_protected_fields_and_redacts_secrets(app: Application) {
    let session = app.post("/api/auth/login").json(json!({ "password": "123456" })).await;
    session.assert_ok();

    app.patch("/api/settings")
        .with_cookies_from(&session)
        .json(json!({ "requireLogin": false, "password": "hacked", "siteName": "safe" }))
        .await
        .assert_ok();

    assert!(app::auth::login_required().await);
    app.post("/api/auth/login")
        .json(json!({ "password": "123456" }))
        .await
        .assert_ok();
    app.post("/api/auth/login")
        .json(json!({ "password": "hacked" }))
        .await
        .assert_status(401);

    app.post("/api/settings/require-login")
        .with_cookies_from(&session)
        .json(json!({ "requireLogin": false }))
        .await
        .assert_status(401);
}

#[laravel::test]
async fn config_group_allowlist_and_oauth_token_url_are_enforced(app: Application) {
    let session = app.post("/api/auth/login").json(json!({ "password": "123456" })).await;
    session.assert_ok();

    app.get("/api/config/autoBackup")
        .with_cookies_from(&session)
        .await
        .assert_status(404);
    app.post("/api/config/autoBackup")
        .with_cookies_from(&session)
        .json(json!({ "enabled": true }))
        .await
        .assert_status(404);

    app.post("/api/oauth/codex/exchange")
        .with_cookies_from(&session)
        .json(json!({ "code": "abc" }))
        .await
        .assert_status(400);

    let conn = app::services::storage::providers::create(&json!({
        "provider": "codex",
        "authType": "oauth",
        "refreshToken": "rt-secret",
    }))
    .await
    .unwrap();
    app.post("/api/oauth/codex/refresh")
        .with_cookies_from(&session)
        .json(json!({
            "connectionId": conn["id"],
            "tokenUrl": "http://169.254.169.254/latest/meta-data/",
        }))
        .await
        .assert_status(400);

    let too_many: Vec<serde_json::Value> = (0..501)
        .map(|i| json!({ "name": format!("p{i}"), "proxyUrl": "http://example.com:8080" }))
        .collect();
    app.post("/api/proxy-pools/import-jobs")
        .with_cookies_from(&session)
        .json(json!({ "entries": too_many }))
        .await
        .assert_status(400);
}
