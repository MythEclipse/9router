use laravel::testing::prelude::*;
use serde_json::{Value, json};

async fn login(app: &Application) -> laravel::testing::TestResponse {
    let response = app.post("/api/auth/login").json(json!({ "password": "123456" })).await;
    response.assert_ok();
    response
}

#[laravel::test]
async fn get_oauth_authorize_and_social_authorize_persist_state(app: Application) {
    let session = login(&app).await;

    let res = app
        .get("/api/oauth/codex/authorize?redirect_uri=http://localhost:20128/callback")
        .with_cookies_from(&session)
        .await;
    res.assert_ok();
    let body: Value = res.json();
    let state = body["state"].as_str().unwrap();
    let stored = app::services::storage::kv::get("oauthStates", state).await.unwrap();
    assert!(stored.is_some(), "GET /authorize must persist oauthStates");

    let social = app
        .get("/api/oauth/kiro/social-authorize?provider=google&redirect_uri=http://localhost:20128/callback")
        .with_cookies_from(&session)
        .await;
    social.assert_ok();
    let sbody: Value = social.json();
    let sstate = sbody["state"].as_str().unwrap();
    let sstored = app::services::storage::kv::get("oauthStates", sstate).await.unwrap();
    assert!(sstored.is_some(), "GET /social-authorize must persist oauthStates");
}

#[laravel::test]
async fn oauth_bulk_import_normalizes_and_reports_per_item_results(app: Application) {
    let session = login(&app).await;

    let res = app
        .post("/api/oauth/codex/bulk-import")
        .with_cookies_from(&session)
        .json(json!({
            "accounts": [
                {
                    "access_token": "acc-1",
                    "refresh_token": "ref-1",
                    "email": "one@example.com"
                },
                {
                    "email": "missing-creds@example.com"
                }
            ]
        }))
        .await;
    res.assert_ok();
    let body: Value = res.json();
    assert_eq!(body["success"], json!(1));
    assert_eq!(body["failed"], json!(1));
    assert_eq!(body["total"], json!(2));
    assert_eq!(body["results"][0]["ok"], json!(true));
    assert_eq!(body["results"][1]["ok"], json!(false));
}

#[laravel::test]
async fn backup_import_validates_before_settings_and_is_idempotent(app: Application) {
    let session = login(&app).await;

    app.patch("/api/settings")
        .with_cookies_from(&session)
        .json(json!({ "siteName": "before-bad-import" }))
        .await
        .assert_ok();

    let bad = app
        .post("/api/backup/import")
        .with_cookies_from(&session)
        .json(json!({
            "settings": { "siteName": "should-not-stick" },
            "providerNodes": [{ "name": "evil", "baseUrl": "http://169.254.169.254/latest/meta-data/" }]
        }))
        .await;
    bad.assert_status(400);

    let settings = app.get("/api/settings").with_cookies_from(&session).await;
    settings
        .assert_ok()
        .assert_json_path("siteName", json!("before-bad-import"));

    let exported = app.get("/api/backup").with_cookies_from(&session).await;
    exported.assert_ok();
    let payload: Value = exported.json();

    app.post("/api/backup/import")
        .with_cookies_from(&session)
        .json(payload.clone())
        .await
        .assert_ok()
        .assert_json_path("ok", json!(true));

    // Re-importing the exact same backup must succeed idempotently.
    app.post("/api/backup/import")
        .with_cookies_from(&session)
        .json(payload)
        .await
        .assert_ok()
        .assert_json_path("ok", json!(true));
}

#[laravel::test]
async fn local_loopback_provider_url_is_allowed_but_metadata_is_blocked(app: Application) {
    let session = login(&app).await;

    let ok_res = app
        .post("/api/provider-nodes")
        .with_cookies_from(&session)
        .json(json!({
            "name": "ollama-local",
            "type": "openai-compatible",
            "baseUrl": "http://127.0.0.1:11434/v1"
        }))
        .await;
    ok_res.assert_status(201);

    let bad_res = app
        .post("/api/provider-nodes")
        .with_cookies_from(&session)
        .json(json!({
            "name": "meta-ssrf",
            "type": "openai-compatible",
            "baseUrl": "http://169.254.169.254/latest/meta-data/"
        }))
        .await;
    bad_res.assert_status(400);
}

#[laravel::test]
async fn providers_test_returns_ok_false_when_unconfigured_and_missing_routes_exist(app: Application) {
    let session = login(&app).await;

    app.post("/api/providers/test")
        .with_cookies_from(&session)
        .json(json!({ "provider": "openai" }))
        .await
        .assert_ok()
        .assert_json_path("ok", json!(false))
        .assert_json_path("valid", json!(false))
        .assert_json_path("known", json!(true));

    app.get("/api/providers/kilo/free-models")
        .with_cookies_from(&session)
        .await
        .assert_ok();

    app.get("/api/providers/web-login")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("supported", json!(false));

    app.post("/api/providers/web-login")
        .with_cookies_from(&session)
        .json(json!({ "provider": "openai" }))
        .await
        .assert_status(501);

    app.post("/api/tunnel/tailscale-install")
        .with_cookies_from(&session)
        .json(json!({}))
        .await
        .assert_ok()
        .assert_see("event: error");

    app.get("/api/cli-tools/antigravity-mitm")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("running", json!(false));

    app.put("/api/cli-tools/antigravity-mitm/alias")
        .with_cookies_from(&session)
        .json(json!({ "tool": "antigravity", "mappings": { "claude": "anthropic/claude-sonnet-4" } }))
        .await
        .assert_ok()
        .assert_json_path("ok", json!(true));

    app.get("/api/cli-tools/antigravity-mitm/alias?tool=antigravity")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_json_path("aliases.claude", json!("anthropic/claude-sonnet-4"));
}

#[laravel::test]
async fn api_key_access_restricted_blocks_unlisted_models(_app: Application) {
    let key = app::services::storage::api_keys::create(&json!({
        "name": "restricted",
        "access": { "restricted": true, "allow": ["openai/gpt-4o-mini"] },
    }))
    .await
    .unwrap();

    assert!(app::services::gateway::chat::model_allowed(&key, "openai/gpt-4o-mini"));
    assert!(!app::services::gateway::chat::model_allowed(&key, "openai/gpt-4o"));
}
