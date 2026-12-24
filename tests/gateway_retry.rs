use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::body::Body;
use axum::extract::Json as AxumJson;
use axum::http::StatusCode;
use axum::response::Response as AxumResponse;
use axum::routing::any;
use laravel::testing::prelude::*;
use serde_json::{Value, json};

async fn mock_upstream(AxumJson(body): AxumJson<Value>, counter: Arc<AtomicUsize>) -> AxumResponse {
    counter.fetch_add(1, Ordering::SeqCst);
    let content = body["messages"][0]["content"].as_str().unwrap_or("");
    let status = if content == "bad" {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    };
    AxumResponse::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(Body::from(json!({ "error": { "message": content } }).to_string()))
        .unwrap()
}

async fn start_mock() -> (String, Arc<AtomicUsize>) {
    let counter = Arc::new(AtomicUsize::new(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = counter.clone();
    let app = Router::new().fallback(any(move |body: AxumJson<Value>| {
        let counter = state.clone();
        async move { mock_upstream(body, counter).await }
    }));
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), counter)
}

async fn setup() -> (String, Arc<AtomicUsize>, String) {
    let (base, counter) = start_mock().await;
    app::services::storage::providers::create(&json!({
        "provider": "openai",
        "authType": "apikey",
        "apiKey": "test-secret",
        "baseUrl": format!("{base}/v1"),
        "priority": 1,
    }))
    .await
    .expect("seed provider connection");
    let record = app::services::storage::api_keys::create(&json!({ "name": "retry-test" }))
        .await
        .expect("seed api key");
    let key = record["key"].as_str().unwrap().to_string();
    (base, counter, key)
}

#[laravel::test]
async fn client_errors_are_not_retried_and_server_errors_retry_once(app: Application) {
    let (_base, counter, key) = setup().await;
    let auth = format!("Bearer {key}");

    let bad = app
        .post("/api/v1/chat/completions")
        .header("authorization", &auth)
        .json(json!({ "model": "openai/gpt-4o-mini", "messages": [{ "role": "user", "content": "bad" }] }))
        .await;
    bad.assert_status(400);
    assert_eq!(counter.load(Ordering::SeqCst), 1, "400 must not be retried");

    let err = app
        .post("/api/v1/chat/completions")
        .header("authorization", &auth)
        .json(json!({ "model": "openai/gpt-4o-mini", "messages": [{ "role": "user", "content": "err" }] }))
        .await;
    assert!(!err.status().is_success());
    assert_eq!(
        counter.load(Ordering::SeqCst),
        3,
        "500 retried once after the first 400"
    );
}
