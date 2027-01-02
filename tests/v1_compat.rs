use axum::Router;
use axum::body::Body;
use axum::extract::Json as AxumJson;
use axum::http::{StatusCode, Uri};
use axum::response::Response as AxumResponse;
use axum::routing::any;
use laravel::testing::prelude::*;
use serde_json::{Value, json};

async fn mock_upstream(_uri: Uri, AxumJson(body): AxumJson<Value>) -> AxumResponse {
    let model = body.get("model").and_then(Value::as_str).unwrap_or("unknown");
    let stream = body.get("stream").and_then(Value::as_bool).unwrap_or(false);
    if stream {
        let chunk = json!({
            "id": "chatcmpl-mock", "object": "chat.completion.chunk", "created": 1, "model": model,
            "choices": [{ "index": 0, "delta": { "role": "assistant", "content": "hello stream" }, "finish_reason": null }],
        });
        let finish = json!({
            "id": "chatcmpl-mock", "object": "chat.completion.chunk", "created": 1, "model": model,
            "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }],
            "usage": { "prompt_tokens": 2, "completion_tokens": 3, "total_tokens": 5 },
        });
        let payload = format!("data: {chunk}\n\ndata: {finish}\n\ndata: [DONE]\n\n");
        return AxumResponse::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(payload))
            .unwrap();
    }
    let payload = json!({
        "id": "chatcmpl-mock", "object": "chat.completion", "created": 1, "model": model,
        "choices": [{ "index": 0, "message": { "role": "assistant", "content": "hello from openai" }, "finish_reason": "stop" }],
        "usage": { "prompt_tokens": 7, "completion_tokens": 8, "total_tokens": 15 },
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

async fn seed_openai(base: &str) {
    app::services::storage::providers::create(&json!({
        "provider": "openai",
        "authType": "apikey",
        "apiKey": "test-secret",
        "baseUrl": format!("{base}/v1"),
        "priority": 1,
    }))
    .await
    .expect("seed provider connection");
}

async fn seed_key() -> String {
    let record = app::services::storage::api_keys::create(&json!({ "name": "compat-test" }))
        .await
        .expect("seed api key");
    record["key"].as_str().unwrap().to_string()
}

#[laravel::test]
async fn v1beta_generate_content_and_stream(app: Application) {
    let base = start_mock().await;
    seed_openai(&base).await;
    app::services::gateway::model_catalog::put_provider_cache(
        "openai",
        vec![json!({ "id": "gpt-4o-mini", "name": "GPT-4o mini" })],
    )
    .await;
    let key = seed_key().await;

    let response = app
        .post("/api/v1beta/models/gpt-4o-mini:generateContent")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "contents": [{ "role": "user", "parts": [{ "text": "hi" }] }],
            "generationConfig": { "temperature": 0.2, "maxOutputTokens": 64 },
        }))
        .await;
    response
        .assert_ok()
        .assert_json_path("candidates.0.content.parts.0.text", json!("hello stream"))
        .assert_json_path("usageMetadata.totalTokenCount", json!(5));

    let streamed = app
        .post("/api/v1beta/models/gpt-4o-mini:streamGenerateContent")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "contents": [{ "role": "user", "parts": [{ "text": "hi" }] }],
        }))
        .await;
    streamed.assert_ok().assert_see("hello stream").assert_see("STOP");
}

#[laravel::test]
async fn v1beta_models_and_audio_voices(app: Application) {
    app::services::gateway::model_catalog::put_provider_cache(
        "openai",
        vec![json!({ "id": "gpt-4o-mini", "name": "GPT-4o mini" })],
    )
    .await;
    let response = app.get("/api/v1beta/models").await;
    response.assert_ok().assert_see("models/openai/gpt-4o-mini");

    let voices = app.get("/api/v1/audio/voices").await;
    voices.assert_ok().assert_json_path("voices.0.id", json!("alloy"));
}

