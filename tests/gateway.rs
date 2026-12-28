use axum::Router;
use axum::body::Body;
use axum::extract::Json as AxumJson;
use axum::http::{StatusCode, Uri};
use axum::response::Response as AxumResponse;
use axum::routing::any;
use laravel::testing::prelude::*;
use serde_json::{Value, json};

async fn mock_upstream(uri: Uri, AxumJson(body): AxumJson<Value>) -> AxumResponse {
    let path = uri.path();
    let model = body.get("model").and_then(Value::as_str).unwrap_or("unknown");
    let stream = body.get("stream").and_then(Value::as_bool).unwrap_or(false);

    if path.ends_with("/embeddings") {
        let payload = json!({
            "object": "list",
            "data": [{ "object": "embedding", "index": 0, "embedding": [0.1, 0.2] }],
            "model": model,
            "usage": { "prompt_tokens": 1, "total_tokens": 1 },
        });
        return AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/json")
            .body(Body::from(payload.to_string()))
            .unwrap();
    }

    if path.contains(":generateContent") || path.contains(":streamGenerateContent") {
        let payload = json!({
            "candidates": [{
                "content": { "role": "model", "parts": [{ "text": "hello from gemini" }] },
                "finishReason": "STOP",
            }],
            "usageMetadata": {
                "promptTokenCount": 3,
                "candidatesTokenCount": 4,
                "cachedContentTokenCount": 2,
            },
        });
        return AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/json")
            .body(Body::from(payload.to_string()))
            .unwrap();
    }

    if path.ends_with("/messages") {
        let payload = json!({
            "id": "msg_mock",
            "type": "message",
            "role": "assistant",
            "model": model,
            "content": [{ "type": "text", "text": "hello from claude" }],
            "stop_reason": "end_turn",
            "usage": {
                "input_tokens": 5,
                "output_tokens": 6,
                "cache_read_input_tokens": 2,
                "cache_creation_input_tokens": 1,
            },
        });
        return AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/json")
            .body(Body::from(payload.to_string()))
            .unwrap();
    }

    if stream {
        let chunk = json!({
            "id": "chatcmpl-mock",
            "object": "chat.completion.chunk",
            "created": 1,
            "model": model,
            "choices": [{ "index": 0, "delta": { "role": "assistant", "content": "hello from openai" }, "finish_reason": null }],
        });
        let mut finish = json!({
            "id": "chatcmpl-mock",
            "object": "chat.completion.chunk",
            "created": 1,
            "model": model,
            "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }],
        });
        if body
            .pointer("/stream_options/include_usage")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            finish["usage"] = json!({
                "prompt_tokens": 0,
                "prompt_tokens_details": { "cached_tokens": 2 },
                "completion_tokens": 3,
                "total_tokens": 5,
            });
        }
        let body = format!("data: {chunk}\n\ndata: {finish}\n\ndata: [DONE]\n\n");
        return AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(body))
            .unwrap();
    }

    let payload = json!({
        "id": "chatcmpl-mock",
        "object": "chat.completion",
        "created": 1,
        "model": model,
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": "hello from openai" },
            "finish_reason": "stop",
        }],
        "usage": {
            "prompt_tokens": 7,
            "prompt_tokens_details": { "cached_tokens": 2 },
            "completion_tokens": 8,
            "total_tokens": 15,
        },
    });
    AxumResponse::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(payload.to_string()))
        .unwrap()
}

async fn start_mock() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().fallback(any(mock_upstream));
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

async fn seed_provider(provider: &str, base_url: &str) {
    app::services::storage::providers::create(&json!({
        "provider": provider,
        "authType": "apikey",
        "apiKey": "test-secret",
        "baseUrl": base_url,
        "priority": 1,
    }))
    .await
    .expect("seed provider connection");
}

async fn seed_key() -> String {
    let record = app::services::storage::api_keys::create(&json!({ "name": "gateway-test" }))
        .await
        .expect("seed api key");
    record["key"].as_str().unwrap().to_string()
}

#[laravel::test]
async fn openai_chat_passthrough_and_usage(app: Application) {
    let base = start_mock().await;
    seed_provider("openai", &format!("{base}/v1")).await;
    let key = seed_key().await;

    let response = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await;
    response
        .assert_ok()
        .assert_json_path("choices.0.message.content", json!("hello from openai"));

    let usage = app::services::storage::usage::totals().await.unwrap();
    assert_eq!(usage["requests"], json!(1));
    assert_eq!(usage["promptTokens"], json!(2));
    assert_eq!(usage["completionTokens"], json!(3));
    let stats = app::http::handlers::usage::stats_payload(None).await.unwrap();
    assert_eq!(stats["totalCompletionTokens"], usage["completionTokens"]);
    let recent = app::services::storage::usage::recent(1).await.unwrap();
    assert_eq!(recent[0]["cachedTokens"], json!(2));
}

