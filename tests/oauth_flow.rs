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
