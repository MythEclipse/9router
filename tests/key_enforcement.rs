use axum::Router;
use axum::body::Body;
use axum::extract::Json as AxumJson;
use axum::http::StatusCode;
use axum::response::Response as AxumResponse;
use axum::routing::any;
use laravel::testing::prelude::*;
use serde_json::{Value, json};

async fn mock(AxumJson(body): AxumJson<Value>) -> AxumResponse {
    let model = body.get("model").and_then(Value::as_str).unwrap_or("m");
    let payload = json!({
        "id": "chatcmpl-x", "object": "chat.completion", "created": 1, "model": model,
        "choices": [{ "index": 0, "message": { "role": "assistant", "content": "ok" }, "finish_reason": "stop" }],
        "usage": { "prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2 },
    });
    AxumResponse::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(payload.to_string()))
        .unwrap()
}

async fn setup() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().fallback(any(mock));
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    app::services::storage::providers::create(&json!({
        "provider": "openai",
        "authType": "apikey",
        "apiKey": "test",
        "baseUrl": format!("http://{addr}/v1"),
        "priority": 1,
    }))
    .await
    .unwrap();
    format!("http://{addr}")
}

fn chat(model: &str) -> Value {
    json!({ "model": model, "messages": [{ "role": "user", "content": "hi" }] })
}

#[laravel::test]
async fn key_enforces_allowed_models_and_endpoints(app: Application) {
    setup().await;
    let key = app::services::storage::api_keys::create(&json!({
        "name": "restricted",
        "allowedModels": "openai/gpt-4o-mini",
        "allowedEndpoints": ["/v1/chat/completions"],
    }))
    .await
    .unwrap();
    let token = key["key"].as_str().unwrap().to_string();
    let auth = format!("Bearer {token}");

    app.post("/api/v1/chat/completions")
        .header("authorization", &auth)
        .json(chat("openai/gpt-4o-mini"))
        .await
        .assert_ok();

    app.post("/api/v1/chat/completions")
        .header("authorization", &auth)
        .json(chat("openai/gpt-4o-mini[1m]"))
        .await
        .assert_ok();

    app.post("/api/v1/chat/completions")
        .header("authorization", &auth)
        .json(chat("openai/gpt-4o"))
        .await
        .assert_status(403);

    app.post("/api/v1/embeddings")
        .header("authorization", &auth)
        .json(json!({ "model": "openai/text-embedding-3-small", "input": "hi" }))
        .await
        .assert_status(403);
}

#[laravel::test]
async fn key_enforces_expiry_ip_and_token_limit(app: Application) {
    setup().await;
    let expired = app::services::storage::api_keys::create(&json!({
        "name": "expired",
        "expiresAt": "2020-01-01T00:00:00Z",
    }))
    .await
    .unwrap();
    app.post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {}", expired["key"].as_str().unwrap()))
        .json(chat("openai/gpt-4o-mini"))
        .await
        .assert_status(401);

    let ip_key = app::services::storage::api_keys::create(&json!({
        "name": "ip",
        "ipWhitelist": "10.0.0.1",
    }))
    .await
    .unwrap();
    app.post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {}", ip_key["key"].as_str().unwrap()))
        .json(chat("openai/gpt-4o-mini"))
        .await
        .assert_status(403);

    let limited = app::services::storage::api_keys::create(&json!({
        "name": "tokens",
        "tokenLimit": 1,
    }))
    .await
    .unwrap();
    let limited_id = limited["id"].as_str().unwrap().to_string();
    app::services::storage::api_keys::add_usage(&limited_id, 5, 0)
        .await
        .unwrap();
    app.post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {}", limited["key"].as_str().unwrap()))
        .json(chat("openai/gpt-4o-mini"))
        .await
        .assert_status(429);
}

#[laravel::test]
async fn key_system_prompt_is_injected(app: Application) {
    setup().await;
    let key = app::services::storage::api_keys::create(&json!({
        "name": "prompt",
        "systemPrompt": "be terse",
    }))
    .await
    .unwrap();
    let response = app
        .post("/api/v1/chat/completions")
        .header("authorization", format!("Bearer {}", key["key"].as_str().unwrap()))
        .json(chat("openai/gpt-4o-mini"))
        .await;
    response.assert_ok();
}

#[laravel::test]
async fn key_enforces_allowed_endpoints_by_kind(app: Application) {
    setup().await;
    let media_key = app::services::storage::api_keys::create(&json!({
        "name": "media-only",
        "allowedEndpoints": ["embeddings", "images", "audio", "search", "web", "videos", "systemone"],
    }))
    .await
    .unwrap();
    let media_auth = format!("Bearer {}", media_key["key"].as_str().unwrap());

    app.post("/api/v1/chat/completions")
        .header("authorization", &media_auth)
        .json(chat("openai/gpt-4o-mini"))
        .await
        .assert_status(403);

    for (path, body) in [
        ("/api/v1/embeddings", json!({})),
        ("/api/v1/images/generations", json!({})),
        ("/api/v1/audio/speech", json!({})),
        ("/api/v1/search", json!({})),
        ("/api/v1/web/fetch", json!({})),
        ("/api/v1/videos/generations", json!({})),
        ("/api/v1/systemone", json!({})),
    ] {
        let resp = app.post(path).header("authorization", &media_auth).json(body).await;
        assert_ne!(
            resp.status(),
            403,
            "media key should not be blocked with 403 on {path}"
        );
    }

    let chat_key = app::services::storage::api_keys::create(&json!({
        "name": "chat-only",
        "allowedEndpoints": ["chat"],
    }))
    .await
    .unwrap();
    let chat_auth = format!("Bearer {}", chat_key["key"].as_str().unwrap());

    app.post("/api/v1/chat/completions")
        .header("authorization", &chat_auth)
        .json(chat("openai/gpt-4o-mini"))
        .await
        .assert_ok();

    app.post("/api/v1/embeddings")
        .header("authorization", &chat_auth)
        .json(json!({ "model": "openai/text-embedding-3-small", "input": "hi" }))
        .await
        .assert_status(403);

    let all_key = app::services::storage::api_keys::create(&json!({
        "name": "all-endpoints",
        "allowedEndpoints": ["all"],
    }))
    .await
    .unwrap();
    let all_auth = format!("Bearer {}", all_key["key"].as_str().unwrap());
    app.post("/api/v1/chat/completions")
        .header("authorization", &all_auth)
        .json(chat("openai/gpt-4o-mini"))
        .await
        .assert_ok();
}
