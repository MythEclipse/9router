use axum::Router;
use axum::body::Body;
use axum::extract::Json as AxumJson;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response as AxumResponse;
use axum::routing::{any, post};
use laravel::testing::prelude::*;
use serde_json::{Value, json};

async fn token_endpoint() -> AxumResponse {
    AxumResponse::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(
            json!({ "access_token": "fresh-token", "refresh_token": "next-refresh", "expires_in": 3600 }).to_string(),
        ))
        .unwrap()
}

async fn chat_upstream(uri: Uri, headers: HeaderMap, AxumJson(body): AxumJson<Value>) -> AxumResponse {
    if uri.path().ends_with("/token") {
        return token_endpoint().await;
    }
    let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
    if auth != "Bearer fresh-token" {
        return AxumResponse::builder()
            .status(StatusCode::UNAUTHORIZED)
            .header("content-type", "application/json")
            .body(Body::from(json!({ "error": "stale token" }).to_string()))
            .unwrap();
    }
    AxumResponse::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(
            json!({
                "id": "chatcmpl-refreshed",
                "object": "chat.completion",
                "model": body["model"],
                "choices": [{ "index": 0, "message": { "role": "assistant", "content": "ok after refresh" }, "finish_reason": "stop" }],
                "usage": { "prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2 }
            })
            .to_string(),
        ))
        .unwrap()
}

async fn start_mock() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new()
        .route("/token", post(token_endpoint))
        .fallback(any(chat_upstream));
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

#[laravel::test]
async fn expired_oauth_connection_is_refreshed_before_upstream_call(app: Application) {
    let base = start_mock().await;
    unsafe {
        std::env::set_var("OPENAI_OAUTH_TOKEN_URL", format!("{base}/token"));
        std::env::set_var("OPENAI_OAUTH_CLIENT_ID", "cid");
        std::env::set_var("OPENAI_OAUTH_CLIENT_SECRET", "sec");
    }
    app::services::storage::providers::create(&json!({
        "provider": "openai",
        "authType": "oauth",
        "accessToken": "stale-token",
        "refreshToken": "refresh-1",
        "expiresAt": "2020-01-01T00:00:00Z",
        "baseUrl": format!("{base}/v1"),
        "priority": 1,
    }))
    .await
    .expect("seed oauth connection");
    let record = app::services::storage::api_keys::create(&json!({ "name": "refresh-test" }))
        .await
        .expect("seed api key");
    let key = record["key"].as_str().unwrap().to_string();

    let response = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({ "model": "openai/gpt-4o-mini", "messages": [{ "role": "user", "content": "hi" }] }))
        .await;
    response
        .assert_ok()
        .assert_json_path("choices.0.message.content", json!("ok after refresh"));

    let connections = app::services::storage::providers::list().await.unwrap();
    let stored = connections.iter().find(|c| c["provider"] == json!("openai")).unwrap();
    assert_eq!(stored["accessToken"], json!("fresh-token"));
    assert_eq!(stored["refreshToken"], json!("next-refresh"));
}