#[laravel::test]
async fn count_tokens_estimates_input(app: Application) {
    let response = app
        .post("/api/v1/messages/count_tokens")
        .json(json!({
            "model": "gpt-4o-mini",
            "system": "You are helpful.",
            "messages": [{ "role": "user", "content": "Hello world from 9router" }],
        }))
        .await;
    let body: Value = response.assert_ok().json();
    let tokens = body["input_tokens"].as_i64().unwrap();
    assert!(tokens >= 4, "expected at least 4 tokens, got {tokens}");
}

#[laravel::test]
async fn files_and_batches_lifecycle(app: Application) {
    let key = seed_key().await;
    let auth = format!("Bearer {key}");
    let file = app
        .post("/api/v1/files")
        .header("authorization", &auth)
        .json(json!({
            "filename": "batch.jsonl",
            "purpose": "batch",
            "content": "{\"custom_id\":\"1\"}\n{\"custom_id\":\"2\"}\n",
        }))
        .await;
    file.assert_ok()
        .assert_json_path("object", json!("file"))
        .assert_json_path("filename", json!("batch.jsonl"));
    let file_id = file.json()["id"].as_str().unwrap().to_string();

    app.get("/api/v1/files")
        .header("authorization", &auth)
        .await
        .assert_ok()
        .assert_json_path("data.0.id", json!(file_id));

    app.get(format!("/api/v1/files/{file_id}"))
        .header("authorization", &auth)
        .await
        .assert_ok()
        .assert_json_path("id", json!(file_id));

    let batch = app
        .post("/api/v1/batches")
        .header("authorization", &auth)
        .json(json!({ "input_file_id": file_id, "endpoint": "/v1/chat/completions" }))
        .await;
    batch
        .assert_ok()
        .assert_json_path("object", json!("batch"))
        .assert_json_path("status", json!("validating"))
        .assert_json_path("request_counts.total", json!(2));
    let batch_id = batch.json()["id"].as_str().unwrap().to_string();

    app.post(format!("/api/v1/batches/{batch_id}/cancel"))
        .header("authorization", &auth)
        .await
        .assert_ok()
        .assert_json_path("status", json!("cancelled"));

    app.delete(format!("/api/v1/batches/{batch_id}"))
        .header("authorization", &auth)
        .await
        .assert_ok()
        .assert_json_path("deleted", json!(true));

    app.delete(format!("/api/v1/files/{file_id}"))
        .header("authorization", &auth)
        .await
        .assert_ok()
        .assert_json_path("deleted", json!(true));
}

#[laravel::test]
async fn responses_compact_and_models_info(app: Application) {
    let base = start_mock().await;
    seed_openai(&base).await;
    app::services::gateway::model_catalog::put_provider_cache(
        "openai",
        vec![json!({ "id": "gpt-4o-mini", "name": "GPT-4o mini" })],
    )
    .await;
    let key = seed_key().await;

    let compact = app
        .post("/api/v1/responses/compact")
        .header("authorization", format!("Bearer {key}"))
        .json(json!({
            "model": "gpt-4o-mini",
            "input": [{ "role": "user", "content": "summarize this" }],
        }))
        .await;
    compact.assert_ok();

    let info = app.get("/api/v1/models/info").await;
    info.assert_ok()
        .assert_json_path("object", json!("list"))
        .assert_json_path("data.0.object", json!("model"));
}

#[laravel::test]
async fn web_fetch_validates_url(app: Application) {
    let key = seed_key().await;
    let auth = format!("Bearer {key}");
    app.post("/api/v1/web/fetch").json(json!({})).await.assert_status(401);
    app.post("/api/v1/web/fetch")
        .header("authorization", &auth)
        .json(json!({}))
        .await
        .assert_status(400);
    app.post("/api/v1/web/fetch")
        .header("authorization", &auth)
        .json(json!({ "url": "http://127.0.0.1:20128/api/health" }))
        .await
        .assert_status(400);
    app.post("/api/v1/web/fetch")
        .header("authorization", &auth)
        .json(json!({ "url": "http://169.254.169.254/latest/meta-data/" }))
        .await
        .assert_status(400);
}

