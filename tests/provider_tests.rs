use axum::Router;
use axum::body::Body;
use axum::extract::Json as AxumJson;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response as AxumResponse;
use axum::routing::post;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

async fn login(app: &Application) -> laravel::testing::TestResponse {
    let response = app
        .post("/api/auth/login")
        .json(json!({ "password": "123456" }))
        .await;
    response.assert_ok();
    response
}

async fn start_mock_openai() -> (String, Arc<Mutex<Vec<(Option<String>, Value)>>>) {
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let state = recorded.clone();
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |headers: HeaderMap, AxumJson(body): AxumJson<Value>| {
            let state = state.clone();
            async move {
                let auth = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                let ok = auth.as_deref() == Some("Bearer good-key");
                state.lock().unwrap().push((auth, body));
                if ok {
                    AxumResponse::builder()
                        .status(StatusCode::OK)
                        .header("content-type", "application/json")
                        .body(Body::from(
                            json!({
                                "id": "chatcmpl-test",
                                "object": "chat.completion",
                                "choices": [{ "index": 0, "message": { "role": "assistant", "content": "pong" }, "finish_reason": "stop" }],
                                "usage": { "prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2 }
                            })
                            .to_string(),
                        ))
                        .unwrap()
                } else {
                    AxumResponse::builder()
                        .status(StatusCode::UNAUTHORIZED)
                        .header("content-type", "application/json")
                        .body(Body::from(
                            json!({ "error": { "message": "Invalid API key" } }).to_string(),
                        ))
                        .unwrap()
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}/v1"), recorded)
}

#[laravel::test]
async fn provider_single_batch_and_model_tests_probe_upstream_with_real_payload(app: Application) {
    let session = login(&app).await;
    let (base_url, recorded) = start_mock_openai().await;

    let good = app::services::storage::providers::create(&json!({
        "provider": "openai",
        "name": "Good Key",
        "authType": "apikey",
        "apiKey": "good-key",
        "baseUrl": base_url,
        "isActive": true,
    }))
    .await
    .unwrap();
    let bad = app::services::storage::providers::create(&json!({
        "provider": "openai",
        "name": "Bad Key",
        "authType": "apikey",
        "apiKey": "bad-key",
        "baseUrl": base_url,
        "isActive": true,
    }))
    .await
    .unwrap();

    let good_id = good["id"].as_str().unwrap();
    let bad_id = bad["id"].as_str().unwrap();

    // 1. Single connection test (valid)
    let r_good: Value = app
        .post(format!("/api/providers/{good_id}/test"))
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .json();
    assert_eq!(r_good["valid"], json!(true));
    assert_eq!(r_good["ok"], json!(true));
    assert_eq!(r_good["statusCode"], json!(200));
    assert!(r_good["latencyMs"].is_u64());

    // 2. Single connection test (invalid 401)
    let r_bad: Value = app
        .post(format!("/api/providers/{bad_id}/test"))
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .json();
    assert_eq!(r_bad["valid"], json!(false));
    assert_eq!(r_bad["ok"], json!(false));
    assert_eq!(r_bad["statusCode"], json!(401));
    assert_eq!(r_bad["diagnosis"]["type"], json!("auth_error"));
    assert_eq!(r_bad["error"], json!("Invalid API key"));

    // 3. Batch test returns summary + results matching ProviderTestResultsView
    let batch: Value = app
        .post("/api/providers/test-batch")
        .with_cookies_from(&session)
        .json(json!({ "mode": "apikey" }))
        .await
        .assert_ok()
        .json();
    assert_eq!(batch["mode"], json!("apikey"));
    assert_eq!(batch["summary"]["total"], json!(2));
    assert_eq!(batch["summary"]["passed"], json!(1));
    assert_eq!(batch["summary"]["failed"], json!(1));
    assert_eq!(batch["results"].as_array().map(Vec::len), Some(2));

    // 4. Model test probes upstream when a connection exists
    let model_res: Value = app
        .post("/api/models/test")
        .with_cookies_from(&session)
        .json(json!({ "model": "openai/gpt-4o-mini" }))
        .await
        .assert_ok()
        .json();
    assert_eq!(model_res["probed"], json!(true));
    assert_eq!(model_res["model"], json!("gpt-4o-mini"));

    // Confirm real OpenAI chat completions payload was sent with randomized bounded probe params
    {
        let calls = recorded.lock().unwrap();
        assert!(!calls.is_empty());
        let (auth, sent_body) = &calls[0];
        assert_eq!(auth.as_deref(), Some("Bearer good-key"));
        assert!(sent_body["messages"].is_array());
        let max_tokens = sent_body["max_tokens"].as_u64().expect("max_tokens should be integer");
        assert!((16..=32).contains(&max_tokens), "unexpected max_tokens: {max_tokens}");
        assert!(sent_body["stream"].is_boolean());
        assert!(sent_body["model"].is_string());
        let first_prompt = sent_body["messages"][0]["content"].as_str().unwrap_or("");
        assert!(!first_prompt.is_empty(), "probe prompt should not be empty");
    }

    // Confirm probe requests are recorded in usage history & request details for live dashboard
    let usage_logs: Value = app
        .get("/api/usage/history")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .json();
    let entries = usage_logs
        .as_array()
        .or_else(|| usage_logs.get("history").and_then(Value::as_array))
        .or_else(|| usage_logs.get("logs").and_then(Value::as_array))
        .or_else(|| usage_logs.get("entries").and_then(Value::as_array))
        .expect("usage history array");
    let model_test_entry = entries
        .iter()
        .find(|e| e.get("endpoint").and_then(Value::as_str) == Some("/api/models/test"))
        .expect("expected /api/models/test entry in usage history");
    assert_eq!(model_test_entry["provider"], json!("openai"));
    assert_eq!(model_test_entry["model"], json!("gpt-4o-mini"));
    assert_eq!(model_test_entry["status"], json!("success"));
    assert_eq!(model_test_entry["promptTokens"], json!(1));
    assert_eq!(model_test_entry["completionTokens"], json!(1));
}