#[laravel::test]
async fn openai_chat_streaming(app: Application) {
    let base = start_mock().await;
    seed_provider("openai", &format!("{base}/v1")).await;
    let key = seed_key().await;

    let response = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "stream": true,
            "stream_options": {},
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await;
    response
        .assert_ok()
        .assert_see("hello from openai")
        .assert_see("[DONE]");

    let recent = app::services::storage::usage::recent(1).await.unwrap();
    assert_eq!(recent[0]["promptTokens"], json!(2));
    assert_eq!(recent[0]["completionTokens"], json!(3));
    assert_eq!(recent[0]["cachedTokens"], json!(2));
}

#[laravel::test]
async fn claude_messages_round_trip(app: Application) {
    let base = start_mock().await;
    seed_provider("claude", &base).await;
    let key = seed_key().await;

    let response = app
        .post("/api/v1/messages")
        .header("x-api-key", &key)
        .json(json!({
            "model": "claude/claude-sonnet-4",
            "max_tokens": 128,
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await;
    response
        .assert_ok()
        .assert_json_path("type", json!("message"))
        .assert_json_path("content.0.text", json!("hello from claude"))
        .assert_json_path("usage.input_tokens", json!(5))
        .assert_json_path("usage.cache_read_input_tokens", json!(2));
    let recent = app::services::storage::usage::recent(1).await.unwrap();
    assert_eq!(recent[0]["promptTokens"], json!(8));
    assert_eq!(recent[0]["cachedTokens"], json!(2));
}

#[laravel::test]
async fn gemini_upstream_translates_to_openai(app: Application) {
    let base = start_mock().await;
    seed_provider("gemini", &format!("{base}/v1beta/models")).await;
    let key = seed_key().await;

    let response = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "gemini/gemini-2.0-flash",
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await;
    response
        .assert_ok()
        .assert_json_path("choices.0.message.content", json!("hello from gemini"));
    let recent = app::services::storage::usage::recent(1).await.unwrap();
    assert_eq!(recent[0]["promptTokens"], json!(3));
    assert_eq!(recent[0]["cachedTokens"], json!(2));
}

#[laravel::test]
async fn combo_usage_identifies_requested_combo_and_resolved_provider(app: Application) {
    let base = start_mock().await;
    seed_provider("openai", &format!("{base}/v1")).await;
    let key = seed_key().await;
    app::services::storage::combos::create(&json!({
        "name": "preferred-chat",
        "kind": "fallback",
        "models": ["openai/gpt-4o-mini"],
    }))
    .await
    .unwrap();

    app.post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "preferred-chat",
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await
        .assert_ok();

    let stats = app::http::handlers::usage::stats_payload(None).await.unwrap();
    let request = &stats["recentRequests"][0];
    assert_eq!(request["requestedModel"], json!("preferred-chat"));
    assert_eq!(request["isCombo"], json!(true));
    assert_eq!(request["provider"], json!("openai"));
    assert_eq!(request["model"], json!("openai/gpt-4o-mini"));
}

#[laravel::test]
async fn invalid_api_key_is_rejected(app: Application) {
    app.post("/api/v1/chat/completions")
        .header("authorization", "Bearer sk-invalid")
        .json(json!({ "model": "openai/gpt-4o-mini", "messages": [] }))
        .await
        .assert_unauthorized();
}

#[laravel::test]
async fn combo_resolves_members_in_order(app: Application) {
    let base = start_mock().await;
    seed_provider("openai", &format!("{base}/v1")).await;
    let key = seed_key().await;
    app::services::storage::combos::create(&json!({
        "name": "fast-combo",
        "models": ["openai/gpt-4o-mini"],
    }))
    .await
    .unwrap();

    let response = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "fast-combo",
            "messages": [{ "role": "user", "content": "hi" }],
        }))
        .await;
    response
        .assert_ok()
        .assert_json_path("choices.0.message.content", json!("hello from openai"));
}

#[laravel::test]
async fn embeddings_passthrough_uses_provider_connection(app: Application) {
    let base = start_mock().await;
    seed_provider("openai", &format!("{base}/v1")).await;
    let key = seed_key().await;

    let response = app
        .post("/api/v1/embeddings")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({ "model": "openai/text-embedding-3-small", "input": "hello" }))
        .await;
    response
        .assert_ok()
        .assert_json_path("object", json!("list"))
        .assert_json_path("data.0.embedding.0", json!(0.1));
}

#[laravel::test]
async fn models_endpoint_lists_registry_and_combos(app: Application) {
    app::services::gateway::model_catalog::put_provider_cache(
        "openai",
        vec![json!({ "id": "gpt-4o-mini", "name": "GPT-4o mini" })],
    )
    .await;
    app::services::storage::combos::create(&json!({ "name": "my-combo", "models": [] }))
        .await
        .unwrap();
    let response = app.get("/api/v1/models").await;
    response
        .assert_ok()
        .assert_json_path("object", json!("list"))
        .assert_see("openai/gpt-4o-mini")
        .assert_see("my-combo");
}