#[laravel::test]
async fn video_stream_code_session_and_api_chat_endpoints(app: Application) {
    let base = start_mock().await;
    seed_openai(&base).await;
    app::services::gateway::model_catalog::put_provider_cache(
        "openai",
        vec![json!({ "id": "gpt-4o-mini", "name": "GPT-4o mini" })],
    )
    .await;
    let created = app::services::storage::api_keys::create(&json!({ "name": "video" }))
        .await
        .unwrap();
    let auth = format!("Bearer {}", created["key"].as_str().unwrap());

    app.post("/api/v1/videos/generations")
        .header("authorization", &auth)
        .json(json!({ "model": "openai/gpt-4o-mini", "prompt": "a cat" }))
        .await
        .assert_ok();
    app.get("/api/v1/videos/chatcmpl-mock")
        .header("authorization", &auth)
        .await
        .assert_ok();
    app.get("/api/v1/videos/missing")
        .header("authorization", &auth)
        .await
        .assert_status(404);
    app.get("/api/v1/streams/missing")
        .header("authorization", &auth)
        .await
        .assert_status(404);

    app.post("/api/v1/code/sessions/s1/worker/w1")
        .header("authorization", &auth)
        .json(json!({ "task": "build" }))
        .await
        .assert_status(202)
        .assert_json_path("status", json!("accepted"));

    app.post("/api/v1/api/chat")
        .header("authorization", &auth)
        .json(json!({ "model": "openai/gpt-4o-mini", "messages": [{ "role": "user", "content": "hi" }] }))
        .await
        .assert_ok();

    let models = app.get("/api/v1/models?kind=llm").await;
    models.assert_ok().assert_see("openai/gpt-4o-mini");

    app::services::storage::combos::create(&json!({
        "name": "ATLAS",
        "models": ["openai/gpt-4o-mini"],
    }))
    .await
    .unwrap();
    app.get("/api/v1/models/ATLAS")
        .await
        .assert_ok()
        .assert_json_path("id", json!("ATLAS"))
        .assert_json_path("owned_by", json!("combo"));
    app.get("/api/v1/models/info").await.assert_ok();
}

#[laravel::test]
async fn gateway_records_request_details_and_access_events(app: Application) {
    let base = start_mock().await;
    seed_openai(&base).await;
    let created = app::services::storage::api_keys::create(&json!({ "name": "details" }))
        .await
        .unwrap();
    let auth = format!("Bearer {}", created["key"].as_str().unwrap());
    app.post("/api/v1/chat/completions")
        .header("authorization", &auth)
        .json(json!({ "model": "openai/gpt-4o-mini", "messages": [{ "role": "user", "content": "hi" }] }))
        .await
        .assert_ok();

    let session = app.post("/api/auth/login").json(json!({ "password": "123456" })).await;
    session.assert_ok();
    app.get("/api/request-details")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_see("openai/gpt-4o-mini");
    app.get("/api/access-events")
        .with_cookies_from(&session)
        .await
        .assert_ok()
        .assert_see("/api/request-details");
}

#[laravel::test]
async fn v1_v1_messages_alias_routes_to_messages_handler(app: Application) {
    let base = start_mock().await;
    seed_openai(&base).await;
    let created = app::services::storage::api_keys::create(&json!({ "name": "claude-alias" }))
        .await
        .unwrap();
    let key = created["key"].as_str().unwrap();
    app.post("/v1/v1/messages")
        .header("x-api-key", key)
        .header("anthropic-version", "2023-06-01")
        .json(json!({
            "model": "openai/gpt-4o-mini",
            "max_tokens": 16,
            "messages": [{ "role": "user", "content": "hi" }]
        }))
        .await
        .assert_ok()
        .assert_json_path("type", json!("message"));
}
